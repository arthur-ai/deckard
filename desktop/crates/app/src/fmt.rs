//! Times and counts as the viewer writes them (`viewer/public/app.js`: `ago`, `exact`,
//! `duration`, `plural`).

use chrono::{DateTime, Local, Utc};

pub fn ago(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let s = (now - t).num_milliseconds() as f64 / 1000.0;
    let r = |x: f64| x.round() as i64;
    if s < 45.0 {
        "just now".into()
    } else if s < 3600.0 {
        format!("{} min ago", r(s / 60.0).max(1))
    } else if s < 86400.0 {
        format!("{} h ago", r(s / 3600.0))
    } else if s < 7.0 * 86400.0 {
        format!("{} d ago", r(s / 86400.0))
    } else {
        t.with_timezone(&Local).format("%b %-d, %Y").to_string()
    }
}

/// The local date and time, for when the exact moment matters.
pub fn exact(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn duration(d: std::time::Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", d.as_secs_f64())
    } else {
        format!("{} min", (d.as_secs_f64() / 60.0).round())
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn ago_reads_like_the_viewer() {
        let now = Utc::now();
        assert_eq!(ago(now - Duration::seconds(10), now), "just now");
        assert_eq!(ago(now - Duration::minutes(5), now), "5 min ago");
        assert_eq!(ago(now - Duration::hours(3), now), "3 h ago");
        assert_eq!(ago(now - Duration::days(2), now), "2 d ago");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(std::time::Duration::from_millis(250)), "250 ms");
        assert_eq!(duration(std::time::Duration::from_millis(7100)), "7.1 s");
        assert_eq!(plural(1, "agent", "agents"), "1 agent");
        assert_eq!(plural(3, "agent", "agents"), "3 agents");
    }
}
