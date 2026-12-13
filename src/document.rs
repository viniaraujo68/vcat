use std::path::PathBuf;

use crate::tree::Tree;
use crate::value::Kind;

pub struct Document {
    pub name: String,
    pub sets: Vec<RecordSet>,
    pub tree: Option<Tree>,
    pub path: Option<PathBuf>,
    pub source: Option<DelimitedSource>,
    pub notice: Option<String>,
    pub layout: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DelimitedSource {
    pub delimiter: u8,
    pub has_header: bool,
    pub latin1: bool,
    pub bom: bool,
    pub fingerprint: u64,
}

pub struct RecordSet {
    pub name: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub delimiter: u8,
    pub marks: Vec<RowMark>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Same,
    Changed,
    Added,
    Removed,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Same => "same",
            Status::Changed => "changed",
            Status::Added => "added",
            Status::Removed => "removed",
        }
    }
}

pub struct RowMark {
    pub status: Status,
    pub changed: Box<[u32]>,
}

pub struct Column {
    pub name: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub line: u64,
    pub byte_start: u64,
    pub byte_end: u64,
}

pub struct Row {
    text: Box<str>,
    ends: Box<[u32]>,
    pub origin: Origin,
}

impl Row {
    pub fn new<'a>(cells: impl IntoIterator<Item = &'a str>, origin: Origin) -> Self {
        let mut text = String::new();
        let mut ends = Vec::new();
        for cell in cells {
            text.push_str(cell);
            ends.push(text.len() as u32);
        }
        Self {
            text: text.into_boxed_str(),
            ends: ends.into_boxed_slice(),
            origin,
        }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn cells(&self) -> impl Iterator<Item = &str> {
        (0..self.len()).map(|index| self.cell(index))
    }

    pub fn set_cell(&mut self, index: usize, value: &str) {
        let width = self.len().max(index + 1);
        let cells: Vec<String> = (0..width)
            .map(|position| {
                if position == index {
                    value.to_string()
                } else {
                    self.cell(position).to_string()
                }
            })
            .collect();
        *self = Self::new(cells.iter().map(String::as_str), self.origin);
    }

    pub fn cell(&self, index: usize) -> &str {
        let Some(&end) = self.ends.get(index) else {
            return "";
        };
        let start = if index == 0 { 0 } else { self.ends[index - 1] };
        &self.text[start as usize..end as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: Origin = Origin {
        line: 1,
        byte_start: 0,
        byte_end: 0,
    };

    #[test]
    fn row_returns_each_cell() {
        let row = Row::new(["a", "", "çé", "d"], ORIGIN);
        assert_eq!(row.cell(0), "a");
        assert_eq!(row.cell(1), "");
        assert_eq!(row.cell(2), "çé");
        assert_eq!(row.cell(3), "d");
    }

    #[test]
    fn set_cell_replaces_and_pads() {
        let mut row = Row::new(["a", "b"], ORIGIN);
        row.set_cell(0, "long");
        assert_eq!(row.cells().collect::<Vec<_>>(), ["long", "b"]);
        row.set_cell(3, "d");
        assert_eq!(row.cells().collect::<Vec<_>>(), ["long", "b", "", "d"]);
        assert_eq!(row.origin, ORIGIN);
    }

    #[test]
    fn row_returns_empty_for_missing_cell() {
        let row = Row::new(["a"], ORIGIN);
        assert_eq!(row.cell(5), "");
    }
}
