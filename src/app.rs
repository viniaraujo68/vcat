use std::borrow::Cow;
use std::fs::File;
use std::io::{BufWriter, Write};

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthStr;

use crate::document::{Document, RecordSet, Row};
use crate::filter::Filter;
use crate::mask::{looks_sensitive, mask};
use crate::profile::Profile;
use crate::reader::write_delimited;
use crate::tree::TreeView;
use crate::value::compare;

const WIDTH_SAMPLE_ROWS: usize = 2000;
const MIN_COLUMN_WIDTH: u16 = 3;
const MAX_COLUMN_WIDTH: u16 = 40;

pub enum Mode {
    Normal,
    Record,
    Profile { profile: Profile, selected: usize },
    Prompt { kind: PromptKind, input: String },
    Columns { input: String, selected: usize },
    Value,
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Grid,
    Tree,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Filter,
    Export,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

pub struct App {
    pub document: Document,
    pub screen: Screen,
    pub tree: Option<TreeView>,
    pub table_node: Option<usize>,
    pub clipboard: Option<String>,
    pub set_index: usize,
    pub filters: Vec<Filter>,
    pub sort: Option<Sort>,
    pub view: Vec<u32>,
    pub row: usize,
    pub column: usize,
    pub layout: Vec<usize>,
    pub masked: Vec<bool>,
    pub mask_request: Option<String>,
    pub frozen: usize,
    pub row_offset: usize,
    pub column_offset: usize,
    pub page_height: usize,
    pub widths: Vec<u16>,
    pub mode: Mode,
    pub message: Option<String>,
    pub should_quit: bool,
}

impl App {
    pub fn new(mut document: Document) -> Self {
        let tree = document.tree.take().map(TreeView::new);
        let has_table = !document.sets.is_empty();
        let mut app = Self {
            document,
            screen: if has_table {
                Screen::Grid
            } else {
                Screen::Tree
            },
            table_node: tree.as_ref().filter(|_| has_table).map(|_| 0),
            tree,
            clipboard: None,
            set_index: 0,
            filters: Vec::new(),
            sort: None,
            view: Vec::new(),
            row: 0,
            column: 0,
            layout: Vec::new(),
            masked: Vec::new(),
            mask_request: None,
            frozen: 0,
            row_offset: 0,
            column_offset: 0,
            page_height: 20,
            widths: Vec::new(),
            mode: Mode::Normal,
            message: None,
            should_quit: false,
        };
        if has_table {
            app.open_set(0);
        }
        app
    }

    pub fn write_output(&self, mut output: impl Write) -> Result<()> {
        match (self.screen, &self.tree) {
            (Screen::Tree, Some(view)) => {
                if let Some(node) = view.current() {
                    writeln!(output, "{}", view.tree.pretty(node))?;
                }
                Ok(())
            }
            _ => write_delimited(
                output,
                self.set(),
                &self.layout,
                &self.masked,
                self.view_rows(),
            ),
        }
    }

    pub fn set(&self) -> &RecordSet {
        &self.document.sets[self.set_index]
    }

    pub fn view_rows(&self) -> impl Iterator<Item = &Row> {
        let set = self.set();
        self.view.iter().map(|&index| &set.rows[index as usize])
    }

    pub fn current_row(&self) -> Option<&Row> {
        let index = *self.view.get(self.row)?;
        Some(&self.set().rows[index as usize])
    }

    pub fn current_cell(&self) -> &str {
        self.current_row()
            .map(|row| row.cell(self.column))
            .unwrap_or("")
    }

    pub fn shown<'a>(&self, column: usize, cell: &'a str) -> Cow<'a, str> {
        if self.masked.get(column) == Some(&true) {
            Cow::Owned(mask(cell))
        } else {
            Cow::Borrowed(cell)
        }
    }

    pub fn request_mask(&mut self, request: &str) {
        self.mask_request = Some(request.to_string());
        self.apply_mask_request();
    }

    pub fn hide_unchanged(&mut self) {
        if self.document.sets.is_empty() || self.set().marks.is_empty() {
            return;
        }
        self.push_filter(Filter::not_equals(0, "same"));
        if self.view.is_empty() {
            self.message = Some("no differences".to_string());
        }
    }

    fn apply_mask_request(&mut self) {
        let Some(request) = self.mask_request.clone() else {
            return;
        };
        if request.trim() == "auto" {
            self.mask_sensitive_columns();
            return;
        }
        let mut unknown = Vec::new();
        for name in request.split(',').map(str::trim) {
            match self.set().columns.iter().position(|c| c.name == name) {
                Some(column) => self.masked[column] = true,
                None => unknown.push(name),
            }
        }
        if !unknown.is_empty() {
            self.message = Some(format!("no column named {}", unknown.join(", ")));
        }
    }

    fn mask_sensitive_columns(&mut self) {
        let set = &self.document.sets[self.set_index];
        let mut found = Vec::new();
        for (index, column) in set.columns.iter().enumerate() {
            let values = set.rows.iter().map(|row| row.cell(index));
            if looks_sensitive(&column.name, values) {
                self.masked[index] = true;
                found.push(column.name.as_str());
            }
        }
        self.message = Some(if found.is_empty() {
            "no sensitive column found".to_string()
        } else {
            format!("masked {}", found.join(", "))
        });
    }

    fn toggle_mask(&mut self) {
        if let Some(masked) = self.masked.get_mut(self.column) {
            *masked = !*masked;
        }
    }

    pub fn position(&self) -> usize {
        self.layout
            .iter()
            .position(|&index| index == self.column)
            .unwrap_or(0)
    }

    pub fn column_matches(&self, query: &str) -> Vec<usize> {
        let set = self.set();
        let mut matches: Vec<(usize, usize)> = set
            .columns
            .iter()
            .enumerate()
            .filter_map(|(index, column)| Some((fuzzy_score(&column.name, query)?, index)))
            .collect();
        matches.sort();
        matches.into_iter().map(|(_, index)| index).collect()
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.message = None;
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        match self.mode {
            Mode::Normal => match self.screen {
                Screen::Grid => self.handle_grid_key(key),
                Screen::Tree => self.handle_tree_key(key),
            },
            Mode::Record => self.handle_record_key(key),
            Mode::Profile { .. } => self.handle_profile_key(key),
            Mode::Prompt { .. } => self.handle_prompt_key(key),
            Mode::Columns { .. } => self.handle_columns_key(key),
            Mode::Value | Mode::Help => self.mode = Mode::Normal,
        }
    }

    fn handle_tree_key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let half_page = (self.page_height / 2).max(1) as isize;
        let page = self.page_height.max(1) as isize;
        let Some(view) = &mut self.tree else {
            return;
        };
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('d') if control => view.move_cursor(half_page),
            KeyCode::Char('u') if control => view.move_cursor(-half_page),
            KeyCode::Down | KeyCode::Char('j') => view.move_cursor(1),
            KeyCode::Up | KeyCode::Char('k') => view.move_cursor(-1),
            KeyCode::PageDown => view.move_cursor(page),
            KeyCode::PageUp => view.move_cursor(-page),
            KeyCode::Home | KeyCode::Char('g') => view.move_cursor(isize::MIN),
            KeyCode::End | KeyCode::Char('G') => view.move_cursor(isize::MAX),
            KeyCode::Right | KeyCode::Char('l') => view.open_or_descend(),
            KeyCode::Left | KeyCode::Char('h') => view.close_or_ascend(),
            KeyCode::Char('e') => view.expand_all(),
            KeyCode::Char('E') => view.collapse_all(),
            KeyCode::Enter => {
                let Some(node) = view.current() else {
                    return;
                };
                if view.tree.is_table(node) {
                    self.open_table(node);
                } else if view.tree.nodes[node].is_container() {
                    view.toggle();
                } else {
                    self.mode = Mode::Value;
                }
            }
            KeyCode::Char('v') => match self.table_node {
                Some(_) => self.screen = Screen::Grid,
                None => {
                    self.message =
                        Some("no table open: press Enter on a list of objects".to_string())
                }
            },
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                let Some(node) = view.current() else {
                    return;
                };
                let path = view.tree.path(node);
                if key.code == KeyCode::Char('y') {
                    self.message = Some(format!("copied path {path}"));
                    self.clipboard = Some(path);
                } else {
                    self.message = Some(format!("copied value of {path}"));
                    self.clipboard = Some(view.tree.plain(node));
                }
            }
            KeyCode::Char('/') => self.open_prompt(PromptKind::Search),
            KeyCode::Char('u') | KeyCode::Char('U') | KeyCode::Esc => view.set_search(""),
            KeyCode::Char('w') => self.open_prompt(PromptKind::Export),
            KeyCode::Char('?') => self.mode = Mode::Help,
            _ => {}
        }
    }

    fn open_table(&mut self, node: usize) {
        let Some(view) = &self.tree else {
            return;
        };
        if self.table_node != Some(node) {
            self.document.sets = vec![view.tree.record_set(node)];
            self.table_node = Some(node);
            self.open_set(0);
        }
        self.screen = Screen::Grid;
    }

    fn handle_grid_key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let half_page = (self.page_height / 2).max(1) as isize;
        let page = self.page_height.max(1) as isize;
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('d') if control => self.move_row(half_page),
            KeyCode::Char('u') if control => self.move_row(-half_page),
            KeyCode::Down | KeyCode::Char('j') => self.move_row(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_row(-1),
            KeyCode::Left | KeyCode::Char('h') => self.move_column(-1),
            KeyCode::Right | KeyCode::Char('l') => self.move_column(1),
            KeyCode::PageDown => self.move_row(page),
            KeyCode::PageUp => self.move_row(-page),
            KeyCode::Home | KeyCode::Char('g') => self.row = 0,
            KeyCode::End | KeyCode::Char('G') => self.row = self.view.len().saturating_sub(1),
            KeyCode::Char('0') => self.move_column(isize::MIN),
            KeyCode::Char('$') => self.move_column(isize::MAX),
            KeyCode::Char('H') => self.shift_column(-1),
            KeyCode::Char('L') => self.shift_column(1),
            KeyCode::Char('-') => self.hide_column(),
            KeyCode::Char('+') => self.show_all_columns(),
            KeyCode::Char('f') => self.toggle_freeze(),
            KeyCode::Char('t') => self.cycle_kind(),
            KeyCode::Char('m') => self.toggle_mask(),
            KeyCode::Char('M') => self.mask_sensitive_columns(),
            KeyCode::Char('c') => {
                self.mode = Mode::Columns {
                    input: String::new(),
                    selected: 0,
                }
            }
            KeyCode::Enter if self.current_row().is_some() => self.mode = Mode::Record,
            KeyCode::Char('/') => self.open_prompt(PromptKind::Filter),
            KeyCode::Char('w') => self.open_prompt(PromptKind::Export),
            KeyCode::Char('=') if self.current_row().is_some() => {
                let filter = Filter::equals(self.column, self.current_cell().trim());
                self.push_filter(filter);
            }
            KeyCode::Char('!') if self.current_row().is_some() => {
                let filter = Filter::not_equals(self.column, self.current_cell().trim());
                self.push_filter(filter);
            }
            KeyCode::Char('u') => {
                if self.filters.pop().is_some() {
                    self.refresh_view();
                }
            }
            KeyCode::Char('U') => {
                self.filters.clear();
                self.refresh_view();
            }
            KeyCode::Char('s') => self.cycle_sort(),
            KeyCode::Char('p') => self.open_profile(),
            KeyCode::Tab => {
                let next = (self.set_index + 1) % self.document.sets.len();
                if next != self.set_index {
                    self.open_set(next);
                }
            }
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Char('v') | KeyCode::Esc if self.tree.is_some() => self.screen = Screen::Tree,
            _ => {}
        }
    }

    fn handle_record_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Char('j') => self.move_column(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_column(-1),
            KeyCode::Right | KeyCode::Char('l') => self.move_row(1),
            KeyCode::Left | KeyCode::Char('h') => self.move_row(-1),
            KeyCode::Home | KeyCode::Char('g') => self.move_column(isize::MIN),
            KeyCode::End | KeyCode::Char('G') => self.move_column(isize::MAX),
            _ => {}
        }
    }

    fn handle_profile_key(&mut self, key: KeyEvent) {
        let Mode::Profile { profile, selected } = &mut self.mode else {
            return;
        };
        let last = profile.top.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('p') => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Char('j') => *selected = (*selected + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => *selected = 0,
            KeyCode::End | KeyCode::Char('G') => *selected = last,
            KeyCode::Enter | KeyCode::Char('=') | KeyCode::Char('!') => {
                let Some((value, _)) = profile.top.get(*selected) else {
                    return;
                };
                let filter = if key.code == KeyCode::Char('!') {
                    Filter::not_equals(profile.column, value)
                } else {
                    Filter::equals(profile.column, value)
                };
                self.mode = Mode::Normal;
                self.push_filter(filter);
            }
            _ => {}
        }
    }

    fn handle_prompt_key(&mut self, key: KeyEvent) {
        let Mode::Prompt { kind, input } = &mut self.mode else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Char(character) => input.push(character),
            KeyCode::Enter => {
                let kind = *kind;
                let input = std::mem::take(input);
                self.mode = Mode::Normal;
                self.submit_prompt(kind, &input);
            }
            _ => {}
        }
    }

    fn handle_columns_key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let (query, current) = match &self.mode {
            Mode::Columns { input, selected } => (input.clone(), *selected),
            _ => return,
        };
        let matches = self.column_matches(&query);
        let last = matches.len().saturating_sub(1);
        let Mode::Columns { input, selected } = &mut self.mode else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Tab => *selected = (current + 1).min(last),
            KeyCode::Up | KeyCode::BackTab => *selected = current.saturating_sub(1),
            KeyCode::Char('n') if control => *selected = (current + 1).min(last),
            KeyCode::Char('p') if control => *selected = current.saturating_sub(1),
            KeyCode::Backspace => {
                input.pop();
                *selected = 0;
            }
            KeyCode::Char(character) => {
                input.push(character);
                *selected = 0;
            }
            KeyCode::Enter => {
                self.mode = Mode::Normal;
                if let Some(&target) = matches.get(current) {
                    self.jump_to_column(target);
                }
            }
            _ => {}
        }
    }

    fn jump_to_column(&mut self, target: usize) {
        if !self.layout.contains(&target) {
            let after = (self.position() + 1).min(self.layout.len());
            self.layout.insert(after, target);
        }
        self.column = target;
    }

    fn shift_column(&mut self, delta: isize) {
        let position = self.position();
        let Some(target) = position.checked_add_signed(delta) else {
            return;
        };
        if target < self.layout.len() {
            self.layout.swap(position, target);
        }
    }

    fn hide_column(&mut self) {
        if self.layout.len() <= 1 {
            self.message = Some("cannot hide the last visible column".to_string());
            return;
        }
        let position = self.position();
        self.layout.remove(position);
        if position < self.frozen {
            self.frozen -= 1;
        }
        self.column = self.layout[position.min(self.layout.len() - 1)];
    }

    fn show_all_columns(&mut self) {
        self.layout = (0..self.set().columns.len()).collect();
        self.frozen = 0;
    }

    fn toggle_freeze(&mut self) {
        let through_cursor = self.position() + 1;
        self.frozen = if self.frozen == through_cursor {
            0
        } else {
            through_cursor
        };
    }

    fn cycle_kind(&mut self) {
        let column = self.column;
        let set = &mut self.document.sets[self.set_index];
        let Some(target) = set.columns.get_mut(column) else {
            return;
        };
        target.kind = target.kind.next();
        let kind = target.kind;
        for filter in self
            .filters
            .iter_mut()
            .filter(|filter| filter.column == column)
        {
            if let Ok(parsed) = Filter::parse(column, kind, &filter.expression) {
                *filter = parsed;
            }
        }
        self.message = Some(format!(
            "{} read as {}",
            set.columns[column].name,
            kind.label()
        ));
        self.refresh_view();
    }

    fn submit_prompt(&mut self, kind: PromptKind, input: &str) {
        if kind == PromptKind::Search {
            if let Some(view) = &mut self.tree {
                view.set_search(input);
                if view.visible.is_empty() {
                    self.message = Some(format!("no key or value contains {}", input.trim()));
                    view.set_search("");
                }
            }
            return;
        }
        if input.trim().is_empty() {
            return;
        }
        match kind {
            PromptKind::Search => {}
            PromptKind::Filter => match self.parse_filter(input) {
                Ok(filter) => self.push_filter(filter),
                Err(error) => self.message = Some(format!("{error:#}")),
            },
            PromptKind::Export => {
                let written = match self.screen {
                    Screen::Grid => format!("{} rows", self.view.len()),
                    Screen::Tree => "the node as JSON".to_string(),
                };
                self.message = Some(match self.export(input.trim()) {
                    Ok(()) => format!("wrote {written} to {}", input.trim()),
                    Err(error) => format!("{error:#}"),
                });
            }
        }
    }

    fn parse_filter(&self, input: &str) -> Result<Filter> {
        let column = self
            .set()
            .columns
            .get(self.column)
            .context("no column under the cursor")?;
        Filter::parse(self.column, column.kind, input)
    }

    fn export(&self, path: &str) -> Result<()> {
        let file = File::create(path).with_context(|| format!("cannot write {path}"))?;
        self.write_output(BufWriter::new(file))
    }

    fn open_prompt(&mut self, kind: PromptKind) {
        self.mode = Mode::Prompt {
            kind,
            input: String::new(),
        };
    }

    fn open_profile(&mut self) {
        let Some(column) = self.set().columns.get(self.column) else {
            return;
        };
        let profile = Profile::build(self.column, column.kind, self.view_rows());
        self.mode = Mode::Profile {
            profile,
            selected: 0,
        };
    }

    fn open_set(&mut self, index: usize) {
        self.set_index = index;
        self.filters.clear();
        self.sort = None;
        self.row = 0;
        self.column = 0;
        self.layout = (0..self.set().columns.len()).collect();
        self.masked = vec![false; self.set().columns.len()];
        self.frozen = 0;
        self.row_offset = 0;
        self.column_offset = 0;
        self.widths = column_widths(self.set());
        self.refresh_view();
        self.apply_mask_request();
    }

    fn push_filter(&mut self, filter: Filter) {
        self.filters.push(filter);
        self.refresh_view();
    }

    fn cycle_sort(&mut self) {
        self.sort = match self.sort {
            Some(sort) if sort.column == self.column && !sort.descending => Some(Sort {
                column: self.column,
                descending: true,
            }),
            Some(sort) if sort.column == self.column => None,
            _ => Some(Sort {
                column: self.column,
                descending: false,
            }),
        };
        self.refresh_view();
    }

    fn refresh_view(&mut self) {
        let anchor = self.view.get(self.row).copied();
        let set = &self.document.sets[self.set_index];
        let mut view: Vec<u32> = (0..set.rows.len() as u32)
            .filter(|&index| {
                let row = &set.rows[index as usize];
                self.filters
                    .iter()
                    .all(|filter| filter.accepts(row.cell(filter.column)))
            })
            .collect();
        if let Some(sort) = self.sort {
            let kind = set.columns[sort.column].kind;
            view.sort_by(|&a, &b| {
                let left = set.rows[a as usize].cell(sort.column);
                let right = set.rows[b as usize].cell(sort.column);
                let ordering = compare(kind, left, right);
                if sort.descending && !left.trim().is_empty() && !right.trim().is_empty() {
                    ordering.reverse()
                } else {
                    ordering
                }
            });
        }
        self.row = anchor
            .and_then(|anchor| view.iter().position(|&index| index == anchor))
            .unwrap_or(0);
        self.view = view;
    }

    fn move_row(&mut self, delta: isize) {
        let last = self.view.len().saturating_sub(1);
        self.row = self.row.saturating_add_signed(delta).min(last);
    }

    fn move_column(&mut self, delta: isize) {
        let last = self.layout.len().saturating_sub(1);
        let position = self.position().saturating_add_signed(delta).min(last);
        if let Some(&column) = self.layout.get(position) {
            self.column = column;
        }
    }
}

fn fuzzy_score(name: &str, query: &str) -> Option<usize> {
    let name = name.to_lowercase();
    let query = query.trim().to_lowercase();
    if let Some(start) = name.find(&query) {
        return Some(start);
    }
    let mut wanted = query.chars().peekable();
    let mut first = None;
    let mut last = 0;
    for (index, character) in name.chars().enumerate() {
        if wanted.peek() == Some(&character) {
            wanted.next();
            first.get_or_insert(index);
            last = index;
        }
    }
    wanted
        .peek()
        .is_none()
        .then(|| 1000 + last - first.unwrap_or(0))
}

fn column_widths(set: &RecordSet) -> Vec<u16> {
    set.columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let cells = set
                .rows
                .iter()
                .take(WIDTH_SAMPLE_ROWS)
                .map(|row| row.cell(index).width());
            let widest = cells.chain([column.name.width() + 2]).max().unwrap_or(0);
            (widest as u16).clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{ReadOptions, read_delimited};

    const DATA: &[u8] =
        b"name,amount,status\nAna,10,PAID\nBia,9,OPEN\nCaio,1000,PAID\nDani,,OPEN\n";

    fn app() -> App {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
        };
        App::new(read_delimited("x.csv", DATA, &options).unwrap())
    }

    fn press(app: &mut App, keys: &str) {
        for character in keys.chars() {
            let code = match character {
                '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                other => KeyCode::Char(other),
            };
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
    }

    fn names(app: &App) -> Vec<&str> {
        app.view_rows().map(|row| row.cell(0)).collect()
    }

    #[test]
    fn typed_filter_applies_to_cursor_column() {
        let mut app = app();
        press(&mut app, "l/>9\n");
        assert_eq!(names(&app), ["Ana", "Caio"]);
    }

    #[test]
    fn filters_stack_and_undo() {
        let mut app = app();
        press(&mut app, "ll=");
        assert_eq!(names(&app), ["Ana", "Caio"]);
        press(&mut app, "h/>10\n");
        assert_eq!(names(&app), ["Caio"]);
        press(&mut app, "u");
        assert_eq!(names(&app), ["Ana", "Caio"]);
        press(&mut app, "U");
        assert_eq!(app.view.len(), 4);
    }

    #[test]
    fn exclude_filter_removes_cell_value() {
        let mut app = app();
        press(&mut app, "ll!");
        assert_eq!(names(&app), ["Bia", "Dani"]);
    }

    #[test]
    fn sort_cycles_and_keeps_empty_cells_last() {
        let mut app = app();
        press(&mut app, "ls");
        assert_eq!(names(&app), ["Bia", "Ana", "Caio", "Dani"]);
        press(&mut app, "s");
        assert_eq!(names(&app), ["Caio", "Ana", "Bia", "Dani"]);
        press(&mut app, "s");
        assert_eq!(names(&app), ["Ana", "Bia", "Caio", "Dani"]);
    }

    #[test]
    fn cursor_follows_row_across_view_changes() {
        let mut app = app();
        press(&mut app, "jjls");
        assert_eq!(app.current_row().unwrap().cell(0), "Caio");
    }

    #[test]
    fn profile_value_becomes_filter() {
        let mut app = app();
        press(&mut app, "llpj\n");
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(app.filters.len(), 1);
        assert_eq!(app.view.len(), 2);
    }

    #[test]
    fn invalid_regex_reports_message_without_filtering() {
        let mut app = app();
        press(&mut app, "/~(\n");
        assert!(app.filters.is_empty());
        assert!(app.message.is_some());
    }

    #[test]
    fn hidden_columns_are_skipped_and_restored() {
        let mut app = app();
        press(&mut app, "l-");
        assert_eq!(app.layout, [0, 2]);
        assert_eq!(app.column, 2);
        press(&mut app, "h");
        assert_eq!(app.column, 0);
        press(&mut app, "-");
        press(&mut app, "-");
        assert_eq!(app.layout, [2]);
        assert!(app.message.is_some());
        press(&mut app, "+");
        assert_eq!(app.layout, [0, 1, 2]);
    }

    #[test]
    fn columns_reorder_with_the_cursor() {
        let mut app = app();
        press(&mut app, "L");
        assert_eq!(app.layout, [1, 0, 2]);
        assert_eq!(app.column, 0);
        press(&mut app, "LL");
        assert_eq!(app.layout, [1, 2, 0]);
        press(&mut app, "0");
        assert_eq!(app.column, 1);
        press(&mut app, "H");
        assert_eq!(app.layout, [1, 2, 0]);
    }

    #[test]
    fn freeze_toggles_through_the_cursor_column() {
        let mut app = app();
        press(&mut app, "lf");
        assert_eq!(app.frozen, 2);
        press(&mut app, "h-");
        assert_eq!(app.frozen, 1);
        press(&mut app, "f");
        assert_eq!(app.frozen, 0);
    }

    #[test]
    fn column_picker_jumps_by_fuzzy_name_and_unhides() {
        let mut app = app();
        press(&mut app, "ll-");
        assert_eq!(app.layout, [0, 1]);
        press(&mut app, "csts\n");
        assert_eq!(app.column, 2);
        assert_eq!(app.layout, [0, 1, 2]);
        press(&mut app, "cam\n");
        assert_eq!(app.column, 1);
    }

    #[test]
    fn fuzzy_score_prefers_substring_then_subsequence() {
        assert_eq!(fuzzy_score("amount", "mou"), Some(1));
        assert!(fuzzy_score("status", "sts").unwrap() >= 1000);
        assert_eq!(fuzzy_score("status", "xyz"), None);
        assert_eq!(fuzzy_score("Status", ""), Some(0));
    }

    #[test]
    fn kind_cycle_changes_how_numbers_are_read() {
        let options = ReadOptions {
            delimiter: Some(b';'),
            has_header: true,
        };
        let data = b"n;v\na;1.000\nb;999\nc;2.500\n";
        let mut app = App::new(read_delimited("x.csv", data, &options).unwrap());
        press(&mut app, "l/>999\n");
        assert_eq!(names(&app), ["a", "c"]);
        press(&mut app, "t");
        assert_eq!(names(&app), Vec::<&str>::new());
        press(&mut app, "Us");
        assert_eq!(names(&app), ["a", "c", "b"]);
    }

    #[test]
    fn export_follows_visible_column_order() {
        let mut app = app();
        press(&mut app, "l-H");
        let path = std::env::temp_dir().join(format!("vcat-export-{}.csv", std::process::id()));
        app.export(path.to_str().unwrap()).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(written.starts_with("status,name\nPAID,Ana\n"));
    }

    const ORDERS: &[u8] = br#"{
        "meta": {"page": 1, "note": "first page"},
        "orders": [
            {"id": 1, "status": "PAID", "customer": {"name": "Ana"}},
            {"id": 2, "status": "OPEN", "customer": {"name": "Bia"}},
            {"id": 3, "status": "PAID", "customer": {"name": "Caio"}}
        ]
    }"#;

    fn json_app(name: &str, data: &[u8]) -> App {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
        };
        App::new(crate::reader::read_document(name, data, &options).unwrap())
    }

    fn output(app: &App) -> String {
        let mut bytes = Vec::new();
        app.write_output(&mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn json_list_opens_in_the_grid_and_toggles_to_the_tree() {
        let mut app = json_app("x.json", br#"[{"a": 1, "b": "x"}, {"a": 2, "b": "y"}]"#);
        assert_eq!(app.screen, Screen::Grid);
        press(&mut app, "l=");
        assert_eq!(app.view.len(), 1);
        press(&mut app, "v");
        assert_eq!(app.screen, Screen::Tree);
        press(&mut app, "v");
        assert_eq!(app.screen, Screen::Grid);
        assert_eq!(app.view.len(), 1);
        assert_eq!(output(&app), "a,b\n1,x\n");
    }

    #[test]
    fn json_object_opens_in_the_tree_and_a_list_opens_as_table() {
        let mut app = json_app("x.json", ORDERS);
        assert_eq!(app.screen, Screen::Tree);
        press(&mut app, "v");
        assert_eq!(app.screen, Screen::Tree);
        assert!(app.message.is_some());

        press(&mut app, "jj\n");
        assert_eq!(app.screen, Screen::Grid);
        assert_eq!(app.set().name, ".orders");
        let columns: Vec<&str> = app
            .set()
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect();
        assert_eq!(columns, ["id", "status", "customer.name"]);

        press(&mut app, "l=");
        assert_eq!(app.view.len(), 2);
        press(&mut app, "\x1b");
        assert_eq!(app.screen, Screen::Tree);
        press(&mut app, "\n");
        assert_eq!(app.screen, Screen::Grid);
        assert_eq!(app.view.len(), 2);
    }

    #[test]
    fn tree_enter_toggles_containers_and_shows_scalars() {
        let mut app = json_app("x.json", ORDERS);
        press(&mut app, "j\n");
        assert_eq!(app.tree.as_ref().unwrap().visible.len(), 5);
        press(&mut app, "\n");
        assert_eq!(app.tree.as_ref().unwrap().visible.len(), 3);
        press(&mut app, "ll\n");
        assert!(matches!(app.mode, Mode::Value));
        press(&mut app, "x");
        assert!(matches!(app.mode, Mode::Normal));
    }

    #[test]
    fn tree_copies_the_jq_path_and_the_value() {
        let mut app = json_app("x.json", ORDERS);
        press(&mut app, "jlljy");
        assert_eq!(app.clipboard.as_deref(), Some(".meta.note"));
        press(&mut app, "Y");
        assert_eq!(app.clipboard.as_deref(), Some("first page"));
    }

    #[test]
    fn tree_search_filters_and_clears() {
        let mut app = json_app("x.json", ORDERS);
        press(&mut app, "/caio\n");
        let view = app.tree.as_ref().unwrap();
        assert_eq!(view.search.as_deref(), Some("caio"));
        assert_eq!(view.visible.len(), 5);
        press(&mut app, "u");
        assert_eq!(app.tree.as_ref().unwrap().visible.len(), 3);
        press(&mut app, "/zzz\n");
        assert!(app.message.is_some());
        assert_eq!(app.tree.as_ref().unwrap().search, None);
    }

    #[test]
    fn tree_output_is_the_node_under_the_cursor() {
        let mut app = json_app("x.json", ORDERS);
        press(&mut app, "j");
        assert_eq!(
            output(&app),
            "{\n  \"page\": 1,\n  \"note\": \"first page\"\n}\n"
        );
    }

    #[test]
    fn json_lines_open_as_a_table() {
        let mut app = json_app("x.jsonl", b"{\"a\": 1}\n{\"a\": 20}\n");
        assert_eq!(app.screen, Screen::Grid);
        press(&mut app, "/>5\n");
        assert_eq!(app.view.len(), 1);
    }

    const PEOPLE: &[u8] = b"id,cpf,contact,amount\n1,529.982.247-25,ana@example.com,10\n2,111.444.777-35,bia@example.com,20\n";

    #[test]
    fn mask_toggles_on_the_cursor_column_and_reaches_the_output() {
        let mut app = json_app("x.csv", PEOPLE);
        press(&mut app, "lm");
        assert_eq!(app.masked, [false, true, false, false]);
        assert_eq!(app.shown(1, "529.982.247-25"), "***.***.***-25");
        assert_eq!(
            output(&app).lines().nth(1).unwrap(),
            "1,***.***.***-25,ana@example.com,10"
        );
        press(&mut app, "m");
        assert_eq!(app.masked, [false; 4]);
    }

    #[test]
    fn auto_mask_finds_columns_by_name_and_by_content() {
        let mut app = json_app("x.csv", PEOPLE);
        press(&mut app, "M");
        assert_eq!(app.masked, [false, true, true, false]);
        assert_eq!(app.message.as_deref(), Some("masked cpf, contact"));
        assert_eq!(
            output(&app).lines().nth(2).unwrap(),
            "2,***.***.***-35,b***@example.com,20"
        );
    }

    #[test]
    fn mask_request_takes_names_and_reports_unknown_ones() {
        let mut app = json_app("x.csv", PEOPLE);
        app.request_mask("amount, nope");
        assert_eq!(app.masked, [false, false, false, true]);
        assert_eq!(app.message.as_deref(), Some("no column named nope"));
        app.request_mask("auto");
        assert_eq!(app.masked, [false, true, true, true]);
    }

    #[test]
    fn diff_opens_showing_only_the_differences() {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
        };
        let left = read_delimited("a.csv", b"id,v\n1,a\n2,b\n3,c\n", &options).unwrap();
        let right = read_delimited("b.csv", b"id,v\n1,a\n2,x\n4,d\n", &options).unwrap();
        let set = crate::diff::diff_sets(&left.sets[0], &right.sets[0], &[]).unwrap();
        let mut app = App::new(Document {
            name: "a ↔ b".to_string(),
            sets: vec![set],
            tree: None,
        });
        app.hide_unchanged();
        assert_eq!(
            output(&app),
            "change,id,v\nchanged,2,b → x\nremoved,3,c\nadded,4,d\n"
        );
        press(&mut app, "u");
        assert_eq!(app.view.len(), 4);
    }

    #[test]
    fn record_mode_navigates_fields_and_rows() {
        let mut app = app();
        press(&mut app, "\njl");
        assert!(matches!(app.mode, Mode::Record));
        assert_eq!(app.column, 1);
        assert_eq!(app.row, 1);
        press(&mut app, "\x1b");
        assert!(matches!(app.mode, Mode::Normal));
    }
}
