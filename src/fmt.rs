//! Numbers and dates, as the screens show them.

use crate::engine::Currency;

pub fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn sats(n: u64) -> String {
    format!("{} sat", group_thousands(n))
}

pub fn signed_sats(n: u64, incoming: bool) -> String {
    format!("{}{}", if incoming { "+" } else { "-" }, sats(n))
}

/// An amount of fiat, e.g. `$12.50`.
pub fn fiat(value: f64, currency: Currency) -> String {
    let whole = value.abs().trunc() as u64;
    let cents = ((value.abs().fract() * 100.).round() as u64).min(99);
    let sign = if value < 0. { "-" } else { "" };
    if currency.decimals() == 0 {
        format!("{sign}{}{}", currency.symbol(), group_thousands(whole))
    } else {
        format!(
            "{sign}{}{}.{cents:02}",
            currency.symbol(),
            group_thousands(whole)
        )
    }
}

/// Typed fiat, with up to two decimals (none for yen), `.` or `,` before them. Empty input is
/// zero.
pub fn parse_fiat(text: &str, currency: Currency) -> Option<f64> {
    if text.is_empty() {
        return Some(0.);
    }
    let (whole, fraction) = text.split_once(['.', ',']).unwrap_or((text, ""));
    let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    if fraction.len() > currency.decimals() || !digits(whole) || !digits(fraction) {
        return None;
    }
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    format!("{}.{fraction}", if whole.is_empty() { "0" } else { whole })
        .parse()
        .ok()
}

/// `2026-11-16 14:03`, in UTC.
pub fn when(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60
    )
}

/// `5 minutes ago`, `in 3 hours`; the date of [`when`] for what is more than a week past.
pub fn relative(unix: u64) -> String {
    relative_to(unix, now())
}

/// Both: `5 minutes ago · 2026-11-16 14:03`.
pub fn relative_and_when(unix: u64) -> String {
    let relative = relative(unix);
    let absolute = when(unix);
    if relative == absolute {
        absolute
    } else {
        format!("{relative} · {absolute}")
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

fn relative_to(unix: u64, now: u64) -> String {
    let past = unix <= now;
    let distance = now.abs_diff(unix);
    if past && distance > WEEK {
        return when(unix);
    }
    if distance < MINUTE {
        return if past { "just now" } else { "in a moment" }.to_owned();
    }
    let (n, unit) = match distance {
        d if d < HOUR => (d / MINUTE, "minute"),
        d if d < DAY => (d / HOUR, "hour"),
        d => (d / DAY, "day"),
    };
    let plural = if n == 1 { "" } else { "s" };
    if past {
        format!("{n} {unit}{plural} ago")
    } else {
        format!("in {n} {unit}{plural}")
    }
}

/// An amount of msat in sats, with as many decimals as it needs: `1 sat`, `0.5 sat`.
pub fn msat(n: u64) -> String {
    let fraction = format!("{:03}", n % 1000);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        sats(n / 1000)
    } else {
        format!("{}.{fraction} sat", group_thousands(n / 1000))
    }
}

/// What a router charges for a hop: `1 sat + 0.1%`, or `no fee`.
pub fn hop_fee(base_msat: u64, ppm: u64) -> String {
    let percent = (ppm > 0).then(|| {
        let fraction = format!("{:04}", ppm % 10_000);
        let fraction = fraction.trim_end_matches('0');
        if fraction.is_empty() {
            format!("{}%", ppm / 10_000)
        } else {
            format!("{}.{fraction}%", ppm / 10_000)
        }
    });
    match ((base_msat > 0).then(|| msat(base_msat)), percent) {
        (Some(base), Some(percent)) => format!("{base} + {percent}"),
        (Some(fee), None) | (None, Some(fee)) => fee,
        (None, None) => "no fee".to_owned(),
    }
}

/// About how long something takes: `~40 s`, `~10 min`, `~2 h`.
pub fn about(secs: u64) -> String {
    match secs {
        s if s < MINUTE => format!("~{s} s"),
        s if s < HOUR => format!("~{} min", s.div_ceil(MINUTE)),
        s => format!("~{} h", s.div_ceil(HOUR)),
    }
}

/// `5f1c9d0a…2e1f0a9b`.
pub fn short(text: &str) -> String {
    if text.chars().count() <= 20 {
        return text.to_owned();
    }
    let head: String = text.chars().take(10).collect();
    let tail: String = text
        .chars()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fiat() {
        assert_eq!(parse_fiat("", Currency::Usd), Some(0.));
        assert_eq!(parse_fiat("12", Currency::Usd), Some(12.));
        assert_eq!(parse_fiat("12.5", Currency::Eur), Some(12.5));
        assert_eq!(parse_fiat("12,50", Currency::Eur), Some(12.5));
        assert_eq!(parse_fiat(".5", Currency::Usd), Some(0.5));
        assert_eq!(parse_fiat("1.234", Currency::Usd), None);
        assert_eq!(parse_fiat("1.5", Currency::Jpy), None);
        assert_eq!(parse_fiat("1500", Currency::Jpy), Some(1500.));
        assert_eq!(parse_fiat("-1", Currency::Usd), None);
        assert_eq!(parse_fiat(".", Currency::Usd), None);
        assert_eq!(parse_fiat("1e3", Currency::Usd), None);
    }

    #[test]
    fn formats_fiat() {
        assert_eq!(fiat(1234.5, Currency::Usd), "$1,234.50");
        assert_eq!(fiat(1500., Currency::Jpy), "¥1,500");
    }

    #[test]
    fn formats() {
        assert_eq!(group_thousands(1_234_567), "1,234,567");
        assert_eq!(group_thousands(12), "12");
        assert_eq!(when(0), "1970-01-01 00:00");
        assert_eq!(when(1_793_875_200), "2026-11-05 10:40");
    }

    #[test]
    fn hop_fees() {
        assert_eq!(msat(1000), "1 sat");
        assert_eq!(msat(500), "0.5 sat");
        assert_eq!(msat(1_234_050), "1,234.05 sat");
        assert_eq!(hop_fee(0, 0), "no fee");
        assert_eq!(hop_fee(1000, 0), "1 sat");
        assert_eq!(hop_fee(0, 1000), "0.1%");
        assert_eq!(hop_fee(0, 20_000), "2%");
        assert_eq!(hop_fee(1500, 1), "1.5 sat + 0.0001%");
        assert_eq!(about(40), "~40 s");
        assert_eq!(about(61), "~2 min");
        assert_eq!(about(2 * HOUR), "~2 h");
    }

    #[test]
    fn relative_dates() {
        let now = 1_793_875_200;
        assert_eq!(relative_to(now - 20, now), "just now");
        assert_eq!(relative_to(now - 60, now), "1 minute ago");
        assert_eq!(relative_to(now - 5 * MINUTE - 30, now), "5 minutes ago");
        assert_eq!(relative_to(now + 3 * HOUR + 59, now), "in 3 hours");
        assert_eq!(relative_to(now - 2 * DAY, now), "2 days ago");
        assert_eq!(relative_to(now - WEEK, now), "7 days ago");
        assert_eq!(relative_to(now - WEEK - 1, now), when(now - WEEK - 1));
        assert_eq!(relative_to(now + 10 * DAY, now), "in 10 days");
    }
}
