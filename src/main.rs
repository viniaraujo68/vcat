mod app;
mod document;
mod filter;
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

use crate::app::App;
use crate::reader::{ReadOptions, read_document};

/// Terminal viewer for tabular files.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// File to open; reads standard input when omitted or "-"
    path: Option<PathBuf>,

    /// Field delimiter: a single character, "tab" or "\t" (detected when omitted)
    #[arg(short, long)]
    delimiter: Option<String>,

    /// Treat the first line as data instead of column names
    #[arg(long)]
    no_header: bool,
}

fn main() -> Result<()> {
    let arguments = Arguments::parse();
    let options = ReadOptions {
        delimiter: arguments
            .delimiter
            .as_deref()
            .map(parse_delimiter)
            .transpose()?,
        has_header: !arguments.no_header,
    };
    let (name, bytes) = read_input(arguments.path)?;
    let document = read_document(&name, &bytes, &options)?;
    drop(bytes);

    let mut app = App::new(document);
    run(&mut app)?;

    if !io::stdout().is_terminal() {
        app.write_output(io::stdout().lock())?;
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
