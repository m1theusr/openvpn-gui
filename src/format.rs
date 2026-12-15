//! Human-friendly formatting helpers.

const KIB: f64 = 1024.0;
const MIB: f64 = KIB * 1024.0;
const GIB: f64 = MIB * 1024.0;

pub fn bytes(n: u64) -> String {
    let v = n as f64;
    if v < KIB {
        format!("{n} B")
    } else if v < MIB {
        format!("{:.1} KB", v / KIB)
    } else if v < GIB {
        format!("{:.1} MB", v / MIB)
    } else {
        format!("{:.2} GB", v / GIB)
    }
}

pub fn rate(bytes_per_sec: f64) -> String {
    let v = bytes_per_sec.max(0.0);
    if v < KIB {
        format!("{v:.0} B/s")
    } else if v < MIB {
        format!("{:.1} KB/s", v / KIB)
    } else {
        format!("{:.1} MB/s", v / MIB)
    }
}

/// `HH:MM:SS`, growing to `Nd HH:MM:SS` for long sessions.
pub fn duration(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if d > 0 {
        format!("{d}d {h:02}:{m:02}:{s:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    }
}

/// Localised date/time for a unix timestamp, e.g. "15 Dec 2026, 10:28".
pub fn timestamp(unix: i64) -> String {
    glib::DateTime::from_unix_local(unix)
        .and_then(|dt| dt.format("%d %b %Y, %H:%M"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "—".into())
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn formats_rate() {
        assert_eq!(rate(-5.0), "0 B/s");
        assert_eq!(rate(512.0), "512 B/s");
        assert_eq!(rate(2048.0), "2.0 KB/s");
        assert_eq!(rate(3.0 * 1024.0 * 1024.0), "3.0 MB/s");
    }

    #[test]
    fn formats_duration() {
        assert_eq!(duration(0), "00:00:00");
        assert_eq!(duration(3725), "01:02:05");
        assert_eq!(duration(90_061), "1d 01:01:01");
    }
}
