//! What the keys of the amount keypad do, for the app's keypad and the payment portal's page
//! alike: an amount is typed as text, in sats or in a fiat currency.

use crate::{engine::Currency, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Digit(u8),
    /// The decimal separator, where a fiat currency has decimals.
    Separator,
    Clear,
    Backspace,
}

/// What an amount is typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Sats,
    Fiat(Currency),
}

impl Unit {
    pub fn code(self) -> &'static str {
        match self {
            Unit::Sats => "sat",
            Unit::Fiat(currency) => currency.code(),
        }
    }
}

const MAX_SAT_DIGITS: usize = 10;
const MAX_FIAT_DIGITS: usize = 9;

impl Key {
    /// What the key is called in the actions of the portal's page.
    pub fn name(self) -> String {
        match self {
            Key::Digit(d) => d.to_string(),
            Key::Separator => "separator".into(),
            Key::Clear => "clear".into(),
            Key::Backspace => "backspace".into(),
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "separator" => Some(Key::Separator),
            "clear" => Some(Key::Clear),
            "backspace" => Some(Key::Backspace),
            _ => name.parse().ok().filter(|d| *d <= 9).map(Key::Digit),
        }
    }

    /// What is written on it.
    pub fn label(self) -> String {
        match self {
            Key::Digit(d) => d.to_string(),
            Key::Separator => ".".into(),
            Key::Clear => "C".into(),
            Key::Backspace => "⌫".into(),
        }
    }
}

/// The keys, a row at a time: a decimal separator where `C` is when the amount has decimals.
pub fn rows(unit: Unit) -> [[Key; 3]; 4] {
    let corner = match unit {
        Unit::Fiat(currency) if currency.decimals() > 0 => Key::Separator,
        _ => Key::Clear,
    };
    [
        [Key::Digit(1), Key::Digit(2), Key::Digit(3)],
        [Key::Digit(4), Key::Digit(5), Key::Digit(6)],
        [Key::Digit(7), Key::Digit(8), Key::Digit(9)],
        [corner, Key::Digit(0), Key::Backspace],
    ]
}

/// `text` after `key` is pressed, or `None` if the key can do nothing to it.
pub fn press(text: &str, key: Key, unit: Unit) -> Option<String> {
    match key {
        Key::Digit(d) => {
            let digit = char::from_digit(u32::from(d), 10)?;
            let (whole, fraction) = match text.split_once('.') {
                Some((whole, fraction)) => (whole, Some(fraction)),
                None => (text, None),
            };
            let room = match (unit, fraction) {
                (Unit::Fiat(currency), Some(fraction)) => fraction.len() < currency.decimals(),
                (Unit::Fiat(_), None) => whole.len() < MAX_FIAT_DIGITS,
                (Unit::Sats, _) => whole.len() < MAX_SAT_DIGITS,
            };
            if !room {
                return None;
            }
            // No leading zeros.
            let mut next = if text == "0" {
                String::new()
            } else {
                text.to_owned()
            };
            if next.is_empty() && d == 0 && unit == Unit::Sats {
                return None;
            }
            next.push(digit);
            Some(next)
        }
        Key::Separator => match unit {
            Unit::Fiat(currency) if currency.decimals() > 0 && !text.contains('.') => {
                Some(if text.is_empty() {
                    "0.".to_owned()
                } else {
                    format!("{text}.")
                })
            }
            _ => None,
        },
        Key::Clear => (!text.is_empty()).then(String::new),
        Key::Backspace => {
            let mut next = text.to_owned();
            next.pop().map(|_| next)
        }
    }
}

/// The sats typed, zero for none.
pub fn sats(text: &str) -> u64 {
    text.parse().unwrap_or(0)
}

/// The amount of fiat typed, zero for none.
pub fn fiat(text: &str, currency: Currency) -> f64 {
    fmt::parse_fiat(text, currency).unwrap_or(0.)
}

/// `text` as it shows above the keypad: `1,234 sat`, `$12.5` as typed so far.
pub fn shown(text: &str, unit: Unit) -> String {
    match unit {
        Unit::Sats => fmt::sats(sats(text)),
        Unit::Fiat(currency) => {
            let (whole, fraction) = match text.split_once('.') {
                Some((whole, fraction)) => (whole, Some(fraction)),
                None => (text, None),
            };
            let whole = fmt::group_thousands(whole.parse().unwrap_or(0));
            match fraction {
                Some(fraction) => format!("{}{whole}.{fraction}", currency.symbol()),
                None => format!("{}{whole}", currency.symbol()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(keys: &[Key], unit: Unit) -> String {
        keys.iter().fold(String::new(), |text, key| {
            press(&text, *key, unit).unwrap_or(text)
        })
    }

    #[test]
    fn types_sats() {
        use Key::*;
        assert_eq!(typed(&[Digit(0), Digit(2), Digit(1)], Unit::Sats), "21");
        assert_eq!(typed(&[Digit(2), Digit(1), Backspace], Unit::Sats), "2");
        assert_eq!(typed(&[Digit(2), Separator, Clear], Unit::Sats), "");
        assert_eq!(press("1234567890", Digit(1), Unit::Sats), None);
        assert_eq!(press("", Backspace, Unit::Sats), None);
        assert_eq!(shown("1234", Unit::Sats), "1,234 sat");
    }

    #[test]
    fn types_fiat() {
        use Key::*;
        let eur = Unit::Fiat(Currency::Eur);
        assert_eq!(
            typed(&[Separator, Digit(5), Digit(0), Digit(1)], eur),
            "0.50"
        );
        assert_eq!(typed(&[Digit(0), Digit(0), Digit(3)], eur), "3");
        assert_eq!(press("12.", Separator, eur), None);
        assert_eq!(shown("1234.5", eur), "€1,234.5");
        assert_eq!(shown("", eur), "€0");

        let yen = Unit::Fiat(Currency::Jpy);
        assert_eq!(rows(yen)[3][0], Clear);
        assert_eq!(rows(eur)[3][0], Separator);
        assert_eq!(press("15", Separator, yen), None);
    }

    #[test]
    fn names_keys() {
        for key in rows(Unit::Fiat(Currency::Usd)).into_iter().flatten() {
            assert_eq!(Key::from_name(&key.name()), Some(key));
        }
        assert_eq!(Key::from_name("12"), None);
    }
}
