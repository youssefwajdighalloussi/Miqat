use crate::{cities, prayer};
use chrono::{NaiveDate, TimeZone, Utc};
use miqat_shared::{Coordinates, LocationInfo, LocationSource, LocationSync, Settings};
use std::sync::LazyLock;
use tzf_rs::DefaultFinder;

static TIMEZONE_FINDER: LazyLock<DefaultFinder> = LazyLock::new(DefaultFinder::new);

pub fn timezone_at(latitude: f64, longitude: f64) -> Result<String, String> {
    validate_coordinates(latitude, longitude)?;
    let timezone = TIMEZONE_FINDER.get_tz_name(longitude, latitude);
    if timezone.is_empty() {
        Err("No timezone could be resolved for these coordinates".to_string())
    } else {
        Ok(timezone.to_string())
    }
}

pub fn validate_coordinates(latitude: f64, longitude: f64) -> Result<(), String> {
    if !latitude.is_finite()
        || !longitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
    {
        return Err("Coordinates are outside valid latitude/longitude ranges".to_string());
    }
    Ok(())
}

pub fn sync_prayer_times(
    settings: &mut Settings,
    latitude: f64,
    longitude: f64,
    accuracy_meters: Option<f64>,
    scheduler_generation: u64,
) -> Result<LocationSync, String> {
    validate_coordinates(latitude, longitude)?;
    let nearest = cities::nearest_city(latitude, longitude);
    let timezone = timezone_at(latitude, longitude)?;
    let local_date = timezone
        .parse::<chrono_tz::Tz>()
        .map_err(|error| format!("Invalid IANA timezone {timezone}: {error}"))?
        .from_utc_datetime(&Utc::now().naive_utc())
        .date_naive();

    let (city_name, country) = if let Some(nearest) = nearest {
        (nearest.city.name, nearest.city.country)
    } else {
        ("Current location".to_string(), String::new())
    };

    let location = LocationInfo {
        coordinates: Coordinates {
            latitude,
            longitude,
        },
        timezone: timezone.clone(),
        city_name: city_name.clone(),
        country: country.clone(),
        updated_at: Utc::now().to_rfc3339(),
        accuracy_meters: accuracy_meters.filter(|value| value.is_finite() && *value >= 0.0),
        source: LocationSource::Gps,
    };

    settings.coordinates = location.coordinates.clone();
    settings.timezone = timezone;
    settings.city_name = city_name;
    settings.last_location = Some(location.clone());

    let prayer_times = prayer::calculate(settings, local_date);
    Ok(LocationSync {
        location,
        prayer_times,
        scheduler_generation,
    })
}

pub fn local_date(settings: &Settings, utc_now: chrono::DateTime<Utc>) -> NaiveDate {
    settings
        .timezone
        .parse::<chrono_tz::Tz>()
        .map(|timezone| utc_now.with_timezone(&timezone).date_naive())
        .unwrap_or_else(|_| utc_now.date_naive())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_timezone_offline_for_locations_in_different_zones() {
        assert_eq!(timezone_at(21.4225, 39.8262).unwrap(), "Asia/Riyadh");
        assert_eq!(timezone_at(51.5074, -0.1278).unwrap(), "Europe/London");
    }

    #[test]
    fn no_nearby_city_keeps_valid_gps_location_and_timezone() {
        let mut settings = Settings::default();
        let result = sync_prayer_times(&mut settings, 0.0, 0.0, Some(25.0), 1).unwrap();
        assert_eq!(result.location.city_name, "Current location");
        assert!(result.location.country.is_empty());
        assert_eq!(result.scheduler_generation, 1);
    }

    #[test]
    fn travel_updates_timezone_and_calculates_local_calendar_date() {
        let mut settings = Settings::default();
        let makkah = sync_prayer_times(&mut settings, 21.4225, 39.8262, None, 1).unwrap();
        let london = sync_prayer_times(&mut settings, 51.5074, -0.1278, None, 2).unwrap();
        assert_eq!(makkah.location.timezone, "Asia/Riyadh");
        assert_eq!(london.location.timezone, "Europe/London");
        assert_eq!(settings.timezone, "Europe/London");
        assert_eq!(london.scheduler_generation, 2);
    }

    #[test]
    fn invalid_or_ocean_coordinates_are_handled_without_panicking() {
        let mut settings = Settings::default();
        assert!(sync_prayer_times(&mut settings, 91.0, 0.0, None, 1).is_err());
        assert!(cities::nearest_city(0.0, 0.0).is_none());
    }

    #[test]
    fn fixed_instant_and_zone_produce_same_location_date() {
        let utc = Utc.with_ymd_and_hms(2026, 1, 1, 23, 30, 0).unwrap();
        let mut settings = Settings::default();
        settings.timezone = "Africa/Algiers".to_string();
        assert_eq!(
            local_date(&settings, utc),
            NaiveDate::from_ymd_opt(2026, 1, 2).unwrap()
        );
    }
}
