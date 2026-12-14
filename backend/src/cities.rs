use miqat_shared::City;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const CITIES_JSON: &str = include_str!("../../data/cities.json");

fn load_cities() -> Result<Vec<City>, serde_json::Error> {
    serde_json::from_str(CITIES_JSON)
}

const GRID_CELL_DEGREES: f64 = 2.0;
const MAX_NEAREST_CITY_KM: f64 = 250.0;
static CITY_GRID: OnceLock<HashMap<(i32, i32), Vec<City>>> = OnceLock::new();

fn city_grid() -> &'static HashMap<(i32, i32), Vec<City>> {
    CITY_GRID.get_or_init(|| {
        let cities = load_cities().expect("bundled cities.json must be valid");
        let mut grid = HashMap::new();
        for city in cities {
            let cell = grid_cell(city.latitude, city.longitude);
            grid.entry(cell).or_insert_with(Vec::new).push(city);
        }
        grid
    })
}

fn grid_cell(latitude: f64, longitude: f64) -> (i32, i32) {
    (
        ((latitude + 90.0) / GRID_CELL_DEGREES).floor() as i32,
        ((longitude + 180.0) / GRID_CELL_DEGREES).floor() as i32,
    )
}

fn distance_km(latitude: f64, longitude: f64, city: &City) -> f64 {
    let radians = std::f64::consts::PI / 180.0;
    let lat1 = latitude * radians;
    let lat2 = city.latitude * radians;
    let d_lat = (city.latitude - latitude) * radians;
    let d_lon = (city.longitude - longitude) * radians;
    let a = (d_lat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (d_lon / 2.0).sin().powi(2);
    6371.0 * 2.0 * a.sqrt().atan2((1.0 - a).sqrt())
}

pub fn nearest_city(latitude: f64, longitude: f64) -> Option<miqat_shared::NearestCity> {
    if !latitude.is_finite()
        || !longitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
    {
        return None;
    }

    let lat_radius = (MAX_NEAREST_CITY_KM / 110.574).ceil() as i32 + 1;
    let longitude_scale = (latitude.to_radians().cos().abs()).max(0.01);
    let lon_radius =
        ((MAX_NEAREST_CITY_KM / (111.320 * longitude_scale)) / GRID_CELL_DEGREES).ceil() as i32 + 1;
    let (lat_cell, lon_cell) = grid_cell(latitude, longitude);
    let mut nearest = None;

    for lat in (lat_cell - lat_radius)..=(lat_cell + lat_radius) {
        for lon in (lon_cell - lon_radius)..=(lon_cell + lon_radius) {
            if let Some(cities) = city_grid().get(&(lat, lon)) {
                for city in cities {
                    let distance = distance_km(latitude, longitude, city);
                    if distance <= MAX_NEAREST_CITY_KM
                        && nearest
                            .as_ref()
                            .map_or(true, |current: &miqat_shared::NearestCity| {
                                distance < current.distance_km
                            })
                    {
                        nearest = Some(miqat_shared::NearestCity {
                            city: city.clone(),
                            distance_km: distance,
                        });
                    }
                }
            }
        }
    }
    nearest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_bundled_row() {
        let cities = load_cities().expect("bundled cities JSON should parse");
        assert!(!cities.is_empty());
        assert!(cities.iter().all(|city| city.latitude.is_finite()));
    }

    #[test]
    fn resolves_nearest_city_for_a_valid_fix() {
        let nearest = nearest_city(21.4225, 39.8262).unwrap();
        assert_eq!(nearest.city.name, "Makkah");
        assert_eq!(nearest.distance_km, 0.0);
    }
}
