//! Labels shared by the tray and the Now Playing window: clock times and
//! dates in the user's locale, and "what is playing" lines.

use std::sync::LazyLock;

use chrono::{Local, NaiveDate, NaiveTime, TimeDelta};

use crate::player::Player;
use crate::tracks::Time;

pub const MENU_TEXT_MAX: usize = 60;

/// Shorten long menu labels.
pub fn menu_text(text: &str) -> String {
    if text.chars().count() > MENU_TEXT_MAX {
        let short: String = text.chars().take(MENU_TEXT_MAX - 1).collect();
        format!("{}…", short.trim_end())
    } else {
        text.to_string()
    }
}

static LOCALE: LazyLock<chrono::Locale> = LazyLock::new(|| {
    let name = ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .filter_map(|var| std::env::var(var).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    let name = name.split(['.', '@']).next().unwrap_or("");
    chrono::Locale::try_from(name).unwrap_or(chrono::Locale::POSIX)
});

/// Whether the locale writes clock times with AM/PM.
static TWELVE_HOUR: LazyLock<bool> = LazyLock::new(|| {
    let afternoon = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_time(NaiveTime::from_hms_opt(13, 0, 0).unwrap());
    !afternoon.and_utc().format_localized("%X", *LOCALE).to_string().contains("13")
});

/// Local clock time in the user's locale format (e.g. 7:03 AM or 07:03).
pub fn time_text(t: Time) -> String {
    let local = t.with_timezone(&Local);
    let format = if *TWELVE_HOUR { "%-I:%M %p" } else { "%H:%M" };
    local.format_localized(format, *LOCALE).to_string()
}

pub fn day_text(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        "Today".into()
    } else if Some(day) == today.checked_sub_signed(TimeDelta::days(1)) {
        "Yesterday".into()
    } else {
        day.format_localized("%A %-d %B", *LOCALE).to_string()
    }
}

/// e.g. 'Thu 3 Dec, 8:12 AM' in local time.
pub fn airtime_text(t: Time) -> String {
    let local = t.with_timezone(&Local);
    format!("{}, {}", local.format_localized("%a %-d %b", *LOCALE), time_text(t))
}

/// One line saying what is playing: live, or which archived show and when.
pub fn source_text(player: &Player) -> String {
    let Some(show) = player.archive_show() else { return "Live".into() };
    match player.airtime() {
        Some(when) => format!("Archive: {}, {}", show.name, airtime_text(when)),
        None => format!("Archive: {}", show.name),
    }
}

/// One archive airing as a menu label: "Today, 7:00 AM  ·  Hosts".
pub fn airing_text(start: Time, hosts: &[String], today: NaiveDate) -> String {
    let local = start.with_timezone(&Local);
    let when = format!("{}, {}", day_text(local.date_naive(), today), time_text(start));
    let hosts = hosts.join(" & ");
    menu_text(&if hosts.is_empty() { when } else { format!("{when}  ·  {hosts}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_text_shortens() {
        assert_eq!(menu_text("short"), "short");
        let long = "x".repeat(80);
        let short = menu_text(&long);
        assert_eq!(short.chars().count(), MENU_TEXT_MAX);
        assert!(short.ends_with('…'));
    }

    #[test]
    fn day_names() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        assert_eq!(day_text(today, today), "Today");
        assert_eq!(day_text(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(), today), "Yesterday");
        assert!(day_text(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), today).contains('1'));
    }
}
