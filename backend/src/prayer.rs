use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use miqat_shared::{
    HighLatitudeRule, HijriDate, Madhab, NextPrayer, PrayerOffsets, PrayerTimeEpochs, PrayerTimes,
    Settings,
};
use std::f64::consts::PI;

fn radians(value: f64) -> f64 {
    value * PI / 180.0
}

fn degrees(value: f64) -> f64 {
    value * 180.0 / PI
}

fn julian_day(date: NaiveDate) -> f64 {
    let y = date.year();
    let m = date.month() as i32;
    let d = date.day() as i32;
    let adjusted_y = if m <= 2 { y - 1 } else { y };
    let adjusted_m = if m <= 2 { m + 12 } else { m };
    let a = adjusted_y.div_euclid(100);
    let b = 2 - a + a.div_euclid(4);
    (365.25 * (adjusted_y as f64 + 4716.0)).floor()
        + (30.6001 * (adjusted_m as f64 + 1.0)).floor()
        + d as f64
        + b as f64
        - 1524.5
}

fn solar_parameters(date: NaiveDate) -> (f64, f64) {
    let jd = julian_day(date);
    let t = (jd - 2451545.0) / 36525.0;
    let l0 = (280.46646 + t * (36000.76983 + t * 0.0003032)).rem_euclid(360.0);
    let m = (357.52911 + t * (35999.05029 - 0.0001537 * t)).rem_euclid(360.0);
    let c = (1.914602 - t * (0.004817 + 0.000014 * t)) * radians(m).sin()
        + (0.019993 - 0.000101 * t) * radians(2.0 * m).sin()
        + 0.000289 * radians(3.0 * m).sin();
    let true_longitude = l0 + c;
    let omega = 125.04 - 1934.136 * t;
    let apparent_longitude = true_longitude - 0.00569 - 0.00478 * radians(omega).sin();
    let mean_obliquity =
        23.0 + (26.0 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0;
    let obliquity_correction = mean_obliquity + 0.00256 * radians(omega).cos();
    let declination = degrees(
        radians(obliquity_correction)
            .sin()
            .mul_add(radians(apparent_longitude).sin(), 0.0)
            .asin(),
    );
    // NOAA-equation formula for equation of time.
    let epsilon = radians(obliquity_correction);
    let ml = radians(l0);
    let eccentricity = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);
    let y = (epsilon / 2.0).tan().powi(2);
    let eq_time = 4.0
        * degrees(
            y * (2.0 * ml).sin() - 2.0 * eccentricity * radians(m).sin()
                + 4.0 * eccentricity * y * radians(m).sin() * (2.0 * ml).cos()
                - 0.5 * y.powi(2) * (4.0 * ml).sin()
                - 1.25 * eccentricity.powi(2) * (2.0 * radians(m)).sin(),
        );

    (eq_time, declination)
}

fn hour_angle(latitude: f64, declination: f64, altitude: f64) -> Option<f64> {
    let latitude = radians(latitude);
    let declination = radians(declination);
    let altitude = radians(altitude);
    let value = (altitude.sin() - latitude.sin() * declination.sin())
        / (latitude.cos() * declination.cos());
    if value < -1.0 || value > 1.0 {
        None
    } else {
        Some(degrees(value.acos()))
    }
}

fn method_angles(timezone: &str) -> (f64, f64) {
    match timezone {
        "Africa/Algiers" => (18.0, 17.0),
        "Asia/Riyadh" => (18.5, 90.0),
        _ => (18.0, 17.0),
    }
}

fn utc_reference_date(date: NaiveDate, timezone: &str) -> NaiveDate {
    let Ok(timezone) = timezone.parse::<Tz>() else {
        return date;
    };
    let local_noon = date.and_hms_opt(12, 0, 0).unwrap();
    let utc_noon = match timezone.from_local_datetime(&local_noon) {
        chrono::LocalResult::Single(value) => value.with_timezone(&Utc),
        chrono::LocalResult::Ambiguous(first, second) => first.min(second).with_timezone(&Utc),
        chrono::LocalResult::None => return date,
    };
    utc_noon.date_naive()
}

fn utc_timestamp(day: NaiveDate, minutes: f64) -> i64 {
    day.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() + (minutes * 60.0).round() as i64
}

fn local_datetime(timestamp: i64, timezone: &str, longitude: f64) -> NaiveDateTime {
    let utc = DateTime::<Utc>::from_timestamp(timestamp, 0)
        .expect("calculated prayer timestamp must be representable");
    if let Ok(timezone) = timezone.parse::<Tz>() {
        return utc.with_timezone(&timezone).naive_local();
    }
    utc.naive_utc() + Duration::seconds((longitude / 15.0).clamp(-14.0, 14.0) as i64 * 3600)
}

pub fn calculate(settings: &Settings, date: NaiveDate) -> PrayerTimes {
    let lat = settings.coordinates.latitude;
    let lon = settings.coordinates.longitude;
    let solar_date = utc_reference_date(date, &settings.timezone);
    let (eq_time, declination) = solar_parameters(solar_date);
    let solar_noon = 720.0 - 4.0 * lon - eq_time;

    let sunrise_angle = hour_angle(lat, declination, -0.833);
    let (fajr_angle, isha_value) = method_angles(&settings.timezone);
    let fajr_hour = hour_angle(lat, declination, -fajr_angle);
    let asr_shadow_factor = match settings.madhab {
        Madhab::Shafi => 1.0,
        Madhab::Hanafi => 2.0,
    };

    let mut sunrise = match sunrise_angle {
        Some(value) => solar_noon - value * 4.0,
        None => solar_noon - 6.0 * 60.0,
    };
    let mut fajr = match fajr_hour {
        Some(value) => solar_noon - value * 4.0,
        None => sunrise - 60.0,
    };
    let mut dhuhr = solar_noon;
    let shadow = asr_shadow_factor + (radians(lat) - radians(declination)).abs().tan();
    let asr_altitude = degrees((1.0 / shadow).atan());
    let asr_hour = hour_angle(lat, declination, asr_altitude);
    let mut asr = match asr_hour {
        Some(value) => solar_noon + value * 4.0,
        None => solar_noon + 3.5 * 60.0,
    };
    let mut maghrib = match sunrise_angle {
        Some(value) => solar_noon + value * 4.0,
        None => solar_noon + 6.0 * 60.0,
    };

    let isha_is_fixed_minutes = isha_value > 30.0;
    let isha_minutes = if !isha_is_fixed_minutes {
        match hour_angle(lat, declination, -isha_value) {
            Some(value) => solar_noon + value * 4.0,
            None => maghrib + 90.0,
        }
    } else {
        maghrib + isha_value
    };
    let mut isha = isha_minutes;

    let polar = fajr_hour.is_none()
        || (!isha_is_fixed_minutes && hour_angle(lat, declination, -isha_value).is_none());
    if polar {
        let night = (sunrise + 1440.0 - maghrib).rem_euclid(1440.0);
        match settings.high_latitude_rule {
            HighLatitudeRule::MiddleOfNight => {
                fajr = maghrib - night / 2.0;
                isha = maghrib + night / 2.0;
            }
            HighLatitudeRule::SeventhOfNight => {
                fajr = maghrib - night / 7.0;
                isha = maghrib + night / 7.0;
            }
            HighLatitudeRule::TwilightAngle => {
                let portion = night * fajr_angle / 60.0;
                fajr = maghrib - portion;
                isha = maghrib + portion;
            }
        }
    }

    apply_offsets(
        &mut fajr,
        &mut sunrise,
        &mut dhuhr,
        &mut asr,
        &mut maghrib,
        &mut isha,
        &settings.offsets,
    );

    let timestamps_utc = PrayerTimeEpochs {
        fajr: utc_timestamp(solar_date, fajr),
        sunrise: utc_timestamp(solar_date, sunrise),
        dhuhr: utc_timestamp(solar_date, dhuhr),
        asr: utc_timestamp(solar_date, asr),
        maghrib: utc_timestamp(solar_date, maghrib),
        isha: utc_timestamp(solar_date, isha),
    };

    let times = PrayerTimes {
        date,
        fajr: local_datetime(timestamps_utc.fajr, &settings.timezone, lon),
        sunrise: local_datetime(timestamps_utc.sunrise, &settings.timezone, lon),
        dhuhr: local_datetime(timestamps_utc.dhuhr, &settings.timezone, lon),
        asr: local_datetime(timestamps_utc.asr, &settings.timezone, lon),
        maghrib: local_datetime(timestamps_utc.maghrib, &settings.timezone, lon),
        isha: local_datetime(timestamps_utc.isha, &settings.timezone, lon),
        timestamps_utc,
    };

    times
}

fn apply_offsets(
    fajr: &mut f64,
    sunrise: &mut f64,
    dhuhr: &mut f64,
    asr: &mut f64,
    maghrib: &mut f64,
    isha: &mut f64,
    offsets: &PrayerOffsets,
) {
    *fajr += offsets.fajr as f64;
    *sunrise += offsets.sunrise as f64;
    *dhuhr += offsets.dhuhr as f64;
    *asr += offsets.asr as f64;
    *maghrib += offsets.maghrib as f64;
    *isha += offsets.isha as f64;
}

pub fn next_prayer(times: &PrayerTimes, now: NaiveDateTime) -> Option<NextPrayer> {
    let candidates = [
        ("Fajr", times.fajr),
        ("Sunrise", times.sunrise),
        ("Dhuhr", times.dhuhr),
        ("Asr", times.asr),
        ("Maghrib", times.maghrib),
        ("Isha", times.isha),
    ];
    candidates
        .into_iter()
        .filter(|(_, time)| *time >= now)
        .min_by_key(|(_, time)| *time)
        .map(|(name, time)| NextPrayer {
            name: name.to_string(),
            time,
            seconds_remaining: (time - now).num_seconds().max(0),
        })
}

pub fn qibla_bearing(latitude: f64, longitude: f64) -> f64 {
    let makkah_latitude = radians(21.4225);
    let makkah_longitude = radians(39.8262);
    let lat = radians(latitude);
    let lon = radians(longitude);
    let longitude_delta = makkah_longitude - lon;
    let y = longitude_delta.sin() * makkah_latitude.cos();
    let x = lat.cos() * makkah_latitude.sin()
        - lat.sin() * makkah_latitude.cos() * longitude_delta.cos();
    let bearing = degrees(y.atan2(x)).rem_euclid(360.0);
    bearing
}

pub fn hijri_date(date: NaiveDate) -> HijriDate {
    // Tabular Islamic civil calendar (Friday epoch), deterministic and offline.
    let epoch = NaiveDate::from_ymd_opt(622, 7, 19).unwrap();
    let days = (date - epoch).num_days();
    let day_number = days + 1;
    let year = ((30 * day_number + 10646) / 10631) as i32;
    let month = (11 * year as i64 + 3) / 30;
    let first = 354 * (year as i64 - 1) + month;
    let mut day = day_number - first;
    let mut month_index = ((day as f64 - 1.0) / 29.5).floor() as i32;
    month_index = month_index.clamp(0, 11);
    day = day - (29.5 * month_index as f64).floor() as i64;

    let month_names = [
        "Muharram",
        "Safar",
        "Rabi' al-awwal",
        "Rabi' al-thani",
        "Jumada al-awwal",
        "Jumada al-thani",
        "Rajab",
        "Sha'ban",
        "Ramadan",
        "Shawwal",
        "Dhul Qa'dah",
        "Dhul Hijjah",
    ];
    HijriDate {
        year,
        month: (month_index as u32) + 1,
        day: day.clamp(1, 30) as u32,
        month_name: month_names[month_index as usize].to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Offset, Timelike};
    use miqat_shared::{Coordinates, Settings};

    fn minute_of_day(time: NaiveDateTime) -> u32 {
        time.hour() * 60 + time.minute()
    }

    fn minute_difference(actual: NaiveDateTime, expected: u32) -> u32 {
        let actual = minute_of_day(actual);
        let difference = actual.abs_diff(expected);
        difference.min(1440 - difference)
    }

    #[test]
    fn qibla_from_london_points_south_east() {
        let bearing = qibla_bearing(51.5074, -0.1278);
        assert!((118.0..119.0).contains(&bearing), "bearing: {bearing}");
    }

    #[test]
    fn makkah_times_are_in_expected_order() {
        let mut settings = Settings::default();
        settings.coordinates = Coordinates {
            latitude: 21.4225,
            longitude: 39.8262,
        };
        let date = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let times = calculate(&settings, date);
        assert!(
            times.fajr < times.sunrise,
            "Fajr {} must precede sunrise {}",
            times.fajr,
            times.sunrise
        );
        assert!(times.sunrise < times.dhuhr);
        assert!(times.dhuhr < times.asr);
        assert!(times.asr < times.maghrib);
        assert!(times.maghrib < times.isha);
    }

    #[test]
    fn algiers_matches_mwl_reference_within_one_minute() {
        let settings = Settings {
            coordinates: Coordinates {
                latitude: 36.7538,
                longitude: 3.0588,
            },
            timezone: "Africa/Algiers".into(),
            ..Settings::default()
        };
        let date = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let times = calculate(&settings, date);

        // Aladhan method 3 (18/17 degrees), 2026-12-09, Algiers coordinates.
        for (actual, expected) in [
            (times.fajr, 6 * 60 + 16),
            (times.sunrise, 7 * 60 + 48),
            (times.dhuhr, 12 * 60 + 40),
            (times.asr, 15 * 60 + 14),
            (times.maghrib, 17 * 60 + 32),
            (times.isha, 18 * 60 + 59),
        ] {
            assert!(
                minute_difference(actual, expected) <= 1,
                "expected {expected} minutes after midnight, got {actual}"
            );
        }
    }

    #[test]
    fn utc_prayer_instants_follow_dst_rules_for_their_date() {
        let settings = Settings {
            coordinates: Coordinates {
                latitude: 51.5074,
                longitude: -0.1278,
            },
            timezone: "Europe/London".into(),
            ..Settings::default()
        };
        let before = calculate(&settings, NaiveDate::from_ymd_opt(2026, 3, 28).unwrap());
        let after = calculate(&settings, NaiveDate::from_ymd_opt(2026, 3, 29).unwrap());
        let timezone = "Europe/London".parse::<Tz>().unwrap();
        let before_utc = DateTime::<Utc>::from_timestamp(before.timestamps_utc.dhuhr, 0).unwrap();
        let after_utc = DateTime::<Utc>::from_timestamp(after.timestamps_utc.dhuhr, 0).unwrap();

        assert_eq!(
            before_utc
                .with_timezone(&timezone)
                .offset()
                .fix()
                .local_minus_utc(),
            0
        );
        assert_eq!(
            after_utc
                .with_timezone(&timezone)
                .offset()
                .fix()
                .local_minus_utc(),
            3600
        );
        assert_eq!(
            after_utc.with_timezone(&timezone).naive_local(),
            after.dhuhr
        );
    }

    #[test]
    fn west_and_east_longitudes_produce_location_local_times() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let london = Settings {
            coordinates: Coordinates {
                latitude: 51.5074,
                longitude: -0.1278,
            },
            timezone: "Europe/London".into(),
            ..Settings::default()
        };
        let tokyo = Settings {
            coordinates: Coordinates {
                latitude: 35.6762,
                longitude: 139.6503,
            },
            timezone: "Asia/Tokyo".into(),
            ..Settings::default()
        };
        let london_times = calculate(&london, date);
        let tokyo_times = calculate(&tokyo, date);
        let london_zone = london.timezone.parse::<Tz>().unwrap();
        let tokyo_zone = tokyo.timezone.parse::<Tz>().unwrap();
        let london_dhuhr =
            DateTime::<Utc>::from_timestamp(london_times.timestamps_utc.dhuhr, 0).unwrap();
        let tokyo_dhuhr =
            DateTime::<Utc>::from_timestamp(tokyo_times.timestamps_utc.dhuhr, 0).unwrap();

        assert_eq!(
            london_dhuhr.with_timezone(&london_zone).naive_local(),
            london_times.dhuhr
        );
        assert_eq!(
            tokyo_dhuhr.with_timezone(&tokyo_zone).naive_local(),
            tokyo_times.dhuhr
        );
        assert!(london_times.timestamps_utc.dhuhr - tokyo_times.timestamps_utc.dhuhr > 8 * 3600);
    }

    #[test]
    fn offsets_and_madhab_are_applied_once() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let settings = Settings::default();
        let baseline = calculate(&settings, date);
        let mut adjusted = settings.clone();
        adjusted.offsets.fajr = 5;
        adjusted.madhab = Madhab::Hanafi;
        let shifted = calculate(&adjusted, date);

        assert_eq!(
            shifted.timestamps_utc.fajr - baseline.timestamps_utc.fajr,
            5 * 60
        );
        assert!(shifted.timestamps_utc.asr > baseline.timestamps_utc.asr);
    }

    #[test]
    fn high_latitude_rules_produce_distinct_twilight_adjustments() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let mut settings = Settings {
            coordinates: Coordinates {
                latitude: 89.0,
                longitude: 18.9553,
            },
            timezone: "Europe/Oslo".into(),
            ..Settings::default()
        };
        let mut results = Vec::new();
        for rule in [
            HighLatitudeRule::MiddleOfNight,
            HighLatitudeRule::SeventhOfNight,
            HighLatitudeRule::TwilightAngle,
        ] {
            settings.high_latitude_rule = rule;
            results.push(calculate(&settings, date).timestamps_utc.fajr);
        }
        assert!(
            results[0] != results[1] && results[1] != results[2],
            "high latitude results: {results:?}"
        );
    }

    #[test]
    fn calculation_angles_follow_the_location_region() {
        assert_eq!(method_angles("Africa/Algiers"), (18.0, 17.0));
        assert_eq!(method_angles("Asia/Riyadh"), (18.5, 90.0));
        assert_eq!(method_angles("Europe/London"), (18.0, 17.0));
    }
}
