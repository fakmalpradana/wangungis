//! The value box: what a user types while a tool waits for a number.
//!
//! `5`, `2,5` or `2.5` (the comma is a decimal mark, as written in Indonesia),
//! `5;4` or `5x4` for two dimensions, an optional unit `mm`, `cm`, `m` or `ft`
//! per value (without one, the display unit), and a sign for the opposite
//! direction.
//! After a copy: `x5`, `5x`, `*5` or `5*` for five copies, `/5` or `5/` for five
//! copies spaced evenly up to the copy just made. `8s` for eight sides.
//! `30d` or `30°` for an angle in degrees, `1:12` for a slope (rise : run).

use std::num::NonZeroU32;

/// Parsed input, in meters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Vcb {
    One(f64),
    Two(f64, f64),
    /// Copies each as far as the first.
    Copies(NonZeroU32),
    /// Copies filling the distance to the first.
    Divide(NonZeroU32),
    /// Sides of a circle or polygon.
    Sides(u32),
    /// An angle, in degrees.
    Angle(f64),
    /// The angle of a slope typed as rise : run, in degrees. Apart from
    /// [`Vcb::Angle`] so that only the Protractor takes it.
    Slope(f64),
}

/// The unit lengths are shown in, and bare numbers are read in. The model itself
/// is always in meters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Unit {
    #[default]
    M,
    Cm,
    Mm,
    Ft,
}

impl Unit {
    pub const ALL: [Unit; 4] = [Unit::M, Unit::Cm, Unit::Mm, Unit::Ft];

    pub fn label(self) -> &'static str {
        match self {
            Unit::M => "m",
            Unit::Cm => "cm",
            Unit::Mm => "mm",
            Unit::Ft => "ft",
        }
    }

    /// Meters in one of this unit.
    pub fn meters(self) -> f64 {
        match self {
            Unit::M => 1.0,
            Unit::Cm => 1e-2,
            Unit::Mm => 1e-3,
            Unit::Ft => 0.3048,
        }
    }

    /// `meters` for reading. Precision comes with the unit: all four resolve
    /// a millimeter or close to it (ft: 3 mm).
    // ponytail: fixed decimals; a precision setting when someone needs one.
    pub fn format(self, meters: f64) -> String {
        let decimals = match self {
            Unit::M => 3,
            Unit::Cm => 1,
            Unit::Mm => 0,
            Unit::Ft => 2,
        };
        format!("{:.*} {}", decimals, meters / self.meters(), self.label())
    }
}

/// More copies than this in one go is a typing error, not a model.
const MAX_COPIES: u32 = 1_000;

fn count(text: &str) -> Option<NonZeroU32> {
    let t = text.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    NonZeroU32::new(t.parse().ok()?).filter(|n| n.get() <= MAX_COPIES)
}

/// `x5`, `5x`, `*5`, `5*`, `/5` or `5/`.
fn array(text: &str) -> Option<Vcb> {
    let t = text.trim();
    let side = |mark: &[char]| t.strip_prefix(mark).or(t.strip_suffix(mark));
    if let Some(n) = side(&['x', '*']) {
        return Some(Vcb::Copies(count(n)?));
    }
    Some(Vcb::Divide(count(side(&['/'])?)?))
}

fn length(text: &str, bare: Unit) -> Option<f64> {
    let t = text.trim().to_ascii_lowercase();
    let (number_text, unit) = if let Some(n) = t.strip_suffix("mm") {
        (n, Unit::Mm)
    } else if let Some(n) = t.strip_suffix("cm") {
        (n, Unit::Cm)
    } else if let Some(n) = t.strip_suffix("ft") {
        (n, Unit::Ft)
    } else if let Some(n) = t.strip_suffix('m') {
        (n, Unit::M)
    } else {
        (t.as_str(), bare)
    };
    Some(number(number_text)? * unit.meters())
}

fn number(text: &str) -> Option<f64> {
    let number = text.trim().replace(',', ".");
    // Plain decimals only: Rust's parser would also take "inf" and "1e3".
    if !number
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+'))
    {
        return None;
    }
    let v: f64 = number.parse().ok()?;
    v.is_finite().then_some(v)
}

/// [`parse_in`] for values that are no lengths, such as a scale factor or
/// degrees: a bare number stays that number.
pub fn parse(text: &str) -> Option<Vcb> {
    parse_in(text, Unit::M)
}

/// `None` when the text is not one or two valid lengths. A length without a
/// unit is in `bare`.
pub fn parse_in(text: &str, bare: Unit) -> Option<Vcb> {
    let lower = text.to_ascii_lowercase();
    if let Some(v) = array(&lower) {
        return Some(v);
    }
    if let Some((rise, run)) = lower.split_once(':') {
        let run = number(run).filter(|r| *r > 0.0)?;
        return Some(Vcb::Slope(number(rise)?.atan2(run).to_degrees()));
    }
    if let Some(n) = lower.trim().strip_suffix('s') {
        return count(n).map(|n| Vcb::Sides(n.get()));
    }
    if let Some(n) = lower.trim().strip_suffix(['d', '°']) {
        return number(n).map(Vcb::Angle);
    }
    let parts: Vec<&str> = lower.split([';', 'x']).collect();
    match parts[..] {
        [a] => Some(Vcb::One(length(a, bare)?)),
        [a, b] => Some(Vcb::Two(length(a, bare)?, length(b, bare)?)),
        _ => None,
    }
}

/// The size of a window or door: width, height, then sill and depth.
pub fn parse_opening(text: &str, bare: Unit) -> Option<Vec<f64>> {
    let lower = text.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split([';', 'x']).collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    parts.iter().map(|p| length(p, bare)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides() {
        assert_eq!(parse("8s"), Some(Vcb::Sides(8)));
        assert_eq!(parse(" 48S "), Some(Vcb::Sides(48)));
        for t in ["s", "0s", "-3s", "2,5s", "s8"] {
            assert_eq!(parse(t), None, "{t}");
        }
    }

    #[test]
    fn angles() {
        for (t, want) in [
            ("30d", 30.0),
            ("30°", 30.0),
            (" 2,5D ", 2.5),
            ("-15.5d", -15.5),
            ("0d", 0.0),
        ] {
            assert_eq!(parse(t), Some(Vcb::Angle(want)), "{t}");
        }
        for t in ["d", "°", "30dd", "infd", "1e3d", "5;30d", "30md"] {
            assert_eq!(parse(t), None, "{t}");
        }
    }

    #[test]
    fn array_counts() {
        let n = |v| NonZeroU32::new(v).unwrap();
        for t in ["x5", "5x", "*5", "5*", " x5 ", "X5"] {
            assert_eq!(parse(t), Some(Vcb::Copies(n(5))), "{t}");
        }
        for t in ["/5", "5/"] {
            assert_eq!(parse(t), Some(Vcb::Divide(n(5))), "{t}");
        }
        for t in [
            "x0",
            "/0",
            "x",
            "/",
            "x-1",
            "x1,5",
            "x1001",
            "x99999999999",
            "x5x",
        ] {
            assert_eq!(parse(t), None, "{t}");
        }
        // Two dimensions are not taken for an array.
        assert_eq!(parse("5x4"), Some(Vcb::Two(5.0, 4.0)));
    }

    #[test]
    fn valid_input() {
        for (text, want) in [
            ("5", Vcb::One(5.0)),
            ("2,5", Vcb::One(2.5)),
            ("2.5", Vcb::One(2.5)),
            (" -1,5 m ", Vcb::One(-1.5)),
            ("+3", Vcb::One(3.0)),
            ("250cm", Vcb::One(2.5)),
            ("1500 mm", Vcb::One(1.5)),
            ("0.5M", Vcb::One(0.5)),
            ("5;4", Vcb::Two(5.0, 4.0)),
            ("5x4", Vcb::Two(5.0, 4.0)),
            ("5 X 4", Vcb::Two(5.0, 4.0)),
            ("2,5;4000mm", Vcb::Two(2.5, 4.0)),
            ("-5;4", Vcb::Two(-5.0, 4.0)),
        ] {
            assert_eq!(parse(text), Some(want), "{text:?}");
        }
    }

    #[test]
    fn a_bare_number_is_in_the_display_unit() {
        let near = |v: Option<Vcb>, want: f64| match v {
            Some(Vcb::One(got)) => assert!((got - want).abs() < 1e-12, "{got} != {want}"),
            other => panic!("{other:?}"),
        };
        near(parse_in("5000", Unit::Mm), 5.0);
        near(parse_in("250", Unit::Cm), 2.5);
        near(parse_in("10", Unit::Ft), 3.048);
        near(parse_in("5", Unit::M), 5.0);
        // A written unit overrides it.
        near(parse_in("2m", Unit::Mm), 2.0);
        near(parse_in("10ft", Unit::M), 3.048);
        near(parse_in("2,5 FT", Unit::Mm), 0.762);
        assert_eq!(parse_in("5000;2m", Unit::Mm), Some(Vcb::Two(5.0, 2.0)));
        // What is no length does not scale.
        assert_eq!(parse_in("30d", Unit::Mm), Some(Vcb::Angle(30.0)));
        assert_eq!(parse_in("8s", Unit::Mm), Some(Vcb::Sides(8)));
        assert_eq!(
            parse_in("x5", Unit::Mm),
            Some(Vcb::Copies(NonZeroU32::new(5).unwrap()))
        );
    }

    #[test]
    fn lengths_are_shown_in_the_unit() {
        assert_eq!(Unit::M.format(2.5), "2.500 m");
        assert_eq!(Unit::Cm.format(2.5), "250.0 cm");
        assert_eq!(Unit::Mm.format(2.5), "2500 mm");
        assert_eq!(Unit::Ft.format(3.048), "10.00 ft");
    }

    #[test]
    fn opening_sizes() {
        for (text, want) in [
            ("1,5;1,2", vec![1.5, 1.2]),
            ("1.5x1.2x0.9", vec![1.5, 1.2, 0.9]),
            ("150CM X 1.2M", vec![1.5, 1.2]),
            ("150cm ; 1,2 ; 0 ; 15 cm", vec![1.5, 1.2, 0.0, 0.15]),
        ] {
            assert_eq!(parse_opening(text, Unit::M), Some(want), "{text:?}");
        }
        assert_eq!(parse_opening("500;250", Unit::Cm), Some(vec![5.0, 2.5]));
        for text in ["", "3", "x5", "5x", "5x4s", "30d", "1;", "1;2;3;4;5", "a;b"] {
            assert_eq!(parse_opening(text, Unit::M), None, "{text:?}");
        }
    }

    #[test]
    fn invalid_input() {
        for text in [
            "", " ", "abc", "5;", ";4", "1;2;3", "1x2x3", "1,2,3", "1.2.3", "inf", "nan", "1e3",
            "m", "-", "5 km", "5m m", "--5", "ft", "5 ftt",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }
}
