use crate::tree::Tree;
use crate::value::Kind;

pub struct Document {
    pub name: String,
    pub sets: Vec<RecordSet>,
    pub tree: Option<Tree>,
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
    fn row_returns_empty_for_missing_cell() {
        let row = Row::new(["a"], ORIGIN);
        assert_eq!(row.cell(5), "");
    }
}
