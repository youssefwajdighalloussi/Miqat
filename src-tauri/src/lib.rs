use chrono::{DateTime, Duration, Utc};
use miqat_backend::{cities, location, prayer, settings};
use miqat_shared::{HijriDate, LocationInfo, LocationSync, NearestCity, PrayerTimes, Settings};
use std::sync::{Mutex, RwLock};
use tauri::Manager;

pub struct AppState {
    pub settings: RwLock<Settings>,
    pub scheduler_generation: Mutex<u64>,
    #[cfg(desktop)]
    scheduler_task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LocationChoice {
    state: String,
    decision: String,
    launch_id: String,
    timestamp_ms: f64,
    #[serde(default)]
    asked_before: bool,
    #[serde(default)]
    last_fix: Option<String>,
}

fn location_choice_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|path| path.join("location_permission.json"))
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn load_location_choice(app: tauri::AppHandle) -> Result<Option<LocationChoice>, String> {
    let path = location_choice_path(&app)?;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn save_location_choice(
    app: tauri::AppHandle,
    state: String,
    decision: String,
    launch_id: String,
    asked_before: bool,
) -> Result<(), String> {
    let path = location_choice_path(&app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let previous = load_location_choice(app).unwrap_or(None);
    let choice = LocationChoice {
        state: state.clone(),
        decision,
        launch_id,
        timestamp_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as f64)
            .unwrap_or(0.0),
        asked_before: previous
            .as_ref()
            .map(|value| value.asked_before)
            .unwrap_or(false)
            || asked_before,
        last_fix: if state == "granted" {
            Some("success".to_string())
        } else {
            previous
                .and_then(|value| value.last_fix)
                .or_else(|| Some("unknown".to_string()))
        },
    };
    let text = serde_json::to_string_pretty(&choice).map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| error.to_string())
}

fn prayer_alert_events(settings: &Settings, date: chrono::NaiveDate) -> Vec<(i64, String)> {
    if !settings.notifications_enabled {
        return Vec::new();
    }

    let times = prayer::calculate(settings, date);
    let prayers = [
        ("Fajr", times.timestamps_utc.fajr),
        ("Dhuhr", times.timestamps_utc.dhuhr),
        ("Asr", times.timestamps_utc.asr),
        ("Maghrib", times.timestamps_utc.maghrib),
        ("Isha", times.timestamps_utc.isha),
    ];
    let mut events = Vec::with_capacity(prayers.len() * 2);

    for (name, timestamp) in prayers {
        if settings.pre_adhan_reminder_enabled && settings.pre_adhan_reminder_minutes > 0 {
            let reminder_timestamp =
                timestamp - i64::from(settings.pre_adhan_reminder_minutes) * 60;
            events.push((
                reminder_timestamp,
                format!("{name} in {} minutes", settings.pre_adhan_reminder_minutes),
            ));
        }
        if settings.adhan_enabled {
            events.push((timestamp, format!("{name} time")));
        }
    }
    events
}

#[tauri::command]
fn prayer_times(settings: Settings, date: String) -> Result<PrayerTimes, String> {
    let date =
        chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(|error| error.to_string())?;
    Ok(prayer::calculate(&settings, date))
}

#[tauri::command]
fn prayer_days(settings: Settings, date: String) -> Result<Vec<PrayerTimes>, String> {
    let date =
        chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(|error| error.to_string())?;
    Ok((0..=1)
        .map(|offset| prayer::calculate(&settings, date + Duration::days(offset)))
        .collect())
}

#[tauri::command]
fn qibla_bearing(latitude: f64, longitude: f64) -> f64 {
    prayer::qibla_bearing(latitude, longitude)
}

#[tauri::command]
fn hijri_date(date: String) -> Result<HijriDate, String> {
    let date =
        chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(|error| error.to_string())?;
    Ok(prayer::hijri_date(date))
}

#[tauri::command]
fn get_settings(state: tauri::State<AppState>) -> Settings {
    state.settings.read().unwrap().clone()
}

#[tauri::command]
fn get_location(state: tauri::State<AppState>) -> Option<LocationInfo> {
    state.settings.read().unwrap().last_location.clone()
}

#[tauri::command]
fn nearest_city(latitude: f64, longitude: f64) -> Option<NearestCity> {
    cities::nearest_city(latitude, longitude)
}

#[cfg(desktop)]
fn next_prayer_alert(settings: &Settings) -> Option<(DateTime<Utc>, String)> {
    let now = Utc::now();
    let timezone = settings.timezone.parse::<chrono_tz::Tz>().ok()?;
    let today = now.with_timezone(&timezone).date_naive();
    for day_offset in 0..=1 {
        let date = today + Duration::days(day_offset);
        if let Some(alert) = prayer_alert_events(settings, date)
            .into_iter()
            .filter(|(timestamp, _)| *timestamp > now.timestamp())
            .min_by_key(|(timestamp, _)| *timestamp)
            .and_then(|(timestamp, body)| {
                DateTime::<Utc>::from_timestamp(timestamp, 0).map(|time| (time, body))
            })
        {
            return Some(alert);
        }
    }
    None
}

fn reset_prayer_schedule<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &tauri::State<AppState>,
    settings: &Settings,
) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let _ = app;
        let mut current = state
            .scheduler_task
            .lock()
            .map_err(|error| error.to_string())?;
        if let Some(task) = current.take() {
            task.abort();
        }
        let settings = settings.clone();
        let task = tauri::async_runtime::spawn(async move {
            loop {
                if let Some((at, name)) = next_prayer_alert(&settings) {
                    if let Ok(delay) = (at - Utc::now()).to_std() {
                        tokio::time::sleep(delay).await;
                        if let Err(error) = notify_rust::Notification::new()
                            .summary("Miqat prayer time")
                            .body(&format!("{name} time"))
                            .show()
                        {
                            eprintln!("failed to display {name} notification: {error}");
                        }
                    } else {
                        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    }
                } else {
                    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                }
            }
        });
        *current = Some(task);
    }

    #[cfg(target_os = "android")]
    {
        let _ = state;
        reschedule_android_alerts(app, settings)?;
    }

    #[cfg(not(any(desktop, target_os = "android")))]
    let _ = (app, state, settings);

    Ok(())
}

#[cfg(target_os = "android")]
fn reschedule_android_alerts<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    settings: &Settings,
) -> Result<(), String> {
    use tauri_plugin_notification::{NotificationExt, Schedule};

    const FIRST_PRAYER_NOTIFICATION_ID: i32 = 51_000;
    const PRAYER_NOTIFICATION_COUNT: i32 = 7 * 5 * 2;
    app.notification()
        .cancel(
            (FIRST_PRAYER_NOTIFICATION_ID
                ..FIRST_PRAYER_NOTIFICATION_ID + PRAYER_NOTIFICATION_COUNT)
                .collect(),
        )
        .map_err(|error| format!("could not cancel old prayer alerts: {error}"))?;

    let now = Utc::now();
    let timezone = settings
        .timezone
        .parse::<chrono_tz::Tz>()
        .map_err(|error| format!("invalid IANA timezone: {error}"))?;
    let today = now.with_timezone(&timezone).date_naive();
    let mut notification_id = FIRST_PRAYER_NOTIFICATION_ID;

    for day_offset in 0..7 {
        let date = today + Duration::days(day_offset);
        for (utc_timestamp, body) in prayer_alert_events(settings, date) {
            if utc_timestamp > now.timestamp() {
                let at = time::OffsetDateTime::from_unix_timestamp(utc_timestamp)
                    .map_err(|error| error.to_string())?;
                app.notification()
                    .builder()
                    .id(notification_id)
                    .title("Miqat prayer time")
                    .body(body)
                    .schedule(Schedule::At {
                        date: at,
                        repeating: false,
                        allow_while_idle: true,
                    })
                    .show()
                    .map_err(|error| format!("could not schedule prayer alert: {error}"))?;
            }
            notification_id += 1;
        }
    }
    Ok(())
}

fn persist_location_sync<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &tauri::State<AppState>,
    latitude: f64,
    longitude: f64,
    accuracy_meters: Option<f64>,
) -> Result<LocationSync, String> {
    let mut settings_guard = state.settings.write().map_err(|error| error.to_string())?;
    let mut new_settings = settings_guard.clone();
    let generation = {
        let current = state
            .scheduler_generation
            .lock()
            .map_err(|error| error.to_string())?;
        *current + 1
    };
    let sync = location::sync_prayer_times(
        &mut new_settings,
        latitude,
        longitude,
        accuracy_meters,
        generation,
    )?;
    reset_prayer_schedule(app, state, &new_settings)?;
    settings::save_settings(&new_settings)?;
    *settings_guard = new_settings;
    *state
        .scheduler_generation
        .lock()
        .map_err(|error| error.to_string())? = generation;
    Ok(sync)
}

#[tauri::command]
fn sync_prayer_times(
    app: tauri::AppHandle,
    state: tauri::State<AppState>,
    latitude: f64,
    longitude: f64,
    accuracy_meters: Option<f64>,
) -> Result<LocationSync, String> {
    persist_location_sync(&app, &state, latitude, longitude, accuracy_meters)
}

#[tauri::command]
fn open_location_settings() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe")
            .arg("ms-settings:privacy-location")
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("could not open Windows location settings: {error}"))
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices")
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("could not open macOS location settings: {error}"))
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("gnome-control-center")
            .arg("privacy")
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("could not open Linux location settings: {error}"))
    }

    #[cfg(target_os = "android")]
    {
        Err("Open Location settings from Android system settings.".to_string())
    }
}

#[tauri::command]
fn save_settings(
    app: tauri::AppHandle,
    state: tauri::State<AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    reset_prayer_schedule(&app, &state, &settings)?;
    settings::save_settings(&settings)?;
    *state.settings.write().map_err(|error| error.to_string())? = settings.clone();
    Ok(settings)
}

#[tauri::command]
fn notify_prayer(title: String, body: String) -> Result<(), String> {
    #[cfg(not(target_os = "android"))]
    {
        notify_rust::Notification::new()
            .summary(&title)
            .body(&body)
            .show()
            .map_err(|error| error.to_string())?;
    }
    #[cfg(target_os = "android")]
    {
        let _ = (title, body);
    }
    Ok(())
}

#[tauri::command]
fn next_prayer(
    settings: miqat_shared::Settings,
    date: String,
    now: String,
) -> Result<Option<miqat_shared::NextPrayer>, String> {
    let date =
        chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(|error| error.to_string())?;
    let now = chrono::NaiveDateTime::parse_from_str(&now, "%Y-%m-%dT%H:%M:%S")
        .map_err(|error| error.to_string())?;
    let times = prayer::calculate(&settings, date);
    Ok(miqat_backend::scheduler::next_prayer(&times, now))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_geolocation::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .manage(AppState {
            settings: RwLock::new(settings::load_settings()),
            scheduler_generation: Mutex::new(0),
            #[cfg(desktop)]
            scheduler_task: Mutex::new(None),
        })
        .setup(|app| {
            let state = app.state::<AppState>();
            let current_settings = state.settings.read().unwrap().clone();
            reset_prayer_schedule(app.handle(), &state, &current_settings)
                .map_err(|error| std::io::Error::other(error))?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler!(
            prayer_times,
            prayer_days,
            qibla_bearing,
            hijri_date,
            get_settings,
            get_location,
            nearest_city,
            sync_prayer_times,
            open_location_settings,
            save_settings,
            notify_prayer,
            next_prayer,
            load_location_choice,
            save_location_choice
        ))
        .run(tauri::generate_context!())
        .expect("error while running Miqat");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prayer_alert_settings_control_prayer_and_pre_adhan_events() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let settings = Settings::default();
        assert_eq!(prayer_alert_events(&settings, date).len(), 5);

        let mut with_reminders = settings.clone();
        with_reminders.pre_adhan_reminder_enabled = true;
        let events = prayer_alert_events(&with_reminders, date);
        assert_eq!(events.len(), 10);
        assert_eq!(events[0].0 + 10 * 60, events[1].0);

        with_reminders.notifications_enabled = false;
        assert!(prayer_alert_events(&with_reminders, date).is_empty());
    }

    #[test]
    fn prayer_alert_timestamp_round_trips_in_location_timezone() {
        let times = prayer::calculate(
            &Settings::default(),
            chrono::NaiveDate::from_ymd_opt(2026, 12, 9).unwrap(),
        );
        let timezone = "Asia/Riyadh".parse::<chrono_tz::Tz>().unwrap();
        let utc = DateTime::<Utc>::from_timestamp(times.timestamps_utc.dhuhr, 0).unwrap();
        assert_eq!(utc.with_timezone(&timezone).naive_local(), times.dhuhr);
    }
}
