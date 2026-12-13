use std::borrow::Cow;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::document::{Document, Origin, RecordSet, Row};
use crate::reader::infer_columns;

const BUILT_IN: [&str; 3] = [
    include_str!("../layouts/cnab240.toml"),
    include_str!("../layouts/cnab400.toml"),
    include_str!("../layouts/cnab444.toml"),
];
const DETECTION_LINES: usize = 50;
const BUILT_IN_ORIGIN: &str = "built-in";
pub const ISSUES_SET: &str = "issues";
const ISSUE_COLUMNS: [&str; 4] = ["line", "record", "field", "problem"];

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub line_length: usize,
    #[serde(default)]
    detect: Vec<Match>,
    #[serde(rename = "record")]
    records: Vec<RecordLayout>,
    #[serde(default, rename = "check")]
    checks: Vec<Check>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct RecordLayout {
    name: String,
    #[serde(default, rename = "match")]
    matches: Vec<Match>,
    #[serde(rename = "field")]
    fields: Vec<Field>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Match {
    start: usize,
    value: String,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Field {
    name: String,
    start: usize,
    length: Option<usize>,
    end: Option<usize>,
    #[serde(default)]
    kind: FieldKind,
    decimals: Option<usize>,
    format: Option<String>,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    values: Vec<String>,
}

#[derive(Deserialize, Debug, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum FieldKind {
    #[default]
    Text,
    Number,
    Date,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Check {
    #[serde(rename = "type")]
    kind: CheckKind,
    record: Option<String>,
    field: String,
    #[serde(default)]
    of: Vec<String>,
    group_by: Option<String>,
    reset_on: Option<String>,
    value: Option<String>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum CheckKind {
    Sequence,
    Count,
    Sum,
}

impl Field {
    fn length(&self) -> usize {
        match (self.length, self.end) {
            (Some(length), _) => length,
            (None, Some(end)) => (end + 1).saturating_sub(self.start),
            (None, None) => 0,
        }
    }

    fn date_format(&self) -> &str {
        self.format.as_deref().unwrap_or("DDMMYYYY")
    }
}

impl Layout {
    pub fn parse(text: &str) -> Result<Self> {
        let layout: Layout = toml::from_str(text)?;
        layout.validate()?;
        Ok(layout)
    }

    fn validate(&self) -> Result<()> {
        ensure!(self.line_length > 0, "line_length must be positive");
        ensure!(!self.records.is_empty(), "the layout has no record");
        for rule in &self.detect {
            ensure!(rule.start >= 1, "detect: start counts from 1");
        }
        for (index, record) in self.records.iter().enumerate() {
            let repeated = self.records[..index]
                .iter()
                .any(|other| other.name == record.name);
            ensure!(!repeated, "record {} is declared twice", record.name);
            ensure!(
                !record.fields.is_empty(),
                "record {} has no field",
                record.name
            );
            for rule in &record.matches {
                ensure!(
                    rule.start >= 1,
                    "record {}: match start counts from 1",
                    record.name
                );
            }
            for field in &record.fields {
                let place = format!("record {}, field {}", record.name, field.name);
                ensure!(field.start >= 1, "{place}: start counts from 1");
                ensure!(
                    field.length.is_some() != field.end.is_some(),
                    "{place}: give either length or end"
                );
                ensure!(field.length() >= 1, "{place}: end comes before start");
                ensure!(
                    field.start + field.length() - 1 <= self.line_length,
                    "{place}: goes past the line length"
                );
                ensure!(
                    field.decimals.is_none() || field.kind == FieldKind::Number,
                    "{place}: decimals needs kind = \"number\""
                );
                if field.kind == FieldKind::Date {
                    let format = field.date_format();
                    ensure!(
                        matches!(format, "DDMMYYYY" | "DDMMYY" | "YYYYMMDD" | "YYMMDD")
                            && format.len() == field.length(),
                        "{place}: date format {format} does not fit the field"
                    );
                }
            }
        }
        for check in &self.checks {
            let known = |name: &String| self.records.iter().any(|record| &record.name == name);
            for name in check.of.iter().chain(&check.record).chain(&check.reset_on) {
                ensure!(
                    known(name),
                    "check on {}: no record named {name}",
                    check.field
                );
            }
            match check.kind {
                CheckKind::Sequence => {}
                CheckKind::Count => {
                    ensure!(check.record.is_some(), "a count check needs a record")
                }
                CheckKind::Sum => ensure!(
                    check.record.is_some() && check.value.is_some(),
                    "a sum check needs a record and a value"
                ),
            }
        }
        Ok(())
    }

    fn record_of(&self, line: &str) -> Option<usize> {
        self.records.iter().position(|record| {
            record
                .matches
                .iter()
                .all(|rule| slice(line, rule.start, rule.value.chars().count()) == rule.value)
        })
    }

    fn fits(&self, lines: &[&str]) -> Option<usize> {
        let first = lines.first()?;
        let same_length = lines
            .iter()
            .take(DETECTION_LINES)
            .all(|line| line.chars().count() == self.line_length);
        let identified = self
            .record_of(first)
            .is_some_and(|record| !self.records[record].matches.is_empty());
        let detected = self
            .detect
            .iter()
            .all(|rule| slice(first, rule.start, rule.value.chars().count()) == rule.value);
        (same_length && identified && detected).then_some(self.detect.len())
    }
}

pub struct Library {
    pub layouts: Vec<(Layout, String)>,
    pub problems: Vec<String>,
}

impl Library {
    pub fn load(user_directory: Option<&Path>) -> Self {
        let mut layouts = Vec::new();
        let mut problems = Vec::new();
        let mut files: Vec<PathBuf> = user_directory
            .and_then(|directory| std::fs::read_dir(directory).ok())
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "toml")
            })
            .collect();
        files.sort();
        for file in files {
            let parsed = std::fs::read_to_string(&file)
                .map_err(anyhow::Error::from)
                .and_then(|text| Layout::parse(&text));
            match parsed {
                Ok(layout) => layouts.push((layout, file.display().to_string())),
                Err(error) => problems.push(format!("{}: {error:#}", file.display())),
            }
        }
        for text in BUILT_IN {
            let layout = Layout::parse(text).expect("built-in layouts are valid");
            if !layouts.iter().any(|(other, _)| other.name == layout.name) {
                layouts.push((layout, BUILT_IN_ORIGIN.to_string()));
            }
        }
        Self { layouts, problems }
    }

    pub fn find(&self, name: &str) -> Result<Layout> {
        if let Some(position) = self
            .layouts
            .iter()
            .position(|(layout, _)| layout.name == name)
        {
            let text = match self.layouts[position].1.as_str() {
                BUILT_IN_ORIGIN => BUILT_IN
                    .iter()
                    .find(|text| Layout::parse(text).is_ok_and(|layout| layout.name == name))
                    .map(|text| text.to_string())
                    .expect("a built-in layout has its text"),
                path => std::fs::read_to_string(path)?,
            };
            return Layout::parse(&text);
        }
        let path = Path::new(name);
        if path.is_file() {
            let text = std::fs::read_to_string(path)?;
            return Layout::parse(&text).with_context(|| format!("invalid layout {name}"));
        }
        let known: Vec<&str> = self
            .layouts
            .iter()
            .map(|(layout, _)| layout.name.as_str())
            .collect();
        match self.problems.iter().find(|problem| problem.contains(name)) {
            Some(problem) => bail!("invalid layout {problem}"),
            None => bail!(
                "no layout named {name}; known layouts: {}",
                known.join(", ")
            ),
        }
    }

    pub fn detect(&self, text: &str) -> Option<&Layout> {
        let lines = content_lines(text);
        let lines: Vec<&str> = lines.iter().map(|&(_, line)| line).collect();
        let candidates: Vec<(bool, usize, &Layout)> = self
            .layouts
            .iter()
            .filter_map(|(layout, origin)| {
                Some((origin == BUILT_IN_ORIGIN, layout.fits(&lines)?, layout))
            })
            .collect();
        let best = candidates
            .iter()
            .map(|&(built_in, rules, _)| (built_in, std::cmp::Reverse(rules)))
            .min()?;
        let tied: Vec<&Layout> = candidates
            .iter()
            .filter(|&&(built_in, rules, _)| (built_in, std::cmp::Reverse(rules)) == best)
            .map(|&(_, _, layout)| layout)
            .collect();
        if tied.len() == 1 {
            return tied.first().copied();
        }
        tied.into_iter().min_by_key(|layout| {
            read_fixed("", text, layout)
                .sets
                .iter()
                .find(|set| set.name == ISSUES_SET)
                .map_or(0, |set| set.rows.len())
        })
    }
}

pub fn user_directory() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(base.join("vcat").join("layouts"))
}

fn content_lines(text: &str) -> Vec<(u64, &str)> {
    text.lines()
        .enumerate()
        .map(|(index, line)| (index as u64 + 1, line.trim_end_matches('\r')))
        .filter(|(_, line)| !line.trim_matches('\u{1a}').is_empty())
        .collect()
}

fn slice(line: &str, start: usize, length: usize) -> Cow<'_, str> {
    let from = start.saturating_sub(1);
    if line.is_ascii() {
        let from = from.min(line.len());
        let to = (from + length).min(line.len());
        Cow::Borrowed(&line[from..to])
    } else {
        Cow::Owned(line.chars().skip(from).take(length).collect())
    }
}

struct Issue {
    line: u64,
    record: String,
    field: String,
    problem: String,
}

struct Line<'a> {
    number: u64,
    text: &'a str,
    record: Option<usize>,
}

impl Line<'_> {
    fn raw(&self, layout: &Layout, field: &str) -> Option<Cow<'_, str>> {
        let record = &layout.records[self.record?];
        let field = record
            .fields
            .iter()
            .find(|candidate| candidate.name == field)?;
        Some(slice(self.text, field.start, field.length()))
    }

    fn integer(&self, layout: &Layout, field: &str) -> Option<u128> {
        self.raw(layout, field)?.trim().parse().ok()
    }

    fn is_one_of(&self, layout: &Layout, names: &[String]) -> bool {
        names.is_empty()
            || self
                .record
                .is_some_and(|record| names.contains(&layout.records[record].name))
    }
}

pub fn read_fixed(name: &str, text: &str, layout: &Layout) -> Document {
    let lines: Vec<Line> = content_lines(text)
        .into_iter()
        .map(|(number, text)| Line {
            number,
            text,
            record: layout.record_of(text),
        })
        .collect();

    let mut issues: Vec<Issue> = Vec::new();
    let mut rows: Vec<Vec<Row>> = layout.records.iter().map(|_| Vec::new()).collect();
    let mut unmatched: Vec<Row> = Vec::new();
    for line in &lines {
        let origin = Origin {
            line: line.number,
            byte_start: 0,
            byte_end: 0,
        };
        let length = line.text.chars().count();
        let record_name = line
            .record
            .map(|record| layout.records[record].name.as_str())
            .unwrap_or("");
        if length != layout.line_length {
            issues.push(Issue {
                line: line.number,
                record: record_name.to_string(),
                field: String::new(),
                problem: format!(
                    "line has {length} characters, expected {}",
                    layout.line_length
                ),
            });
        }
        let Some(record) = line.record else {
            issues.push(Issue {
                line: line.number,
                record: String::new(),
                field: String::new(),
                problem: "line matches no record of the layout".to_string(),
            });
            unmatched.push(Row::new([line.text], origin));
            continue;
        };
        let mut cells = Vec::new();
        for field in &layout.records[record].fields {
            let raw = slice(line.text, field.start, field.length());
            let (cell, problem) = convert(field, &raw);
            if let Some(problem) = problem {
                issues.push(Issue {
                    line: line.number,
                    record: record_name.to_string(),
                    field: field.name.clone(),
                    problem,
                });
            }
            cells.push(cell);
        }
        rows[record].push(Row::new(cells.iter().map(String::as_str), origin));
    }
    for check in &layout.checks {
        run_check(layout, check, &lines, &mut issues);
    }
    issues.sort_by_key(|issue| issue.line);

    let mut sets = Vec::new();
    for (record, rows) in layout.records.iter().zip(rows) {
        if rows.is_empty() {
            continue;
        }
        let names = record
            .fields
            .iter()
            .map(|field| field.name.clone())
            .collect();
        let numeric: Vec<bool> = record
            .fields
            .iter()
            .map(|field| field.decimals.is_some())
            .collect();
        sets.push(RecordSet {
            name: record.name.clone(),
            columns: infer_columns(names, &numeric, &rows),
            rows,
            delimiter: b',',
            marks: Vec::new(),
        });
    }
    if !unmatched.is_empty() {
        sets.push(RecordSet {
            name: "unmatched".to_string(),
            columns: infer_columns(vec!["line".to_string()], &[], &unmatched),
            rows: unmatched,
            delimiter: b',',
            marks: Vec::new(),
        });
    }
    let notice = (!issues.is_empty()).then(|| {
        format!(
            "{}: {} validation issues, Tab until the issues table",
            layout.name,
            issues.len()
        )
    });
    if !issues.is_empty() {
        let rows: Vec<Row> = issues
            .iter()
            .map(|issue| {
                let line = issue.line.to_string();
                Row::new(
                    [
                        line.as_str(),
                        issue.record.as_str(),
                        issue.field.as_str(),
                        issue.problem.as_str(),
                    ],
                    Origin {
                        line: issue.line,
                        byte_start: 0,
                        byte_end: 0,
                    },
                )
            })
            .collect();
        let names = ISSUE_COLUMNS.iter().map(|name| name.to_string()).collect();
        sets.push(RecordSet {
            name: ISSUES_SET.to_string(),
            columns: infer_columns(names, &[], &rows),
            rows,
            delimiter: b',',
            marks: Vec::new(),
        });
    }

    Document {
        name: format!("{name} [{}]", layout.name),
        sets,
        tree: None,
        path: None,
        source: None,
        notice,
        layout: Some(layout.name.clone()),
    }
}

fn convert(field: &Field, raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        let problem = field
            .required
            .then(|| "required field is blank".to_string());
        return (String::new(), problem);
    }
    if !field.values.is_empty() && !field.values.iter().any(|value| value == trimmed) {
        let problem = format!("{trimmed:?} is not one of {}", field.values.join(", "));
        return (trimmed.to_string(), Some(problem));
    }
    match field.kind {
        FieldKind::Text => (raw.trim_end().to_string(), None),
        FieldKind::Number => {
            if !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
                let problem = format!("expected only digits, found {trimmed:?}");
                return (trimmed.to_string(), Some(problem));
            }
            match field.decimals {
                None => (trimmed.to_string(), None),
                Some(decimals) => {
                    let digits = format!("{trimmed:0>width$}", width = decimals + 1);
                    let (whole, fraction) = digits.split_at(digits.len() - decimals);
                    let whole = whole.trim_start_matches('0');
                    let whole = if whole.is_empty() { "0" } else { whole };
                    if decimals == 0 {
                        (whole.to_string(), None)
                    } else {
                        (format!("{whole}.{fraction}"), None)
                    }
                }
            }
        }
        FieldKind::Date => {
            if trimmed.bytes().all(|byte| byte == b'0') {
                return (String::new(), None);
            }
            match parse_date(trimmed, field.date_format()) {
                Some(date) => (date, None),
                None => {
                    let problem = format!("{trimmed:?} is not a {} date", field.date_format());
                    (trimmed.to_string(), Some(problem))
                }
            }
        }
    }
}

fn parse_date(raw: &str, format: &str) -> Option<String> {
    if raw.len() != format.len() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let part = |letter: char| -> Option<u32> {
        let from = format.find(letter)?;
        let to = format.rfind(letter)? + 1;
        raw[from..to].parse().ok()
    };
    let (day, month, mut year) = (part('D')?, part('M')?, part('Y')?);
    if !format.contains("YYYY") {
        year += 2000;
    }
    ((1..=31).contains(&day) && (1..=12).contains(&month))
        .then(|| format!("{year:04}-{month:02}-{day:02}"))
}

fn run_check(layout: &Layout, check: &Check, lines: &[Line], issues: &mut Vec<Issue>) {
    let record_name = |line: &Line| {
        line.record
            .map(|record| layout.records[record].name.clone())
            .unwrap_or_default()
    };
    let mut report = |line: &Line, problem: String| {
        issues.push(Issue {
            line: line.number,
            record: record_name(line),
            field: check.field.clone(),
            problem,
        })
    };

    if check.kind == CheckKind::Sequence {
        let mut expected = 0u128;
        for line in lines {
            if check.reset_on.is_some() && Some(record_name(line)) == check.reset_on {
                expected = 0;
            }
            if !line.is_one_of(layout, &check.of) {
                continue;
            }
            let Some(raw) = line.raw(layout, &check.field) else {
                continue;
            };
            expected += 1;
            if raw.trim().parse() != Ok(expected) {
                report(
                    line,
                    format!("sequence is {}, expected {expected}", raw.trim()),
                );
            }
        }
        return;
    }

    let owner = check.record.as_deref().unwrap_or("");
    for holder in lines.iter().filter(|line| record_name(line) == owner) {
        let group = check
            .group_by
            .as_deref()
            .map(|field| holder.raw(layout, field));
        let members = lines.iter().filter(|line| {
            line.is_one_of(layout, &check.of)
                && check
                    .group_by
                    .as_deref()
                    .is_none_or(|field| Some(line.raw(layout, field)) == group)
        });
        let (actual, noun) = match (check.kind, check.value.as_deref()) {
            (CheckKind::Sum, Some(value)) => (
                members
                    .filter_map(|line| line.integer(layout, value))
                    .sum::<u128>(),
                "sum",
            ),
            _ => (members.count() as u128, "count"),
        };
        let declared = holder.integer(layout, &check.field);
        if declared != Some(actual) {
            let declared = holder.raw(layout, &check.field).unwrap_or_default();
            report(
                holder,
                format!(
                    "declares {}, the file's {noun} is {actual}",
                    declared.trim()
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: &str = r#"
name = "tiny"
line_length = 20

[[record]]
name = "header"
match = [{ start = 1, value = "0" }]
field = [
    { name = "type", start = 1, length = 1 },
    { name = "date", start = 2, end = 9, kind = "date" },
    { name = "name", start = 10, end = 18 },
    { name = "seq", start = 19, end = 20, kind = "number" },
]

[[record]]
name = "trailer"
match = [{ start = 1, value = "9" }]
field = [
    { name = "type", start = 1, length = 1 },
    { name = "count", start = 2, end = 5, kind = "number" },
    { name = "total", start = 6, end = 15, kind = "number", decimals = 2 },
    { name = "seq", start = 19, end = 20, kind = "number" },
]

[[record]]
name = "detail"
match = [{ start = 1, value = "1" }]
field = [
    { name = "type", start = 1, length = 1 },
    { name = "kind", start = 2, length = 1, values = ["A", "B"] },
    { name = "amount", start = 3, end = 12, kind = "number", decimals = 2, required = true },
    { name = "note", start = 13, end = 18 },
    { name = "seq", start = 19, end = 20, kind = "number" },
]

[[check]]
type = "sequence"
field = "seq"

[[check]]
type = "count"
record = "trailer"
field = "count"

[[check]]
type = "sum"
record = "trailer"
field = "total"
of = ["detail"]
value = "amount"
"#;

    const GOOD: &str = "010122026ACME     01\r\n1A0000012345hello 02\r\n1B0000000005      03\r\n900040000012350   04\r\n";

    fn layout() -> Layout {
        Layout::parse(LAYOUT).unwrap()
    }

    fn set<'a>(document: &'a Document, name: &str) -> &'a RecordSet {
        document.sets.iter().find(|set| set.name == name).unwrap()
    }

    fn cells(set: &RecordSet, row: usize) -> Vec<&str> {
        (0..set.columns.len())
            .map(|column| set.rows[row].cell(column))
            .collect()
    }

    #[test]
    fn splits_lines_into_one_table_per_record() {
        let document = read_fixed("x.rem", GOOD, &layout());
        let names: Vec<&str> = document.sets.iter().map(|set| set.name.as_str()).collect();
        assert_eq!(names, ["header", "trailer", "detail"]);
        assert_eq!(document.name, "x.rem [tiny]");
        assert_eq!(document.notice, None);
        assert_eq!(
            cells(set(&document, "header"), 0),
            ["0", "2026-12-10", "ACME", "01"]
        );
        let detail = set(&document, "detail");
        assert_eq!(cells(detail, 0), ["1", "A", "123.45", "hello", "02"]);
        assert_eq!(cells(detail, 1), ["1", "B", "0.05", "", "03"]);
        assert_eq!(detail.rows[1].origin.line, 3);
        assert_eq!(
            cells(set(&document, "trailer"), 0),
            ["9", "0004", "123.50", "04"]
        );
    }

    #[test]
    fn field_kinds_reach_the_columns() {
        use crate::value::{Decimal, Kind};
        let document = read_fixed("x.rem", GOOD, &layout());
        assert_eq!(set(&document, "header").columns[1].kind, Kind::Date);
        assert_eq!(
            set(&document, "detail").columns[2].kind,
            Kind::Number(Decimal::Dot)
        );
        assert_eq!(set(&document, "detail").columns[4].kind, Kind::Text);
    }

    #[test]
    fn reports_field_and_structure_issues() {
        let bad = "\
032132026ACME     01
1C00000123X5hello 02
1A                05
7 unknown record  04
90009000001000    0
";
        let document = read_fixed("x.rem", bad, &layout());
        let issues = set(&document, "issues");
        let problems: Vec<String> = issues
            .rows
            .iter()
            .map(|row| {
                cells(
                    issues,
                    issues
                        .rows
                        .iter()
                        .position(|r| std::ptr::eq(r, row))
                        .unwrap(),
                )
                .join("|")
            })
            .collect();
        assert_eq!(
            problems,
            [
                "1|header|date|\"32132026\" is not a DDMMYYYY date",
                "2|detail|kind|\"C\" is not one of A, B",
                "2|detail|amount|expected only digits, found \"00000123X5\"",
                "3|detail|amount|required field is blank",
                "3|detail|seq|sequence is 05, expected 3",
                "4|||line matches no record of the layout",
                "5|trailer||line has 19 characters, expected 20",
                "5|trailer|seq|sequence is 0, expected 4",
                "5|trailer|count|declares 0009, the file's count is 5",
                "5|trailer|total|declares 000001000, the file's sum is 0",
            ]
        );
        assert_eq!(
            set(&document, "unmatched").rows[0].cell(0),
            "7 unknown record  04"
        );
        assert_eq!(
            document.notice.as_deref(),
            Some("tiny: 10 validation issues, Tab until the issues table")
        );
    }

    #[test]
    fn rejects_inconsistent_layouts() {
        let broken = [
            LAYOUT.replace("line_length = 20", "line_length = 12"),
            LAYOUT.replace(
                "start = 2, end = 9, kind = \"date\"",
                "start = 2, end = 8, kind = \"date\"",
            ),
            LAYOUT.replace("start = 10, end = 18", "start = 10"),
            LAYOUT.replace("of = [\"detail\"]", "of = [\"nope\"]"),
            LAYOUT.replace("name = \"trailer\"", "name = \"header\""),
            LAYOUT.replace("line_length = 20", "line_length = 20\ntypo = 1"),
        ];
        for text in broken {
            assert!(Layout::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn built_in_layouts_load_and_detect_by_line_length() {
        let library = Library::load(None);
        let names: Vec<&str> = library
            .layouts
            .iter()
            .map(|(l, _)| l.name.as_str())
            .collect();
        assert_eq!(names, ["cnab240", "cnab400", "cnab444"]);
        assert!(library.problems.is_empty());

        let header = format!("0{:<399}", "1REMESSA01COBRANCA");
        let trailer = format!("9{:<399}", "");
        let file = format!("{header}\n{trailer}\n");
        assert_eq!(library.detect(&file).unwrap().name, "cnab400");
        assert!(library.detect("a,b\n1,2\n").is_none());
        assert!(library.detect(&format!("{trailer}\n{trailer}\n")).is_some());
        assert!(library.detect(&format!("x{:<399}\n", "")).is_none());
        assert!(library.find("cnab444").is_ok());
        assert!(library.find("nope").is_err());
    }

    #[test]
    fn user_layouts_come_first_and_the_most_specific_wins() {
        let directory = std::env::temp_dir().join(format!("vcat-layouts-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let specific = LAYOUT.replace(
            "name = \"tiny\"",
            "name = \"acme\"\ndetect = [{ start = 10, value = \"ACME\" }]",
        );
        std::fs::write(directory.join("a_tiny.toml"), LAYOUT).unwrap();
        std::fs::write(directory.join("b_acme.toml"), specific).unwrap();
        std::fs::write(directory.join("c_broken.toml"), "name = 1").unwrap();
        let library = Library::load(Some(&directory));
        std::fs::remove_dir_all(&directory).unwrap();

        assert_eq!(library.layouts.len(), 5);
        assert_eq!(library.problems.len(), 1);
        assert_eq!(library.detect(GOOD).unwrap().name, "acme");
        let other = GOOD.replace("ACME", "OTHR");
        assert_eq!(library.detect(&other).unwrap().name, "tiny");
    }

    #[test]
    fn tied_layouts_are_settled_by_the_fewest_issues() {
        let directory = std::env::temp_dir().join(format!("vcat-ties-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let strict = LAYOUT
            .replace("name = \"tiny\"", "name = \"strict\"")
            .replace("values = [\"A\", \"B\"]", "values = [\"Z\"]");
        std::fs::write(directory.join("a_strict.toml"), strict).unwrap();
        std::fs::write(directory.join("b_tiny.toml"), LAYOUT).unwrap();
        let library = Library::load(Some(&directory));
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(library.detect(GOOD).unwrap().name, "tiny");
    }

    #[test]
    fn cnab240_checks_batches_and_totals() {
        let line = |head: &str| format!("{head:<240}");
        let file = [
            line("23700000"),
            line("23700011R01"),
            line("2370001300001P"),
            line("2370001300002Q"),
            line("23700015         000004"),
            line("23799999         000001000006"),
        ]
        .join("\r\n");
        let library = Library::load(None);
        let layout = library.detect(&file).unwrap();
        assert_eq!(layout.name, "cnab240");
        let document = read_fixed("x.rem", &file, layout);
        assert_eq!(
            document.notice,
            None,
            "{:?}",
            document.sets.last().map(|s| cells(s, 0).join("|"))
        );

        let wrong = file
            .replace("000001000006", "000002000009")
            .replace("300002Q", "300007Q");
        let document = read_fixed("x.rem", &wrong, layout);
        let issues = set(&document, "issues");
        let problems: Vec<&str> = issues.rows.iter().map(|row| row.cell(3)).collect();
        assert_eq!(
            problems,
            [
                "sequence is 00007, expected 2",
                "declares 000002, the file's count is 1",
                "declares 000009, the file's count is 6",
            ]
        );
    }
}
