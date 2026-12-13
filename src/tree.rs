use std::borrow::Cow;
use std::collections::HashMap;

use serde_json::{Map, Number, Value};
use unicode_width::UnicodeWidthStr;

use crate::document::{Origin, RecordSet, Row};
use crate::reader::infer_columns;

const MAX_LABEL_WIDTH: usize = 32;
const MATCHES: u8 = 1;
const HAS_MATCHING_DESCENDANT: u8 = 2;

pub enum Label {
    Root,
    Key(Box<str>),
    Index(u32),
}

impl Label {
    pub fn text(&self) -> Cow<'_, str> {
        match self {
            Label::Root => Cow::Borrowed("."),
            Label::Key(key) => Cow::Borrowed(key),
            Label::Index(index) => Cow::Owned(format!("[{index}]")),
        }
    }
}

pub enum Content {
    Object,
    Array,
    String(Box<str>),
    Number(Number),
    Bool(bool),
    Null,
}

pub struct Node {
    pub label: Label,
    pub content: Content,
    pub depth: u16,
    pub parent: u32,
    pub end: u32,
    pub children: u32,
    pub child_label_width: u16,
}

impl Node {
    pub fn is_container(&self) -> bool {
        matches!(self.content, Content::Object | Content::Array)
    }

    pub fn type_name(&self) -> &'static str {
        match self.content {
            Content::Object => "object",
            Content::Array => "array",
            Content::String(_) => "string",
            Content::Number(_) => "number",
            Content::Bool(_) => "boolean",
            Content::Null => "null",
        }
    }
}

pub struct Tree {
    pub nodes: Vec<Node>,
    root_lines: Option<Vec<u64>>,
}

impl Tree {
    pub fn new(value: Value, root_lines: Option<Vec<u64>>) -> Self {
        let mut tree = Self {
            nodes: Vec::new(),
            root_lines,
        };
        tree.push(Label::Root, value, 0, 0);
        tree
    }

    fn push(&mut self, label: Label, value: Value, depth: u16, parent: u32) {
        let index = self.nodes.len();
        let (content, items): (Content, Vec<(Label, Value)>) = match value {
            Value::Object(map) => (
                Content::Object,
                map.into_iter()
                    .map(|(key, value)| (Label::Key(key.into()), value))
                    .collect(),
            ),
            Value::Array(items) => (
                Content::Array,
                items
                    .into_iter()
                    .enumerate()
                    .map(|(position, value)| (Label::Index(position as u32), value))
                    .collect(),
            ),
            Value::String(text) => (Content::String(text.into()), Vec::new()),
            Value::Number(number) => (Content::Number(number), Vec::new()),
            Value::Bool(flag) => (Content::Bool(flag), Vec::new()),
            Value::Null => (Content::Null, Vec::new()),
        };
        let child_label_width = items
            .iter()
            .map(|(label, _)| label.text().width())
            .max()
            .unwrap_or(0)
            .min(MAX_LABEL_WIDTH) as u16;
        self.nodes.push(Node {
            label,
            content,
            depth,
            parent,
            end: 0,
            children: items.len() as u32,
            child_label_width,
        });
        for (label, value) in items {
            self.push(label, value, depth + 1, index as u32);
        }
        self.nodes[index].end = self.nodes.len() as u32;
    }

    pub fn children(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.nodes[index].end as usize;
        let mut next = index + 1;
        std::iter::from_fn(move || {
            if next >= end {
                return None;
            }
            let current = next;
            next = self.nodes[current].end as usize;
            Some(current)
        })
    }

    pub fn path(&self, index: usize) -> String {
        let mut chain = Vec::new();
        let mut current = index;
        while current != 0 {
            chain.push(current);
            current = self.nodes[current].parent as usize;
        }
        let mut path = String::new();
        for &node in chain.iter().rev() {
            match &self.nodes[node].label {
                Label::Key(key) if is_identifier(key) => {
                    path.push('.');
                    path.push_str(key);
                }
                Label::Key(key) => {
                    if path.is_empty() {
                        path.push('.');
                    }
                    path.push('[');
                    path.push_str(&Value::String(key.to_string()).to_string());
                    path.push(']');
                }
                Label::Index(position) => {
                    if path.is_empty() {
                        path.push('.');
                    }
                    path.push_str(&format!("[{position}]"));
                }
                Label::Root => {}
            }
        }
        if path.is_empty() {
            path.push('.');
        }
        path
    }

    pub fn to_value(&self, index: usize) -> Value {
        match &self.nodes[index].content {
            Content::Object => Value::Object(
                self.children(index)
                    .map(|child| {
                        let key = self.nodes[child].label.text().into_owned();
                        (key, self.to_value(child))
                    })
                    .collect::<Map<String, Value>>(),
            ),
            Content::Array => Value::Array(
                self.children(index)
                    .map(|child| self.to_value(child))
                    .collect(),
            ),
            Content::String(text) => Value::String(text.to_string()),
            Content::Number(number) => Value::Number(number.clone()),
            Content::Bool(flag) => Value::Bool(*flag),
            Content::Null => Value::Null,
        }
    }

    pub fn pretty(&self, index: usize) -> String {
        serde_json::to_string_pretty(&self.to_value(index)).expect("a JSON value serializes")
    }

    pub fn display(&self, index: usize) -> String {
        let node = &self.nodes[index];
        match &node.content {
            Content::Object => format!("{{{}}}", node.children),
            Content::Array => format!("[{}]", node.children),
            Content::String(text) => Value::String(text.to_string()).to_string(),
            Content::Number(number) => number.to_string(),
            Content::Bool(flag) => flag.to_string(),
            Content::Null => "null".to_string(),
        }
    }

    pub fn plain(&self, index: usize) -> String {
        match &self.nodes[index].content {
            Content::String(text) => text.to_string(),
            Content::Object | Content::Array => self.pretty(index),
            _ => self.display(index),
        }
    }

    pub fn is_table(&self, index: usize) -> bool {
        let node = &self.nodes[index];
        matches!(node.content, Content::Array)
            && node.children > 0
            && self
                .children(index)
                .all(|child| matches!(self.nodes[child].content, Content::Object))
    }

    pub fn record_set(&self, index: usize) -> RecordSet {
        let mut names: Vec<String> = Vec::new();
        let mut positions: HashMap<String, usize> = HashMap::new();
        let mut only_numbers: Vec<bool> = Vec::new();
        let mut records: Vec<Vec<(usize, String)>> = Vec::new();

        let mut null_paths: Vec<String> = Vec::new();

        for element in self.children(index) {
            let mut cells = Vec::new();
            self.flatten(element, "", &mut |path, node| {
                let content = &self.nodes[node].content;
                if matches!(content, Content::Null) {
                    if !positions.contains_key(path) && !null_paths.iter().any(|seen| seen == path)
                    {
                        null_paths.push(path.to_string());
                    }
                    return;
                }
                let position = *positions.entry(path.to_string()).or_insert_with(|| {
                    names.push(path.to_string());
                    only_numbers.push(true);
                    names.len() - 1
                });
                if !matches!(content, Content::Number(_)) {
                    only_numbers[position] = false;
                }
                cells.push((position, self.cell_text(node)));
            });
            records.push(cells);
        }
        for path in null_paths {
            let nested = format!("{path}.");
            if !positions.contains_key(&path) && !names.iter().any(|name| name.starts_with(&nested))
            {
                names.push(path);
                only_numbers.push(false);
            }
        }

        let lines = self.root_lines.as_deref().filter(|_| index == 0);
        let rows: Vec<Row> = records
            .iter()
            .enumerate()
            .map(|(position, cells)| {
                let mut ordered = vec![""; names.len()];
                for (column, text) in cells {
                    ordered[*column] = text;
                }
                let line = lines
                    .and_then(|lines| lines.get(position).copied())
                    .unwrap_or(position as u64 + 1);
                Row::new(
                    ordered,
                    Origin {
                        line,
                        byte_start: 0,
                        byte_end: 0,
                    },
                )
            })
            .collect();

        let columns = infer_columns(names, &only_numbers, &rows);

        RecordSet {
            name: self.path(index),
            columns,
            rows,
            delimiter: b',',
            marks: Vec::new(),
        }
    }

    fn flatten(&self, index: usize, prefix: &str, emit: &mut impl FnMut(&str, usize)) {
        for child in self.children(index) {
            let node = &self.nodes[child];
            let label = node.label.text();
            let path = if prefix.is_empty() {
                label.into_owned()
            } else {
                format!("{prefix}.{label}")
            };
            if matches!(node.content, Content::Object) && node.children > 0 {
                self.flatten(child, &path, emit);
            } else {
                emit(&path, child);
            }
        }
    }

    fn cell_text(&self, index: usize) -> String {
        match &self.nodes[index].content {
            Content::String(text) => text.to_string(),
            Content::Null => String::new(),
            Content::Object | Content::Array => self.to_value(index).to_string(),
            _ => self.display(index),
        }
    }

    fn match_flags(&self, query: &str) -> Vec<u8> {
        let query = query.to_lowercase();
        let mut flags: Vec<u8> = self
            .nodes
            .iter()
            .map(|node| {
                let scalar = match &node.content {
                    Content::String(text) => text.to_lowercase().contains(&query),
                    Content::Number(number) => number.to_string().contains(&query),
                    Content::Bool(flag) => flag.to_string().contains(&query),
                    Content::Null => "null".contains(&query),
                    Content::Object | Content::Array => false,
                };
                let label = match &node.label {
                    Label::Key(key) => key.to_lowercase().contains(&query),
                    Label::Index(_) | Label::Root => false,
                };
                if scalar || label { MATCHES } else { 0 }
            })
            .collect();
        for index in (1..flags.len()).rev() {
            if flags[index] != 0 {
                flags[self.nodes[index].parent as usize] |= HAS_MATCHING_DESCENDANT;
            }
        }
        flags
    }
}

fn is_identifier(key: &str) -> bool {
    let mut characters = key.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VisibleNode {
    pub node: u32,
    pub open: bool,
}

pub struct TreeView {
    pub tree: Tree,
    pub visible: Vec<VisibleNode>,
    pub cursor: usize,
    pub offset: usize,
    pub search: Option<String>,
    expanded: Vec<bool>,
}

impl TreeView {
    pub fn new(tree: Tree) -> Self {
        let mut expanded = vec![false; tree.nodes.len()];
        expanded[0] = true;
        let mut view = Self {
            tree,
            visible: Vec::new(),
            cursor: 0,
            offset: 0,
            search: None,
            expanded,
        };
        view.refresh();
        view
    }

    pub fn current(&self) -> Option<usize> {
        self.visible
            .get(self.cursor)
            .map(|visible| visible.node as usize)
    }

    pub fn move_cursor(&mut self, delta: isize) {
        let last = self.visible.len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(delta).min(last);
    }

    pub fn open_or_descend(&mut self) {
        let Some(visible) = self.visible.get(self.cursor).copied() else {
            return;
        };
        let node = &self.tree.nodes[visible.node as usize];
        if !node.is_container() || node.children == 0 {
            return;
        }
        if visible.open {
            self.move_cursor(1);
        } else {
            self.expanded[visible.node as usize] = true;
            self.refresh();
        }
    }

    pub fn close_or_ascend(&mut self) {
        let Some(visible) = self.visible.get(self.cursor).copied() else {
            return;
        };
        let index = visible.node as usize;
        if self.expanded[index] && self.tree.nodes[index].is_container() {
            self.expanded[index] = false;
            self.refresh();
            if self.current() == Some(index) && !self.visible[self.cursor].open {
                return;
            }
        }
        let parent = self.tree.nodes[index].parent;
        if let Some(position) = self
            .visible
            .iter()
            .position(|visible| visible.node == parent)
        {
            self.cursor = position;
        }
    }

    pub fn toggle(&mut self) {
        let Some(index) = self.current() else {
            return;
        };
        self.expanded[index] = !self.expanded[index];
        self.refresh();
    }

    pub fn expand_all(&mut self) {
        let Some(index) = self.current() else {
            return;
        };
        let end = self.tree.nodes[index].end as usize;
        for node in index..end {
            self.expanded[node] = self.tree.nodes[node].is_container();
        }
        self.refresh();
    }

    pub fn collapse_all(&mut self) {
        self.expanded.fill(false);
        self.expanded[0] = true;
        self.refresh();
    }

    pub fn set_search(&mut self, query: &str) {
        let query = query.trim();
        self.search = (!query.is_empty()).then(|| query.to_string());
        self.refresh();
    }

    fn refresh(&mut self) {
        let anchor = self.current();
        let flags = self
            .search
            .as_deref()
            .map(|query| self.tree.match_flags(query));
        let nodes = &self.tree.nodes;
        let mut visible = Vec::new();
        let mut inside_match_until = 0usize;
        let mut index = 0usize;
        while index < nodes.len() {
            let node = &nodes[index];
            let (shown, forced) = match &flags {
                None => (true, false),
                Some(flags) => {
                    let flag = flags[index];
                    let inside = index < inside_match_until;
                    if flag & MATCHES != 0 {
                        inside_match_until = inside_match_until.max(node.end as usize);
                    }
                    (flag != 0 || inside, flag & HAS_MATCHING_DESCENDANT != 0)
                }
            };
            if !shown {
                index = node.end as usize;
                continue;
            }
            let open = node.is_container() && node.children > 0 && (forced || self.expanded[index]);
            visible.push(VisibleNode {
                node: index as u32,
                open,
            });
            index = if open { index + 1 } else { node.end as usize };
        }

        let mut target = anchor;
        self.cursor = 0;
        while let Some(node) = target {
            if let Some(position) = visible
                .iter()
                .position(|visible| visible.node as usize == node)
            {
                self.cursor = position;
                break;
            }
            target = (node != 0).then(|| nodes[node].parent as usize);
        }
        self.visible = visible;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Decimal, Kind};

    fn tree(text: &str) -> Tree {
        Tree::new(serde_json::from_str(text).unwrap(), None)
    }

    fn labels(view: &TreeView) -> Vec<String> {
        view.visible
            .iter()
            .map(|visible| {
                view.tree.nodes[visible.node as usize]
                    .label
                    .text()
                    .into_owned()
            })
            .collect()
    }

    const CONFIG: &str = r#"{
        "services": {"api": {"image": "registry/api:1.4", "ports": [80, 443]}, "worker": {"replicas": 2}},
        "volumes": {"data": null},
        "debug": false
    }"#;

    #[test]
    fn keeps_key_order_and_counts_children() {
        let tree = tree(CONFIG);
        let top: Vec<String> = tree
            .children(0)
            .map(|child| tree.nodes[child].label.text().into_owned())
            .collect();
        assert_eq!(top, ["services", "volumes", "debug"]);
        assert_eq!(tree.display(0), "{3}");
    }

    #[test]
    fn builds_jq_paths() {
        let nested = tree(r#"{"a": {"b c": [10, {"d": 1}]}, "0x": 1}"#);
        let paths: Vec<String> = (0..nested.nodes.len())
            .map(|index| nested.path(index))
            .collect();
        assert_eq!(
            paths,
            [
                ".",
                ".a",
                ".a[\"b c\"]",
                ".a[\"b c\"][0]",
                ".a[\"b c\"][1]",
                ".a[\"b c\"][1].d",
                ".[\"0x\"]",
            ]
        );
        assert_eq!(tree("[1]").path(1), ".[0]");
    }

    #[test]
    fn round_trips_values_and_keeps_number_text() {
        let tree = tree(r#"{"id": 12345678901234567890123, "rate": 1.50, "tags": ["a"]}"#);
        assert_eq!(
            tree.to_value(0).to_string(),
            r#"{"id":12345678901234567890123,"rate":1.50,"tags":["a"]}"#
        );
    }

    #[test]
    fn detects_lists_of_objects() {
        let tree = tree(r#"{"rows": [{"a": 1}, {"a": 2}], "mixed": [{"a": 1}, 2], "empty": []}"#);
        let children: Vec<usize> = tree.children(0).collect();
        assert!(tree.is_table(children[0]));
        assert!(!tree.is_table(children[1]));
        assert!(!tree.is_table(children[2]));
        assert!(!tree.is_table(0));
    }

    #[test]
    fn record_set_flattens_nested_objects_into_path_columns() {
        let tree = tree(
            r#"[
                {"name": "Ana", "address": {"city": "Rio", "geo": {"lat": 1.5}}, "tags": ["a", "b"], "amount": 1.500},
                {"name": "Bia", "amount": 20, "address": null, "extra": {}, "gone": null}
            ]"#,
        );
        let set = tree.record_set(0);
        let names: Vec<&str> = set
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "name",
                "address.city",
                "address.geo.lat",
                "tags",
                "amount",
                "extra",
                "gone"
            ]
        );
        assert_eq!(set.name, ".");
        assert_eq!(set.rows[0].cell(1), "Rio");
        assert_eq!(set.rows[0].cell(3), r#"["a","b"]"#);
        assert_eq!(set.rows[1].cell(1), "");
        assert_eq!(set.rows[1].cell(2), "");
        assert_eq!(set.rows[1].cell(5), "{}");
        assert_eq!(set.columns[4].kind, Kind::Number(Decimal::Dot));
        assert_eq!(set.columns[0].kind, Kind::Text);
        assert_eq!(set.rows[1].origin.line, 2);
    }

    #[test]
    fn record_set_uses_source_lines_for_the_root() {
        let value = serde_json::from_str(r#"[{"a": 1}, {"a": 2}]"#).unwrap();
        let tree = Tree::new(value, Some(vec![1, 4]));
        assert_eq!(tree.record_set(0).rows[1].origin.line, 4);
    }

    #[test]
    fn starts_with_only_the_root_open() {
        let view = TreeView::new(tree(CONFIG));
        assert_eq!(labels(&view), [".", "services", "volumes", "debug"]);
        assert!(view.visible[0].open);
        assert!(!view.visible[1].open);
    }

    #[test]
    fn opens_descends_closes_and_ascends() {
        let mut view = TreeView::new(tree(CONFIG));
        view.move_cursor(1);
        view.open_or_descend();
        assert_eq!(
            labels(&view),
            [".", "services", "api", "worker", "volumes", "debug"]
        );
        view.open_or_descend();
        assert_eq!(view.cursor, 2);
        view.close_or_ascend();
        assert_eq!(view.cursor, 1);
        view.close_or_ascend();
        assert_eq!(labels(&view), [".", "services", "volumes", "debug"]);
        assert_eq!(view.cursor, 1);
        view.close_or_ascend();
        assert_eq!(view.cursor, 0);
    }

    #[test]
    fn expands_the_whole_subtree_and_collapses_everything() {
        let mut view = TreeView::new(tree(CONFIG));
        view.move_cursor(1);
        view.expand_all();
        assert_eq!(
            labels(&view),
            [
                ".", "services", "api", "image", "ports", "[0]", "[1]", "worker", "replicas",
                "volumes", "debug"
            ]
        );
        view.move_cursor(4);
        view.collapse_all();
        assert_eq!(labels(&view), [".", "services", "volumes", "debug"]);
        assert_eq!(view.cursor, 1);
    }

    #[test]
    fn search_keeps_parents_of_matches_visible() {
        let mut view = TreeView::new(tree(CONFIG));
        view.set_search("REPLICAS");
        assert_eq!(labels(&view), [".", "services", "worker", "replicas"]);
        view.set_search("443");
        assert_eq!(labels(&view), [".", "services", "api", "ports", "[1]"]);
        view.set_search("nothing-here");
        assert!(view.visible.is_empty());
        assert_eq!(view.current(), None);
        view.set_search("");
        assert_eq!(labels(&view), [".", "services", "volumes", "debug"]);
    }

    #[test]
    fn search_match_on_a_container_keeps_its_children_reachable() {
        let mut view = TreeView::new(tree(CONFIG));
        view.set_search("worker");
        assert_eq!(labels(&view), [".", "services", "worker"]);
        view.move_cursor(2);
        view.open_or_descend();
        assert_eq!(labels(&view), [".", "services", "worker", "replicas"]);
    }
}
