use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decimal {
    Comma,
    Dot,
}

impl Decimal {
    fn separators(self) -> (char, char) {
        match self {
            Decimal::Comma => (',', '.'),
            Decimal::Dot => ('.', ','),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Number(Decimal),
    Date,
    Text,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Number(Decimal::Comma) => "number 1.234,56",
            Kind::Number(Decimal::Dot) => "number 1,234.56",
            Kind::Date => "date",
            Kind::Text => "text",
        }
    }

    pub fn is_number(self) -> bool {
        matches!(self, Kind::Number(_))
    }

    pub fn decimal(self) -> Option<Decimal> {
        match self {
            Kind::Number(decimal) => Some(decimal),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Kind::Number(Decimal::Comma) => Kind::Number(Decimal::Dot),
            Kind::Number(Decimal::Dot) => Kind::Date,
            Kind::Date => Kind::Text,
            Kind::Text => Kind::Number(Decimal::Comma),
        }
    }
}

pub type Date = (u16, u8, u8);

fn number_body(raw: &str) -> Option<&str> {
    let text = raw.trim();
    let text = text.strip_prefix("R$").map(str::trim).unwrap_or(text);
    let valid = text.bytes().any(|b| b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',' | b'-' | b'+'));
    valid.then_some(text)
}

pub fn parse_number(raw: &str, decimal: Decimal) -> Option<f64> {
    let text = number_body(raw)?;
    let (decimal_mark, group_mark) = decimal.separators();
    let (integer, fraction) = text.split_once(decimal_mark).unwrap_or((text, ""));
    if fraction.contains([decimal_mark, group_mark]) {
        return None;
    }
    let mut normalized = integer.replace(group_mark, "");
    if !fraction.is_empty() {
        normalized.push('.');
        normalized.push_str(fraction);
    }
    normalized.parse().ok()
}

pub fn parse_number_auto(raw: &str) -> Option<f64> {
    parse_number(raw, detect_decimal([raw].into_iter()))
}

pub fn detect_decimal<'a>(values: impl Iterator<Item = &'a str>) -> Decimal {
    let mut comma_votes = 0usize;
    let mut dot_votes = 0usize;
    let mut ungrouped_thousands = false;
    let mut ambiguous_dot = false;

    for value in values {
        let Some(text) = number_body(value) else {
            continue;
        };
        let digits = text.trim_start_matches(['-', '+']);
        let dots = digits.matches('.').count();
        let commas = digits.matches(',').count();
        let vote = match (dots, commas) {
            (0, 0) => {
                ungrouped_thousands |= digits.len() > 3;
                None
            }
            (1.., 1..) if digits.rfind(',') > digits.rfind('.') => Some(Decimal::Comma),
            (1.., 1..) => Some(Decimal::Dot),
            (2.., 0) => Some(Decimal::Comma),
            (0, 2..) => Some(Decimal::Dot),
            (1, 0) if looks_like_grouping(digits, '.') => {
                ambiguous_dot = true;
                None
            }
            (1, 0) => Some(Decimal::Dot),
            (0, 1) if looks_like_grouping(digits, ',') => None,
            (0, 1) => Some(Decimal::Comma),
        };
        match vote {
            Some(Decimal::Comma) => comma_votes += 1,
            Some(Decimal::Dot) => dot_votes += 1,
            None => {}
        }
    }

    match comma_votes.cmp(&dot_votes) {
        Ordering::Greater => Decimal::Comma,
        Ordering::Less => Decimal::Dot,
        Ordering::Equal if ambiguous_dot && ungrouped_thousands => Decimal::Dot,
        Ordering::Equal => Decimal::Comma,
    }
}

fn looks_like_grouping(digits: &str, separator: char) -> bool {
    let Some((integer, fraction)) = digits.split_once(separator) else {
        return false;
    };
    fraction.len() == 3 && (1..=3).contains(&integer.len()) && !integer.starts_with('0')
}

pub fn parse_date(raw: &str) -> Option<Date> {
    let text = raw.trim();
    let text = text.get(..10).unwrap_or(text);
    let bytes = text.as_bytes();
    if bytes.len() != 10 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<u16>().ok();
    let (year, month, day) = match (bytes[4], bytes[7], bytes[2], bytes[5]) {
        (b'-', b'-', _, _) => (number(0..4)?, number(5..7)?, number(8..10)?),
        (_, _, b'/', b'/') | (_, _, b'-', b'-') => (number(6..10)?, number(3..5)?, number(0..2)?),
        _ => return None,
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some((year, month as u8, day as u8))
}

pub fn infer_kind<'a>(values: impl Iterator<Item = &'a str> + Clone) -> Kind {
    let decimal = detect_decimal(values.clone());
    let mut seen = 0usize;
    let mut numbers = 0usize;
    let mut dates = 0usize;
    for value in values {
        if value.trim().is_empty() {
            continue;
        }
        seen += 1;
        if parse_date(value).is_some() {
            dates += 1;
        } else if is_plain_number(value, decimal) {
            numbers += 1;
        }
    }
    if seen == 0 {
        Kind::Text
    } else if dates == seen {
        Kind::Date
    } else if numbers == seen {
        Kind::Number(decimal)
    } else {
        Kind::Text
    }
}

fn is_plain_number(value: &str, decimal: Decimal) -> bool {
    let text = value.trim();
    let digits = text.trim_start_matches(['-', '+']);
    let leading_zero_code =
        digits.len() > 1 && digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
    !leading_zero_code && parse_number(text, decimal).is_some()
}

pub fn compare(kind: Kind, left: &str, right: &str) -> Ordering {
    match kind {
        Kind::Number(decimal) => compare_options(
            parse_number(left, decimal),
            parse_number(right, decimal),
            |a, b| a.total_cmp(b),
        ),
        Kind::Date => compare_options(parse_date(left), parse_date(right), Ord::cmp),
        Kind::Text => left.cmp(right),
    }
}

fn compare_options<T>(
    left: Option<T>,
    right: Option<T>,
    order: impl Fn(&T, &T) -> Ordering,
) -> Ordering {
    match (left, right) {
        (Some(a), Some(b)) => order(&a, &b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMA: Kind = Kind::Number(Decimal::Comma);
    const DOT: Kind = Kind::Number(Decimal::Dot);

    #[test]
    fn parses_with_comma_decimal() {
        assert_eq!(parse_number("42", Decimal::Comma), Some(42.0));
        assert_eq!(parse_number("1.234,56", Decimal::Comma), Some(1234.56));
        assert_eq!(parse_number("1234,56", Decimal::Comma), Some(1234.56));
        assert_eq!(parse_number("1.000", Decimal::Comma), Some(1000.0));
        assert_eq!(parse_number("1.234.567", Decimal::Comma), Some(1234567.0));
        assert_eq!(parse_number("R$ 10,00", Decimal::Comma), Some(10.0));
        assert_eq!(parse_number("-7,5", Decimal::Comma), Some(-7.5));
    }

    #[test]
    fn parses_with_dot_decimal() {
        assert_eq!(parse_number("-3.5", Decimal::Dot), Some(-3.5));
        assert_eq!(parse_number("1,234.56", Decimal::Dot), Some(1234.56));
        assert_eq!(parse_number("1.000", Decimal::Dot), Some(1.0));
        assert_eq!(parse_number("1,000", Decimal::Dot), Some(1000.0));
    }

    #[test]
    fn rejects_non_numbers_and_wrong_separator_order() {
        assert_eq!(parse_number("", Decimal::Comma), None);
        assert_eq!(parse_number("abc", Decimal::Comma), None);
        assert_eq!(parse_number("12a", Decimal::Dot), None);
        assert_eq!(parse_number("-", Decimal::Dot), None);
        assert_eq!(parse_number("1.234,56", Decimal::Dot), None);
        assert_eq!(parse_number("1,234.56", Decimal::Comma), None);
        assert_eq!(parse_number("123.456.789-09", Decimal::Comma), None);
    }

    #[test]
    fn detects_decimal_from_unambiguous_values() {
        assert_eq!(detect_decimal(["1.000", "7,5"].into_iter()), Decimal::Comma);
        assert_eq!(detect_decimal(["1.000", "0.125"].into_iter()), Decimal::Dot);
        assert_eq!(detect_decimal(["1.000", "2.5"].into_iter()), Decimal::Dot);
        assert_eq!(detect_decimal(["1,234.56"].into_iter()), Decimal::Dot);
        assert_eq!(detect_decimal(["1.234.567"].into_iter()), Decimal::Comma);
        assert_eq!(detect_decimal(["1,234,567"].into_iter()), Decimal::Dot);
    }

    #[test]
    fn ambiguous_values_default_to_comma_unless_thousands_are_ungrouped() {
        assert_eq!(
            detect_decimal(["1.000", "25.000", "900"].into_iter()),
            Decimal::Comma
        );
        assert_eq!(detect_decimal(["1.000", "25000"].into_iter()), Decimal::Dot);
        assert_eq!(detect_decimal(["10", "9"].into_iter()), Decimal::Comma);
    }

    #[test]
    fn auto_parse_reads_each_value_on_its_own() {
        assert_eq!(parse_number_auto("1.5"), Some(1.5));
        assert_eq!(parse_number_auto("1,5"), Some(1.5));
        assert_eq!(parse_number_auto("1.000"), Some(1000.0));
        assert_eq!(parse_number_auto("1,234.56"), Some(1234.56));
    }

    #[test]
    fn parses_iso_and_brazilian_dates() {
        assert_eq!(parse_date("2026-12-10"), Some((2026, 12, 10)));
        assert_eq!(parse_date("10/12/2026"), Some((2026, 12, 10)));
        assert_eq!(parse_date("2026-12-10T08:30:00"), Some((2026, 12, 10)));
        assert_eq!(parse_date("2026-13-10"), None);
        assert_eq!(parse_date("hello"), None);
    }

    #[test]
    fn infers_column_kind_and_number_format() {
        assert_eq!(infer_kind(["1", "2,5", ""].into_iter()), COMMA);
        assert_eq!(infer_kind(["1", "2.5", "1,000.25"].into_iter()), DOT);
        assert_eq!(
            infer_kind(["2026-01-01", "01/02/2026"].into_iter()),
            Kind::Date
        );
        assert_eq!(infer_kind(["1", "x"].into_iter()), Kind::Text);
        assert_eq!(infer_kind(["", ""].into_iter()), Kind::Text);
    }

    #[test]
    fn mixed_formats_in_one_column_are_text() {
        assert_eq!(
            infer_kind(["1.234,56", "1,234.56", "7,5"].into_iter()),
            Kind::Text
        );
    }

    #[test]
    fn keeps_zero_padded_codes_as_text() {
        assert_eq!(infer_kind(["00123", "04567"].into_iter()), Kind::Text);
        assert_eq!(infer_kind(["0", "10"].into_iter()), COMMA);
    }

    #[test]
    fn compares_by_kind_with_unparseable_last() {
        assert_eq!(compare(COMMA, "9", "10"), Ordering::Less);
        assert_eq!(compare(Kind::Text, "9", "10"), Ordering::Greater);
        assert_eq!(compare(COMMA, "x", "10"), Ordering::Greater);
        assert_eq!(compare(COMMA, "1.000", "999"), Ordering::Greater);
        assert_eq!(compare(DOT, "1.000", "999"), Ordering::Less);
        assert_eq!(
            compare(Kind::Date, "31/01/2026", "2026-02-01"),
            Ordering::Less
        );
    }
}
