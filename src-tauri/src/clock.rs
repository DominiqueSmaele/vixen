//! Moments as Vixen stores and shows them: RFC 3339 with the local offset, such as
//! `2026-12-15T10:04:05.123456+01:00`. The screen sorts agents by comparing these as text,
//! so the format stays the one saved files already use.

use std::fmt;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A moment in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, ts_rs::TS)]
/// The UI gets it as RFC 3339 text, as `Serialize` below writes it.
#[ts(type = "string")]
pub struct Stamp(Timestamp);

impl Stamp {
    pub fn now() -> Self {
        Stamp(Timestamp::now())
    }

    /// The moment `millis` milliseconds after 1970, if that's a moment jiff can hold.
    pub fn from_millis(millis: i64) -> Option<Self> {
        Timestamp::from_millisecond(millis).ok().map(Stamp)
    }

    /// Milliseconds since 1970.
    pub fn millis(self) -> i64 {
        self.0.as_millisecond()
    }
}

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let offset = TimeZone::system().to_offset(self.0);
        write!(f, "{}", self.0.display_with_offset(offset))
    }
}

impl Serialize for Stamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Stamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map(Stamp).map_err(serde::de::Error::custom)
    }
}

/// How long the Mac has been on, asleep too. Setting the clock doesn't change it, so it tells a
/// clock that jumped from a Mac that slept.
pub fn since_boot() -> Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // `time` is a whole `timespec`, alive through the call. Unlike `Instant`, this clock goes on while the Mac sleeps.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &raw mut time) };
    Duration::new(u64::try_from(time.tv_sec).unwrap_or(0), u32::try_from(time.tv_nsec).unwrap_or(0))
}

/// Today's date where Vixen runs, as `2026-12-15`.
pub fn today() -> String {
    TimeZone::system().to_datetime(Timestamp::now()).date().to_string()
}

/// The time of day where Vixen runs.
pub fn time_of_day() -> jiff::civil::Time {
    TimeZone::system().to_datetime(Timestamp::now()).time()
}

/// When tomorrow starts where Vixen runs, in Unix seconds.
pub fn next_midnight() -> i64 {
    let now = Timestamp::now();
    let zone = TimeZone::system();
    let midnight = zone.to_datetime(now).date().tomorrow().ok().and_then(|day| zone.to_timestamp(day.at(0, 0, 0, 0)).ok());
    midnight.unwrap_or(now).as_second()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes_and_what_older_versions_wrote() {
        let now = Stamp::now();
        let json = serde_json::to_string(&now).unwrap();
        assert_eq!(serde_json::from_str::<Stamp>(&json).unwrap(), now);

        let old: Stamp = serde_json::from_str(r#""2026-12-15T10:04:05.123456+01:00""#).unwrap();
        assert_eq!(old.millis(), 1_797_325_445_123);
        let utc: Stamp = serde_json::from_str(r#""2026-12-15T09:04:05.123456Z""#).unwrap();
        assert_eq!(utc, old);
    }

    #[test]
    fn the_time_since_boot_only_goes_on() {
        let before = since_boot();
        assert!(before > Duration::ZERO && since_boot() >= before);
    }

    #[test]
    fn writes_rfc_3339_with_an_offset() {
        let text = Stamp::now().to_string();
        assert_eq!(text.as_bytes()[10], b'T', "{text}");
        let zone = &text[text.len() - 6..];
        assert!(zone.starts_with('+') || zone.starts_with('-'), "{text}");
        assert_eq!(today().len(), 10);
    }

    #[test]
    fn the_next_midnight_is_when_tomorrow_starts_here() {
        let midnight = next_midnight();
        let away = midnight - Stamp::now().millis() / 1000;
        assert!((0..=25 * 60 * 60).contains(&away), "{away}");
        let text = Stamp::from_millis(midnight * 1000).unwrap().to_string();
        assert!(text.contains("T00:00:00"), "{text}");
    }
}
