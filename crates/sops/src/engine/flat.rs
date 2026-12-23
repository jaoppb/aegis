//! How `sops` writes a typed value into a dotenv or INI file.

use zeroize::Zeroizing;

use crate::engine::sealed::{Clear, Kind};

/// Go's `FormatFloat(value, 'G', -1, 64)`, with a decimal digit added to a text that would read as
/// an integer.
fn float(text: &str) -> String {
    let Ok(value) = text.parse::<f64>() else {
        return text.to_owned();
    };
    if !value.is_finite() {
        return text.to_owned();
    }
    let scientific = format!("{value:E}");
    let exponent = scientific.split_once('E');
    let exponent = exponent.and_then(|(mantissa, power)| Some((mantissa, power.parse().ok()?)));
    match exponent {
        Some((mantissa, power)) if !(-4..6).contains(&power) => scientific_text(mantissa, power),
        _ => with_decimal(&format!("{value}")),
    }
}

fn scientific_text(mantissa: &str, power: i32) -> String {
    let sign = if power < 0 { '-' } else { '+' };
    format!("{mantissa}E{sign}{:02}", power.unsigned_abs())
}

fn with_decimal(text: &str) -> String {
    let dotted = text.contains('.');
    format!("{text}{}", if dotted { "" } else { ".0" })
}

/// The text of `clear` as a dotenv or INI file holds it.
pub(super) fn text_of(clear: &Clear) -> Zeroizing<String> {
    Zeroizing::new(match clear.kind() {
        Kind::Bool => clear.text().to_lowercase(),
        Kind::Float => float(clear.text()),
        _ => clear.text().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::float;

    #[test]
    fn floats_are_written_as_go_writes_them() {
        assert_eq!(float("3.5"), "3.5");
        assert_eq!(float("3"), "3.0");
        assert_eq!(float("1000000"), "1E+06");
        assert_eq!(float("0.000001"), "1E-06");
        assert_eq!(float("-0"), "-0.0");
    }
}
