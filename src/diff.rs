use std::collections::HashMap;

use anyhow::{Context, Result, bail};

use crate::document::{Column, RecordSet, Row, RowMark, Status};
use crate::value::{Kind, parse_number};

pub const CHANGE_ARROW: &str = " → ";

pub fn diff_sets(left: &RecordSet, right: &RecordSet, keys: &[String]) -> Result<RecordSet> {
    let key_names: Vec<&str> = if keys.is_empty() {
        let first = left
            .columns
            .first()
            .context("the first file has no columns")?;
        vec![first.name.as_str()]
    } else {
        keys.iter().map(String::as_str).collect()
    };
    let position =
        |set: &RecordSet, name: &str| set.columns.iter().position(|column| column.name == name);
    let mut left_keys = Vec::new();
    let mut right_keys = Vec::new();
    for name in &key_names {
        let (Some(left_key), Some(right_key)) = (position(left, name), position(right, name))
        else {
            bail!("key column {name} must exist in both files");
        };
        left_keys.push(left_key);
        right_keys.push(right_key);
    }

    let mut columns: Vec<Column> = left
        .columns
        .iter()
        .map(|column| Column {
            name: column.name.clone(),
            kind: column.kind,
        })
        .collect();
    let mut pairs: Vec<(Option<usize>, Option<usize>)> = left
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| (Some(index), position(right, &column.name)))
        .collect();
    for (index, column) in right.columns.iter().enumerate() {
        if position(left, &column.name).is_none() {
            columns.push(Column {
                name: column.name.clone(),
                kind: column.kind,
            });
            pairs.push((None, Some(index)));
        }
    }
    let change_name = if columns.iter().any(|column| column.name == "change") {
        "_change"
    } else {
        "change"
    };
    columns.insert(
        0,
        Column {
            name: change_name.to_string(),
            kind: Kind::Text,
        },
    );

    let key_of = |row: &Row, key_columns: &[usize]| {
        key_columns
            .iter()
            .map(|&column| row.cell(column).trim())
            .collect::<Vec<&str>>()
            .join("\u{1f}")
    };
    let mut occurrences: HashMap<String, usize> = HashMap::new();
    let mut right_index: HashMap<(String, usize), usize> = HashMap::new();
    for (index, row) in right.rows.iter().enumerate() {
        let key = key_of(row, &right_keys);
        let occurrence = occurrences.entry(key.clone()).or_default();
        right_index.insert((key, *occurrence), index);
        *occurrence += 1;
    }

    let mut rows = Vec::new();
    let mut marks = Vec::new();
    let mut matched = vec![false; right.rows.len()];
    occurrences.clear();
    for left_row in &left.rows {
        let key = key_of(left_row, &left_keys);
        let occurrence = occurrences.entry(key.clone()).or_default();
        let found = right_index.get(&(key, *occurrence)).copied();
        *occurrence += 1;
        let right_row = found.map(|index| {
            matched[index] = true;
            &right.rows[index]
        });

        let mut cells: Vec<String> = Vec::with_capacity(columns.len());
        let mut changed = Vec::new();
        for (index, &(left_column, right_column)) in pairs.iter().enumerate() {
            let before = cell(Some(left_row), left_column);
            let after = cell(right_row, right_column);
            let kinds = (
                left_column.map(|column| left.columns[column].kind),
                right_column.map(|column| right.columns[column].kind),
            );
            if right_row.is_some() && !same_value(kinds, before, after) {
                changed.push(index as u32 + 1);
                cells.push(format!("{before}{CHANGE_ARROW}{after}"));
            } else {
                cells.push(before.to_string());
            }
        }
        let status = match (right_row, changed.is_empty()) {
            (None, _) => Status::Removed,
            (Some(_), true) => Status::Same,
            (Some(_), false) => Status::Changed,
        };
        cells.insert(0, status.label().to_string());
        rows.push(Row::new(cells.iter().map(String::as_str), left_row.origin));
        marks.push(RowMark {
            status,
            changed: changed.into_boxed_slice(),
        });
    }
    for (index, right_row) in right.rows.iter().enumerate() {
        if matched[index] {
            continue;
        }
        let cells = std::iter::once(Status::Added.label()).chain(
            pairs
                .iter()
                .map(|&(_, right_column)| cell(Some(right_row), right_column)),
        );
        rows.push(Row::new(cells, right_row.origin));
        marks.push(RowMark {
            status: Status::Added,
            changed: Box::default(),
        });
    }

    Ok(RecordSet {
        name: "diff".to_string(),
        columns,
        rows,
        delimiter: left.delimiter,
        marks,
    })
}

fn same_value(kinds: (Option<Kind>, Option<Kind>), before: &str, after: &str) -> bool {
    if before.trim() == after.trim() {
        return true;
    }
    let number = |kind: Option<Kind>, raw: &str| parse_number(raw, kind?.decimal()?);
    match (number(kinds.0, before), number(kinds.1, after)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn cell(row: Option<&Row>, column: Option<usize>) -> &str {
    match (row, column) {
        (Some(row), Some(column)) => row.cell(column),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{ReadOptions, read_delimited};

    fn set(data: &str) -> RecordSet {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
            layout: None,
        };
        read_delimited("x.csv", data.as_bytes(), &options)
            .unwrap()
            .sets
            .remove(0)
    }

    fn lines(set: &RecordSet) -> Vec<String> {
        set.rows
            .iter()
            .map(|row| {
                (0..set.columns.len())
                    .map(|column| row.cell(column))
                    .collect::<Vec<&str>>()
                    .join("|")
            })
            .collect()
    }

    #[test]
    fn classifies_rows_by_key() {
        let left = set("id,name,amount\n1,Ana,10\n2,Bia,20\n3,Caio,30\n");
        let right = set("id,name,amount\n3,Caio,30\n1,Ana,15\n4,Dani,40\n");
        let diff = diff_sets(&left, &right, &[]).unwrap();
        assert_eq!(
            lines(&diff),
            [
                "changed|1|Ana|10 → 15",
                "removed|2|Bia|20",
                "same|3|Caio|30",
                "added|4|Dani|40",
            ]
        );
        assert_eq!(diff.marks[0].status, Status::Changed);
        assert_eq!(&*diff.marks[0].changed, [3]);
        assert_eq!(diff.columns[0].name, "change");
    }

    #[test]
    fn matches_columns_by_name_and_keeps_extra_ones() {
        let left = set("id,name,old\n1,Ana,x\n");
        let right = set("new,name,id\ny,Ana,1\n");
        let diff = diff_sets(&left, &right, &["id".to_string()]).unwrap();
        let names: Vec<&str> = diff.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["change", "id", "name", "old", "new"]);
        assert_eq!(lines(&diff), ["changed|1|Ana|x → | → y"]);
    }

    #[test]
    fn composite_and_repeated_keys_pair_in_order() {
        let left = set("a,b,v\n1,x,1\n1,x,2\n1,y,3\n");
        let right = set("a,b,v\n1,x,1\n1,x,9\n1,z,3\n");
        let keys = ["a".to_string(), "b".to_string()];
        let diff = diff_sets(&left, &right, &keys).unwrap();
        assert_eq!(
            lines(&diff),
            [
                "same|1|x|1",
                "changed|1|x|2 → 9",
                "removed|1|y|3",
                "added|1|z|3"
            ]
        );
    }

    #[test]
    fn numbers_written_differently_are_the_same_value() {
        let left = set("id;v\n1;1.000,50\n2;20\n3;7,00\n");
        let right = set("id,v\n1,1000.5\n2,20.0\n3,8.25\n");
        let diff = diff_sets(&left, &right, &[]).unwrap();
        assert_eq!(
            lines(&diff),
            ["same|1|1.000,50", "same|2|20", "changed|3|7,00 → 8.25"]
        );
    }

    #[test]
    fn missing_key_column_is_an_error() {
        let left = set("id,v\n1,2\n");
        let right = set("code,v\n1,2\n");
        assert!(diff_sets(&left, &right, &[]).is_err());
        assert!(diff_sets(&left, &right, &["nope".to_string()]).is_err());
    }

    #[test]
    fn renames_the_change_column_when_taken() {
        let left = set("id,change\n1,a\n");
        let diff = diff_sets(&left, &left, &[]).unwrap();
        assert_eq!(diff.columns[0].name, "_change");
    }
}
