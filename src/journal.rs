use std::collections::{BTreeMap, BTreeSet};

use crate::document::RecordSet;

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Edit {
        column: usize,
        before: String,
        after: String,
    },
    Delete,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub row: u32,
    pub line: u64,
    pub action: Action,
}

enum Step {
    Write {
        row: u32,
        column: usize,
        previous: String,
    },
    Delete(u32),
    Restore(u32),
}

#[derive(Default)]
pub struct Journal {
    originals: BTreeMap<(u32, usize), String>,
    deleted: BTreeSet<u32>,
    history: Vec<Step>,
}

impl Journal {
    pub fn is_empty(&self) -> bool {
        self.originals.is_empty() && self.deleted.is_empty()
    }

    pub fn len(&self) -> usize {
        self.originals.len() + self.deleted.len()
    }

    pub fn is_deleted(&self, row: u32) -> bool {
        self.deleted.contains(&row)
    }

    pub fn is_edited(&self, row: u32, column: usize) -> bool {
        self.originals.contains_key(&(row, column))
    }

    pub fn edited_rows(&self) -> BTreeSet<u32> {
        self.originals.keys().map(|&(row, _)| row).collect()
    }

    pub fn edit(&mut self, set: &mut RecordSet, row: u32, column: usize, value: &str) -> bool {
        let previous = set.rows[row as usize].cell(column).to_string();
        if previous == value {
            return false;
        }
        self.write(set, row, column, value);
        self.history.push(Step::Write {
            row,
            column,
            previous,
        });
        true
    }

    pub fn delete(&mut self, row: u32) {
        if self.deleted.insert(row) {
            self.history.push(Step::Delete(row));
        }
    }

    pub fn undo(&mut self, set: &mut RecordSet) -> Option<u32> {
        match self.history.pop()? {
            Step::Write {
                row,
                column,
                previous,
            } => {
                self.write(set, row, column, &previous);
                Some(row)
            }
            Step::Delete(row) => {
                self.deleted.remove(&row);
                Some(row)
            }
            Step::Restore(row) => {
                self.deleted.insert(row);
                Some(row)
            }
        }
    }

    pub fn revert(&mut self, set: &mut RecordSet, entry: &Entry) {
        match &entry.action {
            Action::Edit { column, before, .. } => {
                self.edit(set, entry.row, *column, before);
            }
            Action::Delete => {
                if self.deleted.remove(&entry.row) {
                    self.history.push(Step::Restore(entry.row));
                }
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn entries(&self, set: &RecordSet) -> Vec<Entry> {
        let edits = self
            .originals
            .iter()
            .filter(|((row, _), _)| !self.deleted.contains(row))
            .map(|(&(row, column), before)| Entry {
                row,
                line: set.rows[row as usize].origin.line,
                action: Action::Edit {
                    column,
                    before: before.clone(),
                    after: set.rows[row as usize].cell(column).to_string(),
                },
            });
        let deletions = self.deleted.iter().map(|&row| Entry {
            row,
            line: set.rows[row as usize].origin.line,
            action: Action::Delete,
        });
        let mut entries: Vec<Entry> = edits.chain(deletions).collect();
        entries.sort_by_key(|entry| entry.row);
        entries
    }

    fn write(&mut self, set: &mut RecordSet, row: u32, column: usize, value: &str) {
        let current = set.rows[row as usize].cell(column).to_string();
        let original = self.originals.remove(&(row, column)).unwrap_or(current);
        set.rows[row as usize].set_cell(column, value);
        if original != value {
            self.originals.insert((row, column), original);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{ReadOptions, read_delimited};

    fn set() -> RecordSet {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
            layout: None,
        };
        read_delimited("x.csv", b"id,v\n1,a\n2,b\n3,c\n", &options)
            .unwrap()
            .sets
            .remove(0)
    }

    #[test]
    fn edits_collapse_into_one_entry_against_the_original() {
        let mut set = set();
        let mut journal = Journal::default();
        assert!(journal.edit(&mut set, 1, 1, "x"));
        assert!(journal.edit(&mut set, 1, 1, "y"));
        assert!(!journal.edit(&mut set, 1, 1, "y"));
        assert_eq!(
            journal.entries(&set),
            [Entry {
                row: 1,
                line: 3,
                action: Action::Edit {
                    column: 1,
                    before: "b".to_string(),
                    after: "y".to_string(),
                },
            }]
        );
        assert!(journal.is_edited(1, 1));
    }

    #[test]
    fn editing_back_to_the_original_leaves_no_entry() {
        let mut set = set();
        let mut journal = Journal::default();
        journal.edit(&mut set, 0, 1, "x");
        journal.edit(&mut set, 0, 1, "a");
        assert!(journal.is_empty());
    }

    #[test]
    fn undo_walks_back_through_edits_and_deletions() {
        let mut set = set();
        let mut journal = Journal::default();
        journal.edit(&mut set, 0, 1, "x");
        journal.edit(&mut set, 0, 1, "y");
        journal.delete(2);
        assert_eq!(journal.len(), 2);
        assert_eq!(journal.undo(&mut set), Some(2));
        assert!(!journal.is_deleted(2));
        journal.undo(&mut set);
        assert_eq!(set.rows[0].cell(1), "x");
        journal.undo(&mut set);
        assert_eq!(set.rows[0].cell(1), "a");
        assert!(journal.is_empty());
        assert_eq!(journal.undo(&mut set), None);
    }

    #[test]
    fn revert_restores_one_entry_and_can_be_undone() {
        let mut set = set();
        let mut journal = Journal::default();
        journal.edit(&mut set, 0, 1, "x");
        journal.delete(1);
        let entries = journal.entries(&set);
        journal.revert(&mut set, &entries[0]);
        journal.revert(&mut set, &entries[1]);
        assert!(journal.is_empty());
        assert_eq!(set.rows[0].cell(1), "a");
        journal.undo(&mut set);
        assert!(journal.is_deleted(1));
        journal.undo(&mut set);
        assert_eq!(set.rows[0].cell(1), "x");
    }

    #[test]
    fn deleted_rows_hide_their_edits_in_the_entries() {
        let mut set = set();
        let mut journal = Journal::default();
        journal.edit(&mut set, 1, 1, "x");
        journal.delete(1);
        let entries = journal.entries(&set);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].action, Action::Delete);
    }
}
