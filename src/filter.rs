use std::cmp::Ordering;

use anyhow::{Context, Result};
use regex::{Regex, RegexBuilder};

use crate::value::{Date, Decimal, Kind, parse_date, parse_number, parse_number_auto};

pub struct Filter {
    pub column: usize,
    pub expression: String,
    predicate: Predicate,
}

enum Predicate {
    Contains(String),
    Equals(String),
    NotEquals(String),
    Matches(Regex),
    Compare(Comparison, Operand),
}

#[derive(Clone, Copy)]
enum Comparison {
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

enum Operand {
    Number(f64, Option<Decimal>),
    Date(Date),
    Text(String),
}

impl Filter {
    pub fn parse(column: usize, kind: Kind, expression: &str) -> Result<Self> {
        let decimal = kind.decimal();
        let expression = expression.trim();
        let predicate = if let Some(rest) = expression.strip_prefix("!=") {
            Predicate::NotEquals(rest.trim().to_string())
        } else if let Some(rest) = expression.strip_prefix(">=") {
            Predicate::Compare(Comparison::GreaterOrEqual, Operand::parse(rest, decimal))
        } else if let Some(rest) = expression.strip_prefix("<=") {
            Predicate::Compare(Comparison::LessOrEqual, Operand::parse(rest, decimal))
        } else if let Some(rest) = expression.strip_prefix('>') {
            Predicate::Compare(Comparison::Greater, Operand::parse(rest, decimal))
        } else if let Some(rest) = expression.strip_prefix('<') {
            Predicate::Compare(Comparison::Less, Operand::parse(rest, decimal))
        } else if let Some(rest) = expression.strip_prefix('=') {
            Predicate::Equals(rest.trim().to_string())
        } else if let Some(rest) = expression.strip_prefix('~') {
            let regex = RegexBuilder::new(rest.trim())
                .case_insensitive(true)
                .build()
                .context("invalid regex")?;
            Predicate::Matches(regex)
        } else {
            Predicate::Contains(expression.to_lowercase())
        };
        Ok(Self {
            column,
            expression: expression.to_string(),
            predicate,
        })
    }

    pub fn equals(column: usize, value: &str) -> Self {
        Self {
            column,
            expression: format!("={value}"),
            predicate: Predicate::Equals(value.to_string()),
        }
    }

    pub fn not_equals(column: usize, value: &str) -> Self {
        Self {
            column,
            expression: format!("!={value}"),
            predicate: Predicate::NotEquals(value.to_string()),
        }
    }

    pub fn accepts(&self, cell: &str) -> bool {
        match &self.predicate {
            Predicate::Contains(needle) => cell.to_lowercase().contains(needle),
            Predicate::Equals(value) => cell.trim() == value,
            Predicate::NotEquals(value) => cell.trim() != value,
            Predicate::Matches(regex) => regex.is_match(cell),
            Predicate::Compare(comparison, operand) => {
                let Some(ordering) = operand.compare_to(cell) else {
                    return false;
                };
                match comparison {
                    Comparison::Greater => ordering == Ordering::Greater,
                    Comparison::GreaterOrEqual => ordering != Ordering::Less,
                    Comparison::Less => ordering == Ordering::Less,
                    Comparison::LessOrEqual => ordering != Ordering::Greater,
                }
            }
        }
    }
}

impl Operand {
    fn parse(raw: &str, decimal: Option<Decimal>) -> Self {
        let raw = raw.trim();
        if let Some(date) = parse_date(raw) {
            Operand::Date(date)
        } else if let Some(number) = read_number(raw, decimal) {
            Operand::Number(number, decimal)
        } else {
            Operand::Text(raw.to_string())
        }
    }

    fn compare_to(&self, cell: &str) -> Option<Ordering> {
        match self {
            Operand::Number(number, decimal) => {
                Some(read_number(cell, *decimal)?.total_cmp(number))
            }
            Operand::Date(date) => Some(parse_date(cell)?.cmp(date)),
            Operand::Text(text) => {
                let cell = cell.trim();
                (!cell.is_empty()).then(|| cell.cmp(text.as_str()))
            }
        }
    }
}

fn read_number(raw: &str, decimal: Option<Decimal>) -> Option<f64> {
    match decimal {
        Some(decimal) => parse_number(raw, decimal),
        None => parse_number_auto(raw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(expression: &str, cell: &str) -> bool {
        Filter::parse(0, Kind::Text, expression)
            .unwrap()
            .accepts(cell)
    }

    #[test]
    fn plain_text_is_case_insensitive_contains() {
        assert!(accepts("silva", "Maria da SILVA"));
        assert!(!accepts("souza", "Maria da Silva"));
    }

    #[test]
    fn equality_and_emptiness() {
        assert!(accepts("=PAID", "PAID"));
        assert!(!accepts("=PAID", "UNPAID"));
        assert!(accepts("!=PAID", "UNPAID"));
        assert!(accepts("=", "  "));
        assert!(accepts("!=", "x"));
        assert!(!accepts("!=", ""));
    }

    #[test]
    fn numeric_comparison_understands_brazilian_format() {
        assert!(accepts(">1000", "1.234,56"));
        assert!(!accepts(">1000", "999,99"));
        assert!(accepts("<= 10", "10"));
        assert!(!accepts(">1000", "n/a"));
        assert!(!accepts("<1000", ""));
    }

    #[test]
    fn numeric_comparison_follows_the_column_format() {
        let comma = Filter::parse(0, Kind::Number(Decimal::Comma), ">999").unwrap();
        let dot = Filter::parse(0, Kind::Number(Decimal::Dot), ">999").unwrap();
        assert!(comma.accepts("1.000"));
        assert!(!dot.accepts("1.000"));
        assert!(dot.accepts("1,000.50"));
    }

    #[test]
    fn date_comparison_mixes_formats() {
        assert!(accepts(">=2026-12-01", "10/12/2026"));
        assert!(!accepts("<01/12/2026", "2026-12-10"));
    }

    #[test]
    fn regex_matches_and_reports_invalid_pattern() {
        assert!(accepts("~^\\d{3}$", "123"));
        assert!(!accepts("~^\\d{3}$", "1234"));
        assert!(Filter::parse(0, Kind::Text, "~(").is_err());
    }
}
