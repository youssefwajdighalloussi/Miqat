use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Coordinates {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct City {
    pub name: String,
    pub country: String,
    pub latitude: f64,
    pub longitude: f64,
    pub timezone: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum LocationSource {
    Gps,
    // Keeps settings written by earlier manual-location versions readable.
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocationInfo {
    pub coordinates: Coordinates,
    pub timezone: String,
    pub city_name: String,
    pub country: String,
    pub updated_at: String,
    pub accuracy_meters: Option<f64>,
    pub source: LocationSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NearestCity {
    pub city: City,
    pub distance_km: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationSync {
    pub location: LocationInfo,
    pub prayer_times: PrayerTimes,
    pub scheduler_generation: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum Madhab {
    Shafi,
    Hanafi,
}

impl Default for Madhab {
    fn default() -> Self {
        Self::Shafi
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum HighLatitudeRule {
    MiddleOfNight,
    SeventhOfNight,
    TwilightAngle,
}

impl Default for HighLatitudeRule {
    fn default() -> Self {
        Self::MiddleOfNight
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrayerOffsets {
    pub fajr: i32,
    pub sunrise: i32,
    pub dhuhr: i32,
    pub asr: i32,
    pub maghrib: i32,
    pub isha: i32,
}

impl Default for PrayerOffsets {
    fn default() -> Self {
        Self {
            fajr: 0,
            sunrise: 0,
            dhuhr: 0,
            asr: 0,
            maghrib: 0,
            isha: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub madhab: Madhab,
    pub high_latitude_rule: HighLatitudeRule,
    pub coordinates: Coordinates,
    pub timezone: String,
    pub city_name: String,
    pub offsets: PrayerOffsets,
    #[serde(default = "default_enabled")]
    pub notifications_enabled: bool,
    #[serde(default = "default_enabled")]
    pub adhan_enabled: bool,
    #[serde(default)]
    pub pre_adhan_reminder_enabled: bool,
    #[serde(default = "default_pre_adhan_minutes")]
    pub pre_adhan_reminder_minutes: u32,
    #[serde(default)]
    pub last_location: Option<LocationInfo>,
}

fn default_enabled() -> bool {
    true
}

fn default_pre_adhan_minutes() -> u32 {
    10
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            madhab: Madhab::Shafi,
            high_latitude_rule: HighLatitudeRule::MiddleOfNight,
            coordinates: Coordinates {
                latitude: 21.4225,
                longitude: 39.8262,
            },
            timezone: "Asia/Riyadh".to_string(),
            city_name: "Makkah".to_string(),
            offsets: PrayerOffsets::default(),
            notifications_enabled: true,
            adhan_enabled: true,
            pre_adhan_reminder_enabled: false,
            pre_adhan_reminder_minutes: 10,
            last_location: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrayerTimes {
    pub date: NaiveDate,
    pub fajr: NaiveDateTime,
    pub sunrise: NaiveDateTime,
    pub dhuhr: NaiveDateTime,
    pub asr: NaiveDateTime,
    pub maghrib: NaiveDateTime,
    pub isha: NaiveDateTime,
    pub timestamps_utc: PrayerTimeEpochs,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrayerTimeEpochs {
    pub fajr: i64,
    pub sunrise: i64,
    pub dhuhr: i64,
    pub asr: i64,
    pub maghrib: i64,
    pub isha: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NextPrayer {
    pub name: String,
    pub time: NaiveDateTime,
    pub seconds_remaining: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HijriDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub month_name: String,
}
