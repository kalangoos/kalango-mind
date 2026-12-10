//! Dates of the service (RFC 3339, UTC) as the person reads them: local time, day first (`18/11/2026 16:05`).
//! A text that does not parse is shown as it came, never guessed.

use gtk::glib;

fn local(rfc: &str) -> Option<glib::DateTime> {
    glib::DateTime::from_iso8601(rfc, None)
        .ok()?
        .to_local()
        .ok()
}

/// `18/11/2026 16:05`.
pub fn short(rfc: &str) -> String {
    local(rfc)
        .and_then(|d| d.format("%d/%m/%Y %H:%M").ok())
        .map_or_else(|| rfc.to_owned(), |s| s.to_string())
}

/// `18/11/2026`.
pub fn day(rfc: &str) -> String {
    local(rfc)
        .and_then(|d| d.format("%d/%m/%Y").ok())
        .map_or_else(|| rfc.to_owned(), |s| s.to_string())
}

/// `18/11`, for the dense rows of a list.
pub fn day_month(rfc: &str) -> String {
    local(rfc)
        .and_then(|d| d.format("%d/%m").ok())
        .map_or_else(|| rfc.to_owned(), |s| s.to_string())
}

/// `03/2025`, a point picked on a time axis (seconds since the epoch), in local time.
pub fn month_of(epoch: i64) -> String {
    glib::DateTime::from_unix_local(epoch)
        .ok()
        .and_then(|d| d.format("%m/%Y").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Seconds since the epoch, for ordering and for drawing a time axis.
pub fn epoch(rfc: &str) -> Option<i64> {
    glib::DateTime::from_iso8601(rfc, None)
        .ok()
        .map(|d| d.to_unix())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_dates_read_day_first_and_garbage_stays_as_it_came() {
        let s = short("2026-11-18T16:05:00Z");
        assert_eq!(s.len(), 16, "{s}");
        assert!(s.contains("/11/2026"), "{s}");
        assert_eq!(day("2026-11-18T12:00:00Z"), "18/11/2026");
        assert_eq!(day_month("2026-11-18T12:00:00Z"), "18/11");
        assert_eq!(short("ontem"), "ontem");
        assert_eq!(epoch("1970-01-01T00:01:00Z"), Some(60));
        assert_eq!(epoch("x"), None);
    }
}
