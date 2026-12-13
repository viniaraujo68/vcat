use std::borrow::Cow;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::document::{Column, Document, Origin, RecordSet, Row};
use crate::tree::Tree;
use crate::value::infer_kind;

const DELIMITER_CANDIDATES: [u8; 4] = [b',', b';', b'\t', b'|'];
const SNIFF_LINES: usize = 50;
pub const KIND_SAMPLE_ROWS: usize = 5000;

pub struct ReadOptions {
    pub delimiter: Option<u8>,
    pub has_header: bool,
}

pub fn read_document(name: &str, bytes: &[u8], options: &ReadOptions) -> Result<Document> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    let extension = extension.as_deref().unwrap_or("");
    let lines_first = matches!(extension, "jsonl" | "ndjson");
    if lines_first || extension == "json" {
        let (value, lines) = parse_json(&decode(bytes), lines_first)
            .with_context(|| format!("failed to parse {name}"))?;
        return Ok(json_document(name, value, lines));
    }
    if options.delimiter.is_none() {
        let text = decode(bytes);
        if text.trim_start().starts_with(['{', '['])
            && let Ok((value, lines)) = parse_json(&text, false)
        {
            return Ok(json_document(name, value, lines));
        }
    }
    read_delimited(name, bytes, options)
}

fn json_document(name: &str, value: Value, lines: Option<Vec<u64>>) -> Document {
    let tree = Tree::new(value, lines);
    let sets = if tree.is_table(0) {
        vec![tree.record_set(0)]
    } else {
        Vec::new()
    };
    Document {
        name: name.to_string(),
        sets,
        tree: Some(tree),
    }
}

fn parse_json(text: &str, lines_first: bool) -> Result<(Value, Option<Vec<u64>>)> {
    if lines_first && let Some(parsed) = parse_json_lines(text) {
        return Ok(parsed);
    }
    match serde_json::from_str::<Value>(text) {
        Ok(value) => Ok((value, None)),
        Err(error) => parse_json_lines(text).ok_or_else(|| error.into()),
    }
}

fn parse_json_lines(text: &str) -> Option<(Value, Option<Vec<u64>>)> {
    let mut values = Vec::new();
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        values.push(serde_json::from_str::<Value>(line).ok()?);
        lines.push(index as u64 + 1);
    }
    (!values.is_empty()).then(|| (Value::Array(values), Some(lines)))
}

pub fn read_delimited(name: &str, bytes: &[u8], options: &ReadOptions) -> Result<Document> {
    let text = decode(bytes);
    let delimiter = options.delimiter.unwrap_or_else(|| sniff_delimiter(&text));

    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut header: Option<Vec<String>> = None;
    let mut rows: Vec<Row> = Vec::new();
    let mut record = csv::StringRecord::new();
    let mut width = 0usize;

    loop {
        let more = reader
            .read_record(&mut record)
            .with_context(|| format!("failed to parse {name}"))?;
        if !more {
            break;
        }
        width = width.max(record.len());
        if options.has_header && header.is_none() {
            header = Some(record.iter().map(str::to_string).collect());
            continue;
        }
        let position = record.position().expect("parsed record has a position");
        let origin = Origin {
            line: position.line(),
            byte_start: position.byte(),
            byte_end: reader.position().byte(),
        };
        rows.push(Row::new(record.iter(), origin));
    }

    let header = header.unwrap_or_default();
    let columns = (0..width)
        .map(|index| {
            let name = header
                .get(index)
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("column_{}", index + 1));
            let kind = infer_kind(
                rows.iter()
                    .take(KIND_SAMPLE_ROWS)
                    .map(|row| row.cell(index)),
            );
            Column { name, kind }
        })
        .collect();

    Ok(Document {
        name: name.to_string(),
        sets: vec![RecordSet {
            name: "data".to_string(),
            columns,
            rows,
            delimiter,
        }],
        tree: None,
    })
}

fn decode(bytes: &[u8]) -> Cow<'_, str> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0,
    }
}

fn sniff_delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(SNIFF_LINES)
        .collect();

    let mut best = (b',', 0usize);
    for candidate in DELIMITER_CANDIDATES {
        let counts: Vec<usize> = lines
            .iter()
            .map(|line| count_unquoted(line, candidate))
            .collect();
        let Some(&first) = counts.first() else {
            continue;
        };
        let consistent = counts.iter().filter(|&&count| count == first).count();
        let score = if first == 0 { 0 } else { first * consistent };
        if score > best.1 {
            best = (candidate, score);
        }
    }
    best.0
}

fn count_unquoted(line: &str, delimiter: u8) -> usize {
    let mut quoted = false;
    let mut count = 0;
    for byte in line.bytes() {
        if byte == b'"' {
            quoted = !quoted;
        } else if byte == delimiter && !quoted {
            count += 1;
        }
    }
    count
}

pub fn write_delimited<'a>(
    output: impl std::io::Write,
    set: &'a RecordSet,
    columns: &[usize],
    rows: impl Iterator<Item = &'a Row>,
) -> Result<()> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(set.delimiter)
        .from_writer(output);
    writer.write_record(
        columns
            .iter()
            .map(|&index| set.columns[index].name.as_str()),
    )?;
    for row in rows {
        writer.write_record(columns.iter().map(|&index| row.cell(index)))?;
    }
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Decimal, Kind};

    const AUTO: ReadOptions = ReadOptions {
        delimiter: None,
        has_header: true,
    };

    #[test]
    fn reads_semicolon_file_with_brazilian_numbers() {
        let document = read_delimited(
            "x.csv",
            b"name;amount;due\nAna;1.234,56;10/12/2026\nBia;7,00;11/12/2026\n",
            &AUTO,
        )
        .unwrap();
        let set = &document.sets[0];
        assert_eq!(set.delimiter, b';');
        assert_eq!(set.columns.len(), 3);
        assert_eq!(set.columns[1].name, "amount");
        assert_eq!(set.columns[1].kind, Kind::Number(Decimal::Comma));
        assert_eq!(set.columns[2].kind, Kind::Date);
        assert_eq!(set.rows.len(), 2);
        assert_eq!(set.rows[1].cell(0), "Bia");
        assert_eq!(set.rows[0].origin.line, 2);
    }

    #[test]
    fn ignores_delimiters_inside_quotes_when_sniffing() {
        let document =
            read_delimited("x.csv", b"a,b\n\"x;y;z;w\",1\n\"p;q;r;s\",2\n", &AUTO).unwrap();
        assert_eq!(document.sets[0].delimiter, b',');
        assert_eq!(document.sets[0].rows[0].cell(0), "x;y;z;w");
    }

    #[test]
    fn decodes_latin1_and_strips_bom() {
        let latin1 = read_delimited("x.csv", b"nome\nJo\xE3o\n", &AUTO).unwrap();
        assert_eq!(latin1.sets[0].rows[0].cell(0), "João");

        let bom = read_delimited("x.csv", b"\xEF\xBB\xBFid,v\n1,2\n", &AUTO).unwrap();
        assert_eq!(bom.sets[0].columns[0].name, "id");
    }

    #[test]
    fn pads_ragged_rows_and_names_missing_headers() {
        let document = read_delimited("x.csv", b"a,b\n1\n1,2,3\n", &AUTO).unwrap();
        let set = &document.sets[0];
        assert_eq!(set.columns.len(), 3);
        assert_eq!(set.columns[2].name, "column_3");
        assert_eq!(set.rows[0].cell(1), "");
    }

    #[test]
    fn reads_without_header() {
        let options = ReadOptions {
            delimiter: None,
            has_header: false,
        };
        let document = read_delimited("x.csv", b"1,2\n3,4\n", &options).unwrap();
        let set = &document.sets[0];
        assert_eq!(set.columns[0].name, "column_1");
        assert_eq!(set.rows.len(), 2);
    }

    #[test]
    fn json_list_of_objects_opens_as_a_table_with_a_tree() {
        let document =
            read_document("x.json", br#"[{"a": 1, "b": "x"}, {"a": 2}]"#, &AUTO).unwrap();
        assert!(document.tree.is_some());
        assert_eq!(document.sets[0].rows.len(), 2);
        assert_eq!(document.sets[0].columns[1].name, "b");
    }

    #[test]
    fn json_object_opens_as_a_tree_only() {
        let document = read_document("x.json", br#"{"rows": [{"a": 1}]}"#, &AUTO).unwrap();
        assert!(document.sets.is_empty());
        assert_eq!(document.tree.unwrap().nodes.len(), 4);
    }

    #[test]
    fn json_lines_keep_the_source_line_of_each_row() {
        let data = b"{\"a\": 1}\n\n{\"a\": 2}\n";
        for name in ["x.jsonl", "x.json", "stdin"] {
            let document = read_document(name, data, &AUTO).unwrap();
            let set = &document.sets[0];
            assert_eq!(set.rows.len(), 2);
            assert_eq!(set.rows[1].origin.line, 3);
        }
    }

    #[test]
    fn single_line_jsonl_is_a_table_and_single_line_json_is_a_tree() {
        let data = br#"{"a": 1}"#;
        assert_eq!(read_document("x.jsonl", data, &AUTO).unwrap().sets.len(), 1);
        assert!(
            read_document("x.json", data, &AUTO)
                .unwrap()
                .sets
                .is_empty()
        );
    }

    #[test]
    fn invalid_json_file_reports_an_error() {
        let error = read_document("x.json", b"{\"a\": ", &AUTO).err().unwrap();
        assert!(format!("{error:#}").starts_with("failed to parse x.json"));
    }

    #[test]
    fn non_json_content_falls_back_to_delimited() {
        let document = read_document("stdin", b"[id],name\n1,Ana\n", &AUTO).unwrap();
        assert!(document.tree.is_none());
        assert_eq!(document.sets[0].columns[0].name, "[id]");

        let csv = read_document("x.csv", b"a,b\n1,2\n", &AUTO).unwrap();
        assert!(csv.tree.is_none());
    }

    #[test]
    fn explicit_delimiter_skips_json_detection() {
        let options = ReadOptions {
            delimiter: Some(b','),
            has_header: true,
        };
        let document = read_document("stdin", b"[1]\n[2]\n", &options).unwrap();
        assert!(document.tree.is_none());
    }

    #[test]
    fn writes_selected_rows_with_source_delimiter() {
        let document = read_delimited("x.csv", b"a;b\n1;x y\n2;\"p;q\"\n", &AUTO).unwrap();
        let set = &document.sets[0];
        let mut output = Vec::new();
        write_delimited(&mut output, set, &[1, 0], set.rows.iter().skip(1)).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "b;a\n\"p;q\";2\n");
    }
}
