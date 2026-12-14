use crate::app::Screen;

pub struct Section {
    pub title: &'static str,
    pub entries: &'static [(&'static str, &'static str)],
}

pub const GRID: &[Section] = &[
    Section {
        title: "Move",
        entries: &[
            ("h j k l, arrows", "move"),
            ("g G, Home End", "first / last row"),
            ("0 $", "first / last column"),
            ("PgUp PgDn, Ctrl-u Ctrl-d", "page / half page"),
            ("c", "jump to a column by typing part of its name"),
            ("Enter", "record view: one field per line"),
            ("Tab", "next record set: sheet, CNAB record, issues"),
            ("v, Esc", "JSON: back to the tree"),
        ],
    },
    Section {
        title: "Columns",
        entries: &[
            ("H L", "move the column left / right"),
            ("-", "hide the column"),
            ("+", "show every column, in file order"),
            ("f", "freeze the columns up to the cursor; again to release"),
            ("t", "type: number 1.234,56, number 1,234.56, date, text"),
            (
                "",
                "The type decides how the column sorts and how > and < compare.",
            ),
        ],
    },
    Section {
        title: "Filter the column under the cursor",
        entries: &[
            ("/", "type a filter expression"),
            ("=", "keep the rows with the value of this cell"),
            ("!", "exclude the rows with the value of this cell"),
            ("u", "undo the last filter"),
            ("U", "clear every filter"),
            ("", "Filters stack; the status bar lists them in order."),
        ],
    },
    Section {
        title: "Filter expressions, after /",
        entries: &[
            ("silva", "contains the text, ignoring case"),
            ("=PAID  !=PAID", "equals / differs from the value"),
            ("=  !=", "is empty / is not empty"),
            (">1000  >=  <  <=", "compares as number, date or text"),
            ("~^\\d{3}$", "matches the regex"),
        ],
    },
    Section {
        title: "Sort and profile",
        entries: &[
            ("s", "sort by the column: ascending, descending, off"),
            ("p", "profile: the values of the column and their counts"),
            (
                "",
                "In the profile, Enter or = keeps the value and ! excludes it.",
            ),
        ],
    },
    Section {
        title: "Edit",
        entries: &[
            ("e", "edit the cell"),
            ("D", "delete the row"),
            ("z", "undo the last change"),
            ("J", "journal: every pending change against the file"),
            (
                "S",
                "save to the file; only the changed lines are rewritten",
            ),
            (
                "",
                "In the journal, Enter goes to the change, x reverts it, w writes it.",
            ),
            ("", "Nothing touches the file until S."),
            ("", "S works for delimited files opened from a path."),
            (
                "",
                "Other formats are edited in memory and written as CSV with w.",
            ),
        ],
    },
    Section {
        title: "Mask personal data",
        entries: &[
            ("m", "mask the column; again to show it"),
            ("M", "mask every column that looks personal"),
            ("", "The mask reaches the screen, w and the pipe."),
            ("", "Filters compare the real values."),
        ],
    },
    Section {
        title: "Output",
        entries: &[
            ("w", "write the visible rows and columns to a CSV file"),
            ("q", "quit"),
            ("?", "this help"),
            (
                "",
                "When standard output is piped, q prints the visible rows.",
            ),
        ],
    },
];

pub const TREE: &[Section] = &[
    Section {
        title: "Move",
        entries: &[
            ("j k, arrows", "move"),
            ("g G, Home End", "first / last node"),
            ("PgUp PgDn, Ctrl-u Ctrl-d", "page / half page"),
            ("l", "open the node, then step into it"),
            ("h", "close the node, then go to its parent"),
            ("e E", "open all under the cursor / close all"),
        ],
    },
    Section {
        title: "Look inside",
        entries: &[
            ("Enter", "list of objects: open as a table"),
            ("v", "back to the open table"),
            ("/", "keep the nodes whose key or value contains the text"),
            ("u, Esc", "clear the search"),
            (
                "",
                "On another node, Enter opens it or shows the whole value.",
            ),
        ],
    },
    Section {
        title: "Output",
        entries: &[
            ("y", "copy the jq path, such as .orders[0].customer.name"),
            ("Y", "copy the value"),
            ("w", "write the node under the cursor as JSON to a file"),
            ("q", "quit"),
            ("?", "this help"),
            (
                "",
                "When standard output is piped, q prints the node under the cursor.",
            ),
        ],
    },
];

pub const COMMAND_LINE: &[Section] = &[
    Section {
        title: "Open",
        entries: &[
            ("vcat file.csv", "the delimiter (, ; tab |) is detected"),
            ("vcat file.txt -d tab", "choose the delimiter"),
            ("vcat file.csv --no-header", "the first line is data"),
            ("vcat file.json", "also .jsonl and .ndjson"),
            ("vcat file.xlsx", "also .xlsm .xlsb .xls .ods"),
            ("vcat file.parquet", ""),
            ("vcat file.rem", "fixed-width, such as CNAB"),
            ("cat file.csv | vcat", "standard input"),
            (
                "vcat file.xlsx --set Sales",
                "a sheet or record, by name or position",
            ),
        ],
    },
    Section {
        title: "Write the result",
        entries: &[
            ("vcat file.csv > out.csv", "prints the visible rows on quit"),
            ("vcat file.xlsx --print > out.csv", "no interface"),
            ("", "A table is always written as CSV."),
        ],
    },
    Section {
        title: "Compare two files",
        entries: &[
            ("vcat old.csv --diff new.xlsx --key id", ""),
            ("vcat old.csv --diff new.csv --key bank,account", ""),
            (
                "",
                "Rows are paired by key (the first column when omitted), columns by name.",
            ),
            (
                "",
                "The change column says added, removed, changed or same.",
            ),
            ("", "A changed cell shows old → new."),
            (
                "",
                "It opens with the unchanged rows filtered out; u brings them back.",
            ),
        ],
    },
    Section {
        title: "Mask personal data",
        entries: &[
            ("vcat file.csv --mask auto", "columns that look personal"),
            ("vcat file.csv --mask cpf,email", "the named columns"),
            (
                "vcat file.csv --mask auto --print > out.csv",
                "a shareable copy",
            ),
        ],
    },
    Section {
        title: "Apply a journal again",
        entries: &[
            ("vcat file.csv --apply journal.csv", "review, then S"),
            ("vcat file.csv --apply journal.csv --print > out.csv", ""),
        ],
    },
    Section {
        title: "Fixed-width and CNAB",
        entries: &[
            (
                "vcat file.rem --layout NAME",
                "choose the layout by name or path",
            ),
            (
                "vcat file.rem --check",
                "print the issues; exit 1 when there are any",
            ),
            (
                "vcat --list-layouts",
                "the layouts and where each comes from",
            ),
            ("", "Your layouts go in ~/.config/vcat/layouts/*.toml."),
        ],
    },
];

impl Section {
    pub fn lines(&self) -> impl Iterator<Item = (String, &'static str)> {
        let width = self
            .entries
            .iter()
            .map(|(keys, _)| keys.chars().count())
            .max()
            .unwrap_or(0);
        self.entries.iter().map(move |(keys, action)| {
            if keys.is_empty() {
                (String::new(), *action)
            } else {
                (format!("{keys:width$}  "), *action)
            }
        })
    }
}

pub fn in_app(screen: Screen) -> impl Iterator<Item = &'static Section> {
    let keys = match screen {
        Screen::Grid => GRID,
        Screen::Tree => TREE,
    };
    keys.iter().chain(COMMAND_LINE)
}

pub fn text() -> String {
    let chapters = [
        ("COMMAND LINE", COMMAND_LINE),
        ("TABLE KEYS", GRID),
        ("JSON TREE KEYS", TREE),
    ];
    let mut text = String::new();
    for (chapter, sections) in chapters {
        text.push_str(&format!("{chapter}\n\n"));
        for section in sections {
            text.push_str(&format!("  {}\n", section.title));
            for (keys, action) in section.lines() {
                let line = format!("    {keys}{action}");
                text.push_str(line.trim_end());
                text.push('\n');
            }
            text.push('\n');
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_has_every_chapter_with_keys_aligned_per_section() {
        let text = text();
        assert!(text.starts_with("COMMAND LINE\n\n  Open\n"));
        assert!(text.contains("\nTABLE KEYS\n"));
        assert!(text.contains("\nJSON TREE KEYS\n"));
        assert!(text.contains("\n    S  save to the file; only the changed lines are rewritten\n"));
        assert!(text.contains("\n    Nothing touches the file until S.\n"));
        assert!(text.contains("\n    vcat file.parquet\n"));
        assert!(text.lines().all(|line| line.chars().count() <= 78));
    }

    #[test]
    fn in_app_help_starts_with_the_keys_of_the_screen() {
        assert_eq!(in_app(Screen::Grid).next().unwrap().title, "Move");
        assert!(in_app(Screen::Tree).any(|section| section.title == "Look inside"));
        assert!(in_app(Screen::Tree).any(|section| section.title == "Compare two files"));
    }
}
