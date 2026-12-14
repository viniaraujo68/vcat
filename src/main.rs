mod app;
mod diff;
mod document;
mod filter;
mod journal;
mod layout;
mod manual;
mod mask;
mod profile;
mod reader;
mod tree;
mod ui;
mod value;

use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::app::{App, Screen};
use crate::diff::diff_sets;
use crate::document::Document;
use crate::layout::ISSUES_SET;
use crate::reader::{ReadOptions, read_delimited, read_document, write_delimited};

/// Terminal viewer for tabular files.
#[derive(Parser)]
#[command(
    version,
    after_help = "Inside vcat, ? shows every key. `vcat --manual` prints the whole manual."
)]
struct Arguments {
    /// File to open; reads standard input when omitted or "-"
    path: Option<PathBuf>,

    /// Field delimiter: a single character, "tab" or "\t" (detected when omitted)
    #[arg(short, long)]
    delimiter: Option<String>,

    /// Treat the first line as data instead of column names
    #[arg(long)]
    no_header: bool,

    /// Fixed-width layout: a name from --list-layouts or a path to a TOML file (detected when omitted)
    #[arg(short, long, value_name = "LAYOUT")]
    layout: Option<String>,

    /// List the fixed-width layouts that can be used
    #[arg(long)]
    list_layouts: bool,

    /// Record set to open: a sheet, a CNAB record or "issues", by name or position
    #[arg(long, value_name = "NAME")]
    set: Option<String>,

    /// Print the manual: command line examples, every key and the filter expressions
    #[arg(long)]
    manual: bool,

    /// Validate a fixed-width file: print its issues and exit with 1 when there are any
    #[arg(long, conflicts_with_all = ["diff", "apply", "print"])]
    check: bool,

    /// Compare with this file: rows are paired by key and shown as added, removed or changed
    #[arg(long, value_name = "OTHER")]
    diff: Option<PathBuf>,

    /// Key columns for --diff, separated by commas (default: the first column)
    #[arg(long, value_name = "COLUMNS", requires = "diff")]
    key: Option<String>,

    /// Mask columns: "auto" for the ones that look personal, or names separated by commas
    #[arg(long, value_name = "COLUMNS")]
    mask: Option<String>,

    /// Apply a journal written from the journal view (J, then w) to the file
    #[arg(long, value_name = "JOURNAL", conflicts_with = "diff")]
    apply: Option<PathBuf>,

    /// Write the result to standard output without opening the interface
    #[arg(long)]
    print: bool,
}

fn main() -> Result<()> {
    let arguments = Arguments::parse();
    if arguments.manual {
        print!("{}", manual::text());
        return Ok(());
    }
    if arguments.list_layouts {
        return list_layouts();
    }
    let options = ReadOptions {
        delimiter: arguments
            .delimiter
            .as_deref()
            .map(parse_delimiter)
            .transpose()?,
        has_header: !arguments.no_header,
        layout: arguments.layout.clone(),
    };
    let source_path = arguments
        .path
        .clone()
        .filter(|path| path.as_os_str() != "-");
    let (name, bytes) = read_input(arguments.path)?;
    let mut document = read_document(&name, &bytes, &options)?;
    document.path = source_path;
    drop(bytes);
    if arguments.check {
        return check(&document);
    }
    let chosen_set = arguments
        .set
        .as_deref()
        .map(|name| pick_set(&document, name))
        .transpose()?;
    if let Some(other) = arguments.diff {
        let (other_name, other_bytes) = read_input(Some(other))?;
        let other_document = read_document(&other_name, &other_bytes, &options)?;
        let other_set = arguments
            .set
            .as_deref()
            .map(|name| pick_set(&other_document, name))
            .transpose()?;
        document = diff_documents(
            document,
            chosen_set.unwrap_or(0),
            other_document,
            other_set.unwrap_or(0),
            arguments.key.as_deref(),
        )?;
    }

    let mut app = App::new(document);
    if let Some(index) = chosen_set.filter(|_| app.document.sets.len() > 1) {
        app.select_set(index);
    }
    app.hide_unchanged();
    if let Some(request) = &arguments.mask {
        anyhow::ensure!(app.screen == Screen::Grid, "--mask needs a table");
        app.request_mask(request);
    }
    if let Some(journal) = arguments.apply {
        apply_journal(&mut app, journal)?;
    }
    if arguments.print {
        return app.write_output(io::stdout().lock());
    }
    run(&mut app)?;

    if !io::stdout().is_terminal() {
        app.write_output(io::stdout().lock())?;
    }
    Ok(())
}

fn check(document: &Document) -> Result<()> {
    let Some(layout) = &document.layout else {
        bail!(
            "--check needs a fixed-width file: no layout fits {}",
            document.name
        );
    };
    let Some(issues) = document.sets.iter().find(|set| set.name == ISSUES_SET) else {
        eprintln!("{layout}: no issues");
        return Ok(());
    };
    let columns: Vec<usize> = (0..issues.columns.len()).collect();
    write_delimited(
        io::stdout().lock(),
        issues,
        &columns,
        &[],
        issues.rows.iter(),
    )?;
    eprintln!("{layout}: {} issues", issues.rows.len());
    std::process::exit(1);
}

fn pick_set(document: &Document, name: &str) -> Result<usize> {
    let by_name = document.sets.iter().position(|set| set.name == name);
    let by_position = name
        .parse::<usize>()
        .ok()
        .filter(|position| (1..=document.sets.len()).contains(position))
        .map(|position| position - 1);
    by_name.or(by_position).with_context(|| {
        let names: Vec<&str> = document.sets.iter().map(|set| set.name.as_str()).collect();
        format!(
            "{} has no record set {name}; it has: {}",
            document.name,
            names.join(", ")
        )
    })
}

fn diff_documents(
    left: Document,
    left_set: usize,
    right: Document,
    right_set: usize,
    key: Option<&str>,
) -> Result<Document> {
    let keys: Vec<String> = key
        .map(|key| key.split(',').map(|name| name.trim().to_string()).collect())
        .unwrap_or_default();
    let (Some(left_set), Some(right_set)) = (left.sets.get(left_set), right.sets.get(right_set))
    else {
        bail!("--diff needs a table on both sides");
    };
    Ok(Document {
        name: format!("{} ↔ {}", left.name, right.name),
        sets: vec![diff_sets(left_set, right_set, &keys)?],
        tree: None,
        path: None,
        source: None,
        notice: None,
        layout: None,
    })
}

fn apply_journal(app: &mut App, path: PathBuf) -> Result<()> {
    anyhow::ensure!(app.screen == Screen::Grid, "--apply needs a table");
    let (name, bytes) = read_input(Some(path))?;
    let options = ReadOptions {
        delimiter: Some(b','),
        has_header: true,
        layout: None,
    };
    let journal = read_delimited(&name, &bytes, &options)?;
    let applied = app
        .apply_journal(&journal.sets[0])
        .with_context(|| format!("cannot apply {name}"))?;
    app.message = Some(format!("applied {applied} changes from {name}; S saves"));
    Ok(())
}

fn list_layouts() -> Result<()> {
    let directory = layout::user_directory();
    let library = layout::Library::load(directory.as_deref());
    for (layout, origin) in &library.layouts {
        println!(
            "{}\t{} characters\t{origin}\t{}",
            layout.name, layout.line_length, layout.description
        );
    }
    for problem in &library.problems {
        eprintln!("ignored: {problem}");
    }
    if let Some(directory) = directory {
        eprintln!("your layouts go in {}", directory.display());
    }
    Ok(())
}

fn parse_delimiter(raw: &str) -> Result<u8> {
    match raw {
        "tab" | "\\t" | "\t" => Ok(b'\t'),
        _ if raw.len() == 1 => Ok(raw.as_bytes()[0]),
        _ => bail!("delimiter must be a single ASCII character, \"tab\" or \"\\t\""),
    }
}

fn read_input(path: Option<PathBuf>) -> Result<(String, Vec<u8>)> {
    match path.filter(|path| path.as_os_str() != "-") {
        Some(path) => {
            let bytes =
                std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            Ok((name, bytes))
        }
        None => {
            if io::stdin().is_terminal() {
                bail!("no input: pass a file path or pipe data into vcat");
            }
            let mut bytes = Vec::new();
            io::stdin().lock().read_to_end(&mut bytes)?;
            Ok(("stdin".to_string(), bytes))
        }
    }
}

fn run(app: &mut App) -> Result<()> {
    enable_raw_mode().context("vcat needs an interactive terminal")?;
    execute!(io::stderr(), EnterAlternateScreen)?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        hook(info);
    }));

    let result = event_loop(app);
    restore_terminal();
    result
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stderr(), LeaveAlternateScreen);
}

fn copy_to_clipboard(text: &str) -> Result<()> {
    let mut terminal = io::stderr().lock();
    write!(terminal, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    terminal.flush()?;
    Ok(())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for position in 0..4 {
            if position <= chunk.len() {
                let index = (group >> (18 - 6 * position)) & 0x3f;
                encoded.push(ALPHABET[index as usize] as char);
            } else {
                encoded.push('=');
            }
        }
    }
    encoded
}

fn event_loop(app: &mut App) -> Result<()> {
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stderr()))?;
    while !app.should_quit {
        terminal.draw(|frame| ui::render(frame, app))?;
        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.handle_key(key);
            if let Some(text) = app.clipboard.take() {
                copy_to_clipboard(&text)?;
            }
        }
    }
    terminal.show_cursor()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads_every_remainder() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b".a[\"b c\"]"), "LmFbImIgYyJd");
    }
}
