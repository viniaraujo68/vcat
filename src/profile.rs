use std::cmp::Ordering;
use std::collections::HashMap;

use crate::document::Row;
use crate::value::{Kind, compare, parse_number};

const TOP_VALUES: usize = 200;

pub struct Profile {
    pub column: usize,
    pub rows: usize,
    pub empty: usize,
    pub distinct: usize,
    pub min: Option<String>,
    pub max: Option<String>,
    pub sum: Option<f64>,
    pub mean: Option<f64>,
    pub top: Vec<(String, usize)>,
}

impl Profile {
    pub fn build<'a>(column: usize, kind: Kind, rows: impl Iterator<Item = &'a Row>) -> Self {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        let mut total = 0usize;
        let mut empty = 0usize;
        let mut min: Option<&str> = None;
        let mut max: Option<&str> = None;
        let mut sum = 0.0;
        let mut numbers = 0usize;

        for row in rows {
            total += 1;
            let cell = row.cell(column).trim();
            if cell.is_empty() {
                empty += 1;
                continue;
            }
            *counts.entry(cell).or_default() += 1;
            if min.is_none_or(|current| compare(kind, cell, current) == Ordering::Less) {
                min = Some(cell);
            }
            if max.is_none_or(|current| compare(kind, cell, current) == Ordering::Greater) {
                max = Some(cell);
            }
            if let Kind::Number(decimal) = kind
                && let Some(number) = parse_number(cell, decimal)
            {
                sum += number;
                numbers += 1;
            }
        }

        let distinct = counts.len();
        let mut top: Vec<(String, usize)> = counts
            .into_iter()
            .map(|(value, count)| (value.to_string(), count))
            .collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top.truncate(TOP_VALUES);

        Self {
            column,
            rows: total,
            empty,
            distinct,
            min: min.map(str::to_string),
            max: max.map(str::to_string),
            sum: (numbers > 0).then_some(sum),
            mean: (numbers > 0).then(|| sum / numbers as f64),
            top,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Origin;
    use crate::value::Decimal;

    fn rows(values: &[&str]) -> Vec<Row> {
        let origin = Origin {
            line: 1,
            byte_start: 0,
            byte_end: 0,
        };
        values
            .iter()
            .map(|value| Row::new([*value], origin))
            .collect()
    }

    #[test]
    fn profiles_numeric_column() {
        let rows = rows(&["10", "9", "", "10", "1.000,5"]);
        let profile = Profile::build(0, Kind::Number(Decimal::Comma), rows.iter());
        assert_eq!(profile.rows, 5);
        assert_eq!(profile.empty, 1);
        assert_eq!(profile.distinct, 3);
        assert_eq!(profile.min.as_deref(), Some("9"));
        assert_eq!(profile.max.as_deref(), Some("1.000,5"));
        assert_eq!(profile.sum, Some(1029.5));
        assert_eq!(profile.top[0], ("10".to_string(), 2));
    }

    #[test]
    fn text_column_has_no_sum() {
        let rows = rows(&["b", "a", "b"]);
        let profile = Profile::build(0, Kind::Text, rows.iter());
        assert_eq!(profile.sum, None);
        assert_eq!(profile.min.as_deref(), Some("a"));
        assert_eq!(
            profile.top,
            vec![("b".to_string(), 2), ("a".to_string(), 1)]
        );
    }
}
