use std::borrow::Cow;
use std::io::Cursor;

use anyhow::{Context, Result};
use calamine::{Data, Reader};
use parquet::file::reader::{FileReader, SerializedFileReader};
use serde_json::Value;

use crate::document::{Column, Document, Origin, RecordSet, Row};
use crate::mask::mask;
use crate::tree::Tree;
use crate::value::{Decimal, Kind, infer_kind};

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
    if matches!(extension, "parquet" | "pq") || bytes.starts_with(b"PAR1") {
        return read_parquet(name, bytes).with_context(|| format!("failed to parse {name}"));
    }
    if matches!(extension, "xlsx" | "xlsm" | "xlsb" | "xls" | "ods")
        || bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"\xD0\xCF\x11\xE0")
    {
        return read_workbook(name, bytes, options)
            .with_context(|| format!("failed to parse {name}"));
    }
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

fn read_parquet(name: &str, bytes: &[u8]) -> Result<Document> {
    let reader = SerializedFileReader::new(bytes::Bytes::copy_from_slice(bytes))?;
    let mut values = Vec::new();
    for row in reader.get_row_iter(None)? {
        values.push(row?.to_json_value());
    }
    let mut set = if values.is_empty() {
        let schema = reader.metadata().file_metadata().schema_descr();
        let columns = schema
            .columns()
            .iter()
            .map(|column| Column {
                name: column.path().string(),
                kind: Kind::Text,
            })
            .collect();
        RecordSet {
            name: String::new(),
            columns,
            rows: Vec::new(),
            delimiter: b',',
            marks: Vec::new(),
        }
    } else {
        Tree::new(Value::Array(values), None).record_set(0)
    };
    set.name = "data".to_string();
    Ok(Document {
        name: name.to_string(),
        sets: vec![set],
        tree: None,
    })
}

fn read_workbook(name: &str, bytes: &[u8], options: &ReadOptions) -> Result<Document> {
    let mut workbook = calamine::open_workbook_auto_from_rs(Cursor::new(bytes))?;
    let mut sets = Vec::new();
    for (sheet, range) in workbook.worksheets() {
        let Some((first_row, _)) = range.start() else {
            continue;
        };
        let mut header: Option<Vec<String>> = None;
        let mut rows = Vec::new();
        let mut numeric = vec![true; range.width()];
        for (position, cells) in range.rows().enumerate() {
            let texts: Vec<String> = cells.iter().map(workbook_cell_text).collect();
            if options.has_header && header.is_none() {
                header = Some(texts);
                continue;
            }
            for (index, cell) in cells.iter().enumerate() {
                if !matches!(cell, Data::Int(_) | Data::Float(_) | Data::Empty) {
                    numeric[index] = false;
                }
            }
            let origin = Origin {
                line: first_row as u64 + position as u64 + 1,
                byte_start: 0,
                byte_end: 0,
            };
            rows.push(Row::new(texts.iter().map(String::as_str), origin));
        }
        let header = header.unwrap_or_default();
        let names = (0..range.width())
            .map(|index| column_name(header.get(index), index))
            .collect();
        sets.push(RecordSet {
            name: sheet,
            columns: infer_columns(names, &numeric, &rows),
            rows,
            delimiter: b',',
            marks: Vec::new(),
        });
    }
    anyhow::ensure!(!sets.is_empty(), "the workbook has no sheet with data");
    Ok(Document {
        name: name.to_string(),
        sets,
        tree: None,
    })
}

fn workbook_cell_text(cell: &Data) -> String {
    match cell {
        Data::Float(number) if number.fract() == 0.0 && number.abs() < 1e15 => {
            (*number as i64).to_string()
        }
        Data::DateTime(moment) if moment.is_datetime() => {
            let (year, month, day, hour, minute, second, _) = moment.to_ymd_hms_milli();
            if (hour, minute, second) == (0, 0, 0) {
                format!("{year:04}-{month:02}-{day:02}")
            } else {
                format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
            }
        }
        Data::DateTime(duration) => duration.as_f64().to_string(),
        other => other.to_string(),
    }
}

fn column_name(header: Option<&String>, index: usize) -> String {
    header
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("column_{}", index + 1))
}

pub fn infer_columns(names: Vec<String>, numeric: &[bool], rows: &[Row]) -> Vec<Column> {
    names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let has_value = rows.iter().any(|row| !row.cell(index).is_empty());
            let kind = if numeric.get(index) == Some(&true) && has_value {
                Kind::Number(Decimal::Dot)
            } else {
                infer_kind(
                    rows.iter()
                        .take(KIND_SAMPLE_ROWS)
                        .map(|row| row.cell(index)),
                )
            };
            Column { name, kind }
        })
        .collect()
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
    let names = (0..width)
        .map(|index| column_name(header.get(index), index))
        .collect();
    let columns = infer_columns(names, &[], &rows);

    Ok(Document {
        name: name.to_string(),
        sets: vec![RecordSet {
            name: "data".to_string(),
            columns,
            rows,
            delimiter,
            marks: Vec::new(),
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
    masked: &[bool],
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
        writer.write_record(columns.iter().map(|&index| {
            let cell = row.cell(index);
            if masked.get(index) == Some(&true) {
                Cow::Owned(mask(cell))
            } else {
                Cow::Borrowed(cell)
            }
            .into_owned()
        }))?;
    }
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn workbook_sheets_become_record_sets() {
        let bytes = include_bytes!("../tests/fixtures/sample.xlsx");
        for name in ["sample.xlsx", "stdin"] {
            let document = read_document(name, bytes, &AUTO).unwrap();
            let names: Vec<&str> = document.sets.iter().map(|set| set.name.as_str()).collect();
            assert_eq!(names, ["orders", "notes"]);
            let orders = &document.sets[0];
            assert_eq!(orders.columns[2].name, "amount");
            assert_eq!(orders.columns[0].kind, Kind::Number(Decimal::Dot));
            assert_eq!(orders.columns[2].kind, Kind::Number(Decimal::Dot));
            assert_eq!(orders.columns[3].kind, Kind::Date);
            assert_eq!(orders.rows[0].cell(2), "1500.5");
            assert_eq!(orders.rows[0].cell(3), "2026-12-10");
            assert_eq!(orders.rows[0].cell(4), "true");
            assert_eq!(orders.rows[1].cell(1), "João");
            assert_eq!(orders.rows[1].cell(2), "20");
            assert_eq!(orders.rows[1].cell(3), "2026-12-11 08:30:00");
            assert_eq!(orders.rows[2].cell(1), "");
            assert_eq!(orders.rows[2].origin.line, 4);
            assert_eq!(document.sets[1].rows[0].cell(0), "007");
            assert_eq!(document.sets[1].columns[0].kind, Kind::Text);
        }
    }

    #[test]
    fn parquet_rows_become_a_table_with_path_columns() {
        let bytes = include_bytes!("../tests/fixtures/sample.parquet");
        for name in ["sample.parquet", "stdin"] {
            let document = read_document(name, bytes, &AUTO).unwrap();
            assert!(document.tree.is_none());
            let set = &document.sets[0];
            let names: Vec<&str> = set
                .columns
                .iter()
                .map(|column| column.name.as_str())
                .collect();
            assert_eq!(
                names,
                [
                    "id",
                    "customer.name",
                    "customer.city",
                    "amount",
                    "tags",
                    "due"
                ]
            );
            assert_eq!(set.rows.len(), 3);
            assert_eq!(set.rows[0].cell(1), "Ana");
            assert_eq!(set.rows[0].cell(3), "1500.5");
            assert_eq!(set.rows[0].cell(4), r#"["a","b"]"#);
            assert_eq!(set.rows[0].cell(5), "2026-12-10");
            assert_eq!(set.rows[2].cell(1), "");
            assert_eq!(set.columns[3].kind, Kind::Number(Decimal::Dot));
            assert_eq!(set.columns[5].kind, Kind::Date);
        }
    }

    #[test]
    fn empty_parquet_keeps_the_schema_columns() {
        let bytes = include_bytes!("../tests/fixtures/empty.parquet");
        let document = read_document("empty.parquet", bytes, &AUTO).unwrap();
        let set = &document.sets[0];
        assert_eq!(set.columns.len(), 2);
        assert_eq!(set.columns[1].name, "name");
        assert!(set.rows.is_empty());
    }

    #[test]
    fn writes_selected_rows_with_source_delimiter() {
        let document = read_delimited("x.csv", b"a;b\n1;x y\n2;\"p;q\"\n", &AUTO).unwrap();
        let set = &document.sets[0];
        let mut output = Vec::new();
        write_delimited(&mut output, set, &[1, 0], &[], set.rows.iter().skip(1)).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "b;a\n\"p;q\";2\n");
    }
}
