//! Tally's value formats, turned into exact numbers.
//!
//! Money is kept as whole paise in an `i64` and quantities as thousandths of a unit, so no
//! amount is ever rounded through floating point. Tally's sign convention is kept as is:
//! a negative amount is a debit, a positive amount is a credit.

/// "-1,23,456.50", "1234.5 Dr", "₹ 100", "-$10 @ ₹83.00/$ = -₹830.00" -> paise.
pub fn amount(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // Foreign currency amounts end with "= <amount in company currency>".
    let s = match s.rfind('=') {
        Some(i) => s[i + 1..].trim(),
        None => s,
    };
    let (body, dr_cr) = strip_dr_cr(s);
    let v = decimal(body, 2)?;
    Some(match dr_cr {
        Some(true) => -v.abs(),
        Some(false) => v.abs(),
        None => v,
    })
}

fn strip_dr_cr(s: &str) -> (&str, Option<bool>) {
    let t = s.trim_end();
    let lower = t.to_ascii_lowercase();
    if lower.ends_with("dr") {
        (&t[..t.len() - 2], Some(true))
    } else if lower.ends_with("cr") {
        (&t[..t.len() - 2], Some(false))
    } else {
        (t, None)
    }
}

/// A decimal number scaled to `places` (2 for paise, 3 for quantities), rounding half away
/// from zero. Commas, spaces and currency symbols before the digits are ignored.
pub fn decimal(s: &str, places: u32) -> Option<i64> {
    let mut neg = false;
    let mut int: i128 = 0;
    let mut frac: i128 = 0;
    let mut frac_digits = 0u32;
    let mut round_digit: Option<u32> = None;
    let mut seen_digit = false;
    let mut in_frac = false;
    for c in s.chars() {
        match c {
            '-' | '(' if !seen_digit => neg = true,
            '0'..='9' => {
                seen_digit = true;
                let d = c as u32 - '0' as u32;
                if in_frac {
                    if frac_digits < places {
                        frac = frac * 10 + d as i128;
                        frac_digits += 1;
                    } else if round_digit.is_none() {
                        round_digit = Some(d);
                    }
                } else {
                    int = int.checked_mul(10)?.checked_add(d as i128)?;
                }
            }
            '.' if !in_frac && seen_digit => in_frac = true,
            ',' | ' ' | '\u{a0}' if !in_frac => {}
            _ if !seen_digit => {}
            _ => break,
        }
    }
    if !seen_digit {
        return None;
    }
    while frac_digits < places {
        frac *= 10;
        frac_digits += 1;
    }
    let mut v = int.checked_mul(10i128.pow(places))?.checked_add(frac)?;
    if round_digit.is_some_and(|d| d >= 5) {
        v += 1;
    }
    let v = if neg { -v } else { v };
    i64::try_from(v).ok()
}

/// A quantity with its unit: " 10.500 Nos" -> (10500, "Nos"). A missing unit is "".
pub fn quantity(s: &str) -> Option<(i64, String)> {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|(i, c)| {
            !(c.is_ascii_digit() || matches!(c, '.' | ',' | '-')) && (*i > 0 || *c != '-')
        })
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    let qty = decimal(&s[..end], 3)?;
    Some((qty, s[end..].trim().to_string()))
}

/// A rate: "120.00/Nos" -> (12000 paise, "Nos").
pub fn rate(s: &str) -> Option<(i64, String)> {
    let s = s.trim();
    let (num, unit) = match s.split_once('/') {
        Some((n, u)) => (n, u.trim().to_string()),
        None => (s, String::new()),
    };
    Some((amount(num)?, unit))
}

/// "20240401" or "1-Apr-2024" -> "2024-04-01".
pub fn date(s: &str) -> Option<String> {
    let s = s.trim();
    if s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()) {
        let (y, m, d) = (&s[..4], &s[4..6], &s[6..8]);
        return valid(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    }
    let parts: Vec<&str> = s.split(['-', ' ', '/']).filter(|p| !p.is_empty()).collect();
    if parts.len() == 3 {
        let d: u32 = parts[0].parse().ok()?;
        let m = month(parts[1])?;
        let mut y: i32 = parts[2].parse().ok()?;
        if y < 100 {
            y += 2000;
        }
        return valid(y, m, d);
    }
    None
}

fn valid(y: i32, m: u32, d: u32) -> Option<String> {
    if !(1900..=2200).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

fn month(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse::<u32>() {
        return Some(n);
    }
    const M: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let l = s.to_ascii_lowercase();
    M.iter()
        .position(|m| l.starts_with(m))
        .map(|i| i as u32 + 1)
}

/// "2024-04-01" -> "1-Apr-2024", the form Tally's date variables accept everywhere.
pub fn tally_date(iso: &str) -> String {
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let y = &iso[..4];
    let m: usize = iso[5..7].parse().unwrap_or(1);
    let d: u32 = iso[8..10].parse().unwrap_or(1);
    format!("{d}-{}-{y}", M[m.clamp(1, 12) - 1])
}

pub fn yes(s: Option<&str>) -> bool {
    s.is_some_and(|v| v.trim().eq_ignore_ascii_case("yes"))
}

/// A GST rate such as "18" or "2.5" in basis points (1800, 250).
pub fn percent_bp(s: &str) -> Option<i32> {
    decimal(s, 2).and_then(|v| i32::try_from(v).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_exact_paise_with_tally_signs() {
        assert_eq!(amount("-1,23,456.50"), Some(-12_345_650));
        assert_eq!(amount("1234.5"), Some(123_450));
        assert_eq!(amount(" 1234.50 Dr"), Some(-123_450));
        assert_eq!(amount("1234.50 Cr"), Some(123_450));
        assert_eq!(amount("₹ 100"), Some(10_000));
        assert_eq!(amount("Rs. 100.10"), Some(10_010));
        assert_eq!(amount("-$10.00 @ ₹83.25/$ = -₹832.50"), Some(-83_250));
        assert_eq!(amount("0.005"), Some(1));
        assert_eq!(amount("-0.004"), Some(0));
        assert_eq!(amount(""), None);
        assert_eq!(amount("abc"), None);
    }

    #[test]
    fn quantities_and_rates_keep_their_units() {
        assert_eq!(quantity(" 10.500 Nos"), Some((10_500, "Nos".into())));
        assert_eq!(quantity("-4 Box of 10"), Some((-4_000, "Box of 10".into())));
        assert_eq!(quantity("12"), Some((12_000, String::new())));
        assert_eq!(rate("120.00/Nos"), Some((12_000, "Nos".into())));
        assert_eq!(rate("₹ 1,050.25/Kg"), Some((105_025, "Kg".into())));
    }

    #[test]
    fn dates_in_both_tally_forms() {
        assert_eq!(date("20240401").as_deref(), Some("2024-04-01"));
        assert_eq!(date("1-Apr-2024").as_deref(), Some("2024-04-01"));
        assert_eq!(date("31-Mar-25").as_deref(), Some("2025-03-31"));
        assert_eq!(date("20241345"), None);
        assert_eq!(tally_date("2024-04-01"), "1-Apr-2024");
    }

    #[test]
    fn gst_rates_in_basis_points() {
        assert_eq!(percent_bp("18"), Some(1800));
        assert_eq!(percent_bp("2.5"), Some(250));
    }
}
