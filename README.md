# vcat

Terminal viewer for CSV, JSON, spreadsheets and Parquet: rainbow columns, per-column filters, record view, column profile and a foldable JSON tree.

```bash
cargo install --path .

vcat file.csv
vcat file.txt -d tab
vcat file.json
vcat file.jsonl
vcat file.xlsx
vcat file.parquet
cat file.csv | vcat
vcat file.csv > filtered.csv
```

The delimiter (`,` `;` tab `|`) is detected. Files that are not UTF-8 are read as Windows-1252.

Number columns are read as `1.234,56` or `1,234.56`; the format is detected per column from its values, and `t` switches it. A column with only ambiguous values such as `1.000` is read as `1.234,56` (one thousand). Dates are `2026-12-10` or `10/12/2026`.

When standard output is piped, the interface draws on the terminal and the visible rows and columns are printed on quit.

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

`--print` writes the result without opening the interface.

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
5. Fixed-width engine with TOML layouts loaded from `~/.config/vcat/layouts/`, CNAB validation
