use chrono::NaiveDateTime;
use miqat_shared::{NextPrayer, PrayerTimes};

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
