# vcat

Terminal viewer for CSV, JSON, spreadsheets, Parquet and fixed-width files such as CNAB: rainbow columns, per-column filters, record view, column profile and a foldable JSON tree.

```bash
cargo install --path .

vcat file.csv
vcat file.txt -d tab
vcat file.json
vcat file.jsonl
vcat file.xlsx
vcat file.parquet
vcat remessa.rem
cat file.csv | vcat
vcat file.csv > filtered.csv
```

The delimiter (`,` `;` tab `|`) is detected. Files that are not UTF-8 are read as Windows-1252.

Number columns are read as `1.234,56` or `1,234.56`; the format is detected per column from its values, and `t` switches it. A column with only ambiguous values such as `1.000` is read as `1.234,56` (one thousand). Dates are `2026-12-10` or `10/12/2026`.

When standard output is piped, the interface draws on the terminal and the visible rows and columns are printed on quit.

## Fixed-width files and CNAB

A fixed-width file is read with a layout: a TOML file that says where each field of each kind of line is. Every kind of line becomes a record set (`Tab` goes to the next one), with amounts and dates converted, and what the layout cannot accept goes to an `issues` table.

```bash
vcat remessa.rem                      # the layout is detected
vcat remessa.rem --layout cnab444     # or chosen by name or by path
vcat remessa.rem --check              # prints the issues, exits with 1 when there are any
vcat --list-layouts
vcat old.rem --diff new.rem --set detail --key sequence
```

Three layouts are built in: `cnab240`, `cnab400` and `cnab444`. They cover only the structure that is the same for every bank (record type, batch control, sequence, trailer counts) and leave the bank-specific positions in one `content` field. Layouts with every field go in `~/.config/vcat/layouts/*.toml`; they are loaded before the built-in ones and are never part of this repository.

A layout is detected when every line has its `line_length` and the first line is one of its records. Between layouts that fit, yours win over the built-in ones, then the one with more `detect` rules, then the one that reports fewer issues.

```toml
name = "acme400"
description = "ACME collection file"
line_length = 400
detect = [{ start = 77, value = "999" }]      # optional: tested on the first line

[[record]]
name = "header"
match = [{ start = 1, value = "0" }]          # a record without match takes the remaining lines
field = [
    { name = "record_type", start = 1, length = 1 },
    { name = "bank", start = 77, end = 79, kind = "number", required = true },
    { name = "generation_date", start = 95, end = 100, kind = "date", format = "DDMMYY" },
    { name = "sequence", start = 395, end = 400, kind = "number" },
]

[[record]]
name = "detail"
match = [{ start = 1, value = "1" }]
field = [
    { name = "kind", start = 2, length = 1, values = ["A", "B"] },
    { name = "amount", start = 127, end = 139, kind = "number", decimals = 2 },
    { name = "sequence", start = 395, end = 400, kind = "number" },
]

[[record]]
name = "trailer"
match = [{ start = 1, value = "9" }]
field = [
    { name = "detail_count", start = 2, end = 7, kind = "number" },
    { name = "total", start = 8, end = 20, kind = "number", decimals = 2 },
    { name = "sequence", start = 395, end = 400, kind = "number" },
]

[[check]]
type = "sequence"             # the field counts the lines: 1, 2, 3...
field = "sequence"

[[check]]
type = "count"                # the field holds how many lines of these records exist
record = "trailer"
field = "detail_count"
of = ["detail"]

[[check]]
type = "sum"                  # the field holds the sum of a field of these records
record = "trailer"
field = "total"
of = ["detail"]
value = "amount"
```

Positions count from 1. A field takes `length` or `end`; `kind` is `text` (default), `number` (digits only; `decimals` places the decimal point) or `date` (`DDMMYYYY`, `DDMMYY`, `YYYYMMDD`, `YYMMDD`; zeros mean no date). `required` rejects a blank field and `values` lists what is accepted. A `sequence` check takes `of` to count only some records and `reset_on` to restart at a record; `count` and `sum` take `group_by` to compare only the lines with the same value in that field, such as a batch number.

Fixed-width files are read-only.

## Editing

| Key | Action |
| --- | --- |
| `e` | edit the cell under the cursor |
| `D` | delete the row |
| `z` | undo the last change |
| `J` | journal: every pending change against the file (`Enter` goes to it, `x` reverts it, `w` writes the journal) |
| `S` | save the changes to the file |

Nothing touches the file until `S`. The journal compares the table in memory with the file, so editing a cell twice is one entry and editing it back is none. Edited cells are underlined and the status bar counts the unsaved changes; `q` asks twice before discarding them.

`S` works for delimited files opened from a path. It rewrites only the changed lines: every other byte stays as it was, including quoting, line endings, the encoding (UTF-8 or Windows-1252) and the BOM. It refuses to save when the file changed on disk after it was opened. Other formats are edited in memory and written out as CSV with `w`.

A journal written with `w` is a CSV (`action,line,column,before,after`) that can be applied to the same file again:

```bash
vcat data.csv --apply journal.csv              # review, then S
vcat data.csv --apply journal.csv --print > fixed.csv
```

It stops when a cell no longer holds the `before` value.

## Diff by key

```bash
vcat old.csv --diff new.xlsx --key id
vcat old.csv --diff new.csv --key bank,account --print > changes.csv
```

Rows of the two files are paired by the key columns (the first column when `--key` is omitted) and columns are paired by name, so the files can have different formats and column orders. The result is one table with a `change` column: `added`, `removed`, `changed` or `same`. A changed cell shows `old → new`. Numbers written differently (`1.000,50` and `1000.5`) count as the same value.

It opens with the unchanged rows filtered out; `u` brings them back. When a file has several record sets, the first one is compared.

## Masking personal data

`m` masks the column under the cursor and `M` masks every column that looks personal, by its name (`cpf`, `email`, `name`, `phone`, ...) or by its values (valid CPF/CNPJ numbers, e-mail addresses). A masked value keeps its shape and its last two characters: `***.***.***-25`.

The mask reaches everything that leaves the program: the screen, `w` and the pipe. Filters still compare the real values.

```bash
vcat customers.csv --mask auto --print > shareable.csv
vcat customers.csv --mask cpf,email
```

`--print` writes the result without opening the interface, and `--set` picks the record set (a sheet or a CNAB record) by name or position.

## Spreadsheets and Parquet

`.xlsx`, `.xlsm`, `.xlsb`, `.xls` and `.ods` open read-only, one record set per sheet with data; `Tab` goes to the next sheet. Formulas show their cached result.

`.parquet` opens as one table. Nested groups become path columns and lists stay as JSON text, as in JSON.

Both are written as CSV.

## JSON

`.json`, `.jsonl` and `.ndjson` files are read as JSON; other input is read as JSON when it parses as such.

- A list of objects (and every JSON Lines file) opens in the grid. Nested objects become path columns (`customer.name`); nested lists stay as JSON text in the cell, and the record view formats them.
- Anything else opens in the tree. `Enter` on a list of objects opens it as a table, and `v` or `Esc` goes back to the tree.
- A table made from JSON is written as CSV. In the tree, `w` and the pipe write the node under the cursor as JSON.

| Tree key | Action |
| --- | --- |
| `j k`, arrows, `g` `G`, `PgUp` `PgDn` | move |
| `l` | open the node, then step into it |
| `h` | close the node, then go to its parent |
| `e` `E` | open everything under the cursor / close everything |
| `Enter` | list of objects: open as table; other node: open or show the whole value |
| `v` | back to the open table |
| `/` | keep the nodes whose key or value contains the text, with their parents |
| `u`, `Esc` | clear the search |
| `y` `Y` | copy the jq path (`.orders[0].customer.name`) / the value, through the terminal (OSC 52) |
| `w` | write the node under the cursor as JSON to a file |

## Keys

Inside vcat, `?` shows every key, the filter expressions and the command line examples, and the bottom line always lists the keys of the current view. `vcat --manual` prints the same manual.

| Key | Action |
| --- | --- |
| `h j k l`, arrows | move |
| `g` `G` | first / last row |
| `0` `$` | first / last column |
| `c` | jump to a column by name (fuzzy); a hidden column comes back |
| `H` `L` | move the column left / right |
| `-` `+` | hide the column / show all in file order |
| `f` | freeze columns up to the cursor; again to release |
| `t` | column type: number `1.234,56`, number `1,234.56`, date, text |
| `PgUp` `PgDn`, `Ctrl-u` `Ctrl-d` | page / half page |
| `Enter` | record view: one field per line (`j k` field, `h l` row) |
| `/` | filter the column under the cursor |
| `=` `!` | keep / exclude rows with the cell value |
| `u` `U` | undo last filter / clear filters |
| `s` | sort the column: ascending, descending, off |
| `p` | column profile; `Enter` filters by the selected value |
| `m` `M` | mask the column / mask every column that looks personal |
| `w` | write the visible rows and columns to a file |
| `?` | help |
| `q` | quit |

## Filter expressions

| Expression | Keeps rows where the cell |
| --- | --- |
| `silva` | contains the text, ignoring case |
| `=PAID` / `!=PAID` | equals / differs from the value |
| `=` / `!=` | is empty / is not empty |
| `>1000` `>=` `<` `<=` | compares as number, date or text |
| `~^\d{3}$` | matches the regex |

Filters stack; the status bar lists them in order.

## Roadmap

1. Grid, CSV/TSV, record view, column filter, column profile, pipe mode (done)
2. JSON and JSON Lines with the tree view, XLSX (read-only), Parquet (done)
3. Diff by key, PII mask (done)
4. Editing with a change journal (done)
5. Fixed-width engine with TOML layouts loaded from `~/.config/vcat/layouts/`, CNAB validation (done)
