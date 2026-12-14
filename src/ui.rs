use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Mode, PromptKind, Screen};
use crate::document::Status;
use crate::journal::Action;
use crate::manual;
use crate::profile::Profile;
use crate::tree::{Content, TreeView};

const RAINBOW: [Color; 8] = [
    Color::Cyan,
    Color::Yellow,
    Color::Green,
    Color::Magenta,
    Color::Blue,
    Color::LightRed,
    Color::LightCyan,
    Color::LightGreen,
];
const COLUMN_GAP: u16 = 2;
const FROZEN_DIVIDER_WIDTH: u16 = 1;
const CURSOR_ROW_BACKGROUND: Color = Color::Indexed(236);
const RECORD_NAME_WIDTH: usize = 32;
const TREE_INDENT: u16 = 2;
const TREE_HINT: &str = "? help  h l fold  Enter open  / search  y copy path  v table  q quit";
const GRID_HINT: &str =
    "? help  / filter  = ! by cell  s sort  p profile  c column  e edit  Enter record  q quit";
const FILTER_SYNTAX: &str = "   text  =value  !=value  >n  >=n  <n  <=n  ~regex  = empty";

pub fn column_color(index: usize) -> Color {
    RAINBOW[index % RAINBOW.len()]
}

pub fn render(frame: &mut Frame, app: &mut App) {
    let [grid_area, status_area, hint_area] = Layout::vertical([
        Constraint::Min(2),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    match app.screen {
        Screen::Grid => {
            render_grid(frame.buffer_mut(), grid_area, app);
            render_status(frame, status_area, app);
        }
        Screen::Tree => {
            app.page_height = grid_area.height.saturating_sub(1) as usize;
            if let Some(view) = &mut app.tree {
                render_tree(frame.buffer_mut(), grid_area, view);
                render_tree_status(frame, status_area, &app.document.name, view);
            }
        }
    }
    render_hint(frame, hint_area, app);

    match &app.mode {
        Mode::Record => render_record(frame, grid_area, app),
        Mode::Profile { profile, selected } => {
            render_profile(frame, grid_area, app, profile, *selected)
        }
        Mode::Columns { input, selected } => {
            render_columns(frame, grid_area, app, input, *selected)
        }
        Mode::Help { offset } => render_help(frame, grid_area, app.screen, *offset),
        Mode::Value => render_value(frame, grid_area, app),
        Mode::Journal { selected } => render_journal(frame, grid_area, app, *selected),
        Mode::Normal | Mode::Prompt { .. } => {}
    }
}

fn render_grid(buffer: &mut Buffer, area: Rect, app: &mut App) {
    let body_height = area.height.saturating_sub(1) as usize;
    app.page_height = body_height;
    if app.row < app.row_offset {
        app.row_offset = app.row;
    } else if body_height > 0 && app.row >= app.row_offset + body_height {
        app.row_offset = app.row + 1 - body_height;
    }

    let set = &app.document.sets[app.set_index];
    let last_line = set.rows.last().map(|row| row.origin.line).unwrap_or(0);
    let gutter = last_line.to_string().len() as u16 + 1;
    let left = area.x + gutter + 1;
    let right = area.x + area.width;

    let position = app.position();
    let frozen = app.frozen.min(app.layout.len());
    let layout_widths: Vec<u16> = app.layout.iter().map(|&index| app.widths[index]).collect();
    let frozen_width: u16 = layout_widths[..frozen]
        .iter()
        .map(|width| width + COLUMN_GAP)
        .sum();
    let frozen_width = frozen_width + FROZEN_DIVIDER_WIDTH * frozen.min(1) as u16;
    let scrollable = (right - left).saturating_sub(frozen_width);
    app.column_offset = app.column_offset.clamp(frozen, position.max(frozen));
    while app.column_offset < position
        && span_width(&layout_widths[app.column_offset..=position]) > scrollable
    {
        app.column_offset += 1;
    }

    let mut x = left;
    let positions = (0..frozen).chain(app.column_offset..app.layout.len());
    for layout_position in positions {
        if x >= right {
            break;
        }
        let index = app.layout[layout_position];
        let column = &set.columns[index];
        let width = app.widths[index].min(right - x);
        let color = column_color(index);
        let numeric = column.kind.is_number();

        let mut title = column.name.clone();
        if let Some(sort) = app.sort.filter(|sort| sort.column == index) {
            title.push_str(if sort.descending { " ▼" } else { " ▲" });
        }
        if app.filters.iter().any(|filter| filter.column == index) {
            title.push_str(" *");
        }
        if app.masked[index] {
            title.push_str(" ×");
        }
        let mut header_style = Style::new()
            .fg(color)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        if index == app.column {
            header_style = header_style.add_modifier(Modifier::REVERSED);
        }
        put(buffer, x, area.y, width, &title, numeric, header_style);

        for line in 0..body_height {
            let Some(&row_index) = app.view.get(app.row_offset + line) else {
                break;
            };
            let on_cursor_row = app.row_offset + line == app.row;
            let mut style = match set.marks.get(row_index as usize) {
                None => Style::new().fg(color),
                Some(mark) => match mark.status {
                    Status::Added => Style::new().fg(Color::Green),
                    Status::Removed => Style::new().fg(Color::Red),
                    Status::Changed if mark.changed.contains(&(index as u32)) => {
                        Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                    }
                    Status::Changed | Status::Same => {
                        Style::new().fg(color).add_modifier(Modifier::DIM)
                    }
                },
            };
            if app.journal.is_edited(row_index, index) {
                style = style.add_modifier(Modifier::UNDERLINED | Modifier::ITALIC);
            }
            if on_cursor_row {
                style = style.bg(CURSOR_ROW_BACKGROUND);
                if index == app.column {
                    style = style.add_modifier(Modifier::REVERSED | Modifier::BOLD);
                }
            }
            let cell = app.shown(index, set.rows[row_index as usize].cell(index));
            let y = area.y + 1 + line as u16;
            put(buffer, x, y, width, &cell, numeric, style);
        }
        x += width + COLUMN_GAP;

        if layout_position + 1 == frozen && x < right {
            let divider = Style::new().fg(Color::DarkGray);
            for y in area.y..area.y + 1 + body_height as u16 {
                buffer.set_string(x - 1, y, "│", divider);
            }
            x += FROZEN_DIVIDER_WIDTH;
        }
    }

    for line in 0..body_height {
        let Some(&row_index) = app.view.get(app.row_offset + line) else {
            break;
        };
        let y = area.y + 1 + line as u16;
        let mut style = Style::new().fg(Color::DarkGray);
        if app.row_offset + line == app.row {
            style = Style::new().fg(Color::White).bg(CURSOR_ROW_BACKGROUND);
        }
        let number = set.rows[row_index as usize].origin.line.to_string();
        put(buffer, area.x, y, gutter, &number, true, style);
    }
}

fn render_tree(buffer: &mut Buffer, area: Rect, view: &mut TreeView) {
    let body_height = area.height.saturating_sub(1) as usize;
    if view.cursor < view.offset {
        view.offset = view.cursor;
    } else if body_height > 0 && view.cursor >= view.offset + body_height {
        view.offset = view.cursor + 1 - body_height;
    }

    let tree = &view.tree;
    let right = area.x + area.width;
    let path = match view.current() {
        Some(node) => tree.path(node),
        None => "no matches".to_string(),
    };
    let path_style = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    put(
        buffer,
        area.x + 1,
        area.y,
        area.width.saturating_sub(1),
        &path,
        false,
        path_style,
    );

    for line in 0..body_height {
        let Some(visible) = view.visible.get(view.offset + line) else {
            break;
        };
        let index = visible.node as usize;
        let node = &tree.nodes[index];
        let y = area.y + 1 + line as u16;
        let on_cursor = view.offset + line == view.cursor;
        let background = if on_cursor {
            buffer.set_style(
                Rect::new(area.x, y, area.width, 1),
                Style::new().bg(CURSOR_ROW_BACKGROUND),
            );
            Style::new().bg(CURSOR_ROW_BACKGROUND)
        } else {
            Style::new()
        };

        let mut x = area.x + 1 + node.depth * TREE_INDENT;
        if x + 2 >= right {
            continue;
        }
        let marker = match (node.is_container() && node.children > 0, visible.open) {
            (true, true) => "▾",
            (true, false) => "▸",
            (false, _) => " ",
        };
        buffer.set_string(x, y, marker, background.fg(Color::DarkGray));
        x += 2;

        let label = node.label.text();
        let label_width = if index == 0 {
            label.width() as u16
        } else {
            tree.nodes[node.parent as usize].child_label_width
        };
        let label_width = label_width.min(right - x);
        let mut label_style = background
            .fg(column_color(node.depth as usize))
            .add_modifier(Modifier::BOLD);
        if on_cursor {
            label_style = label_style.add_modifier(Modifier::REVERSED);
        }
        put(buffer, x, y, label_width, &label, false, label_style);
        x += label_width + 2;
        if x >= right {
            continue;
        }

        let value_style = match node.content {
            Content::Object | Content::Array => background.fg(Color::DarkGray),
            Content::String(_) => background,
            Content::Number(_) => background.fg(Color::LightYellow),
            Content::Bool(_) => background.fg(Color::LightBlue),
            Content::Null => background
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        };
        let mut value = tree.display(index);
        if tree.is_table(index) {
            value.push_str("  Enter: table");
        }
        put(buffer, x, y, right - x, &value, false, value_style);
    }
}

fn render_tree_status(frame: &mut Frame, area: Rect, name: &str, view: &TreeView) {
    let mut spans = vec![Span::styled(
        format!(" {name} "),
        Style::new().add_modifier(Modifier::BOLD),
    )];
    let position = if view.visible.is_empty() {
        0
    } else {
        view.cursor + 1
    };
    spans.push(Span::raw(format!("node {position}/{}", view.visible.len())));
    if let Some(node) = view.current() {
        spans.push(Span::raw(format!(
            "  ({})",
            view.tree.nodes[node].type_name()
        )));
    }
    if let Some(query) = &view.search {
        spans.push(Span::raw(format!("  › contains {query}")));
    }
    let style = Style::new().bg(Color::Indexed(238)).fg(Color::White);
    frame.render_widget(Paragraph::new(Line::from(spans)).style(style), area);
}

fn render_value(frame: &mut Frame, area: Rect, app: &App) {
    let Some(view) = &app.tree else {
        return;
    };
    let Some(node) = view.current() else {
        return;
    };
    let area = popup(area, 80, area.height);
    let title = format!(
        " {} ({}) ",
        view.tree.path(node),
        view.tree.nodes[node].type_name()
    );
    frame.render_widget(Clear, area);
    let value = Paragraph::new(view.tree.plain(node))
        .wrap(Wrap { trim: false })
        .block(Block::bordered().title(title));
    frame.render_widget(value, area);
}

fn span_width(widths: &[u16]) -> u16 {
    widths.iter().sum::<u16>() + COLUMN_GAP * widths.len().saturating_sub(1) as u16
}

fn put(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, right: bool, style: Style) {
    let text = single_line(text);
    let text_width = text.width() as u16;
    buffer.set_style(Rect::new(x, y, width, 1), style);
    if text_width > width && width > 1 {
        buffer.set_stringn(x, y, &text, (width - 1) as usize, style);
        buffer.set_string(x + width - 1, y, "…", style);
    } else {
        let offset = if right {
            width.saturating_sub(text_width)
        } else {
            0
        };
        buffer.set_stringn(x + offset, y, &text, width as usize, style);
    }
}

fn single_line(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(['\n', '\r', '\t']) {
        text.replace(['\n', '\r', '\t'], " ").into()
    } else {
        text.into()
    }
}

fn render_status(frame: &mut Frame, area: Rect, app: &App) {
    let set = app.set();
    let mut spans = vec![Span::styled(
        format!(" {} ", app.document.name),
        Style::new().add_modifier(Modifier::BOLD),
    )];
    if app.document.sets.len() > 1 || app.tree.is_some() {
        spans.push(Span::raw(format!("[{}] ", set.name)));
    }
    let position = if app.view.is_empty() { 0 } else { app.row + 1 };
    spans.push(Span::raw(format!("row {position}/{}", app.view.len())));
    if app.view.len() != set.rows.len() {
        spans.push(Span::raw(format!(" of {}", set.rows.len())));
    }
    if !app.journal.is_empty() {
        spans.push(Span::styled(
            format!("  ✎ {} unsaved", app.journal.len()),
            Style::new().fg(Color::Yellow),
        ));
    }
    if !set.marks.is_empty() {
        let count = |status: Status| set.marks.iter().filter(|m| m.status == status).count();
        spans.push(Span::raw(format!(
            "  +{} -{} ~{}",
            count(Status::Added),
            count(Status::Removed),
            count(Status::Changed)
        )));
    }
    if let Some(column) = set.columns.get(app.column) {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            column.name.clone(),
            Style::new().fg(column_color(app.column)),
        ));
        spans.push(Span::raw(format!(" ({})", column.kind.label())));
    }
    for filter in &app.filters {
        spans.push(Span::raw("  › "));
        let expression = if app.masked[filter.column] {
            "***"
        } else {
            filter.expression.as_str()
        };
        spans.push(Span::styled(
            format!("{} {expression}", set.columns[filter.column].name),
            Style::new().fg(column_color(filter.column)),
        ));
    }
    let style = Style::new().bg(Color::Indexed(238)).fg(Color::White);
    frame.render_widget(Paragraph::new(Line::from(spans)).style(style), area);
}

fn render_hint(frame: &mut Frame, area: Rect, app: &App) {
    let line = match &app.mode {
        Mode::Prompt { kind, input } => {
            let label = match kind {
                PromptKind::Filter => format!(
                    "filter {}: ",
                    app.set()
                        .columns
                        .get(app.column)
                        .map(|column| column.name.as_str())
                        .unwrap_or("")
                ),
                PromptKind::Export => match app.screen {
                    Screen::Grid => "write visible rows to: ".to_string(),
                    Screen::Tree => "write the node as JSON to: ".to_string(),
                },
                PromptKind::Search => "search keys and values: ".to_string(),
                PromptKind::Edit => format!(
                    "edit {}: ",
                    app.set()
                        .columns
                        .get(app.column)
                        .map(|column| column.name.as_str())
                        .unwrap_or("")
                ),
                PromptKind::Save => format!(
                    "save {} changes to {}? y to confirm: ",
                    app.journal.len(),
                    app.document.name
                ),
                PromptKind::JournalExport => "write the journal to: ".to_string(),
            };
            let cursor_x = area.x + (label.width() + input.width()) as u16;
            frame.set_cursor_position((cursor_x.min(area.right().saturating_sub(1)), area.y));
            let syntax = match kind {
                PromptKind::Filter => FILTER_SYNTAX,
                _ => "",
            };
            Line::from(vec![
                Span::styled(label, Style::new().add_modifier(Modifier::BOLD)),
                Span::raw(input.clone()),
                Span::styled(syntax, Style::new().fg(Color::DarkGray)),
            ])
        }
        _ => match &app.message {
            Some(message) => Line::styled(message.clone(), Style::new().fg(Color::Yellow)),
            None => Line::styled(mode_hint(app), Style::new().fg(Color::DarkGray)),
        },
    };
    frame.render_widget(Paragraph::new(line), area);
}

fn mode_hint(app: &App) -> String {
    match &app.mode {
        Mode::Record => "j k field  h l row  q back".to_string(),
        Mode::Profile { .. } => "j k value  Enter keep  ! exclude  q back".to_string(),
        Mode::Columns { .. } => "type to search  ↑ ↓ choose  Enter go  Esc cancel".to_string(),
        Mode::Journal { .. } => {
            "j k change  Enter go to it  x revert  w write the journal  q back".to_string()
        }
        Mode::Value => "any key closes".to_string(),
        Mode::Help { .. } => "j k scroll  PgUp PgDn page  q close".to_string(),
        Mode::Normal | Mode::Prompt { .. } => match app.screen {
            Screen::Tree => TREE_HINT.to_string(),
            Screen::Grid => {
                let mut hint = String::new();
                if !app.journal.is_empty() {
                    hint.push_str("S save  J journal  z undo  ");
                }
                if app.document.sets.len() > 1 {
                    hint.push_str("Tab next set  ");
                }
                if app.tree.is_some() {
                    hint.push_str("v tree  ");
                }
                hint + GRID_HINT
            }
        },
    }
}

fn popup(area: Rect, width_percent: u16, height: u16) -> Rect {
    let width = (area.width * width_percent / 100).max(area.width.min(40));
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn render_record(frame: &mut Frame, area: Rect, app: &App) {
    let Some(row) = app.current_row() else {
        return;
    };
    let set = app.set();
    let area = popup(area, 80, area.height);
    let block = Block::bordered().title(format!(
        " line {} · row {}/{} ",
        row.origin.line,
        app.row + 1,
        app.view.len()
    ));
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);

    let shown = app.shown(app.column, row.cell(app.column));
    let detail_text = detail_text(&shown);
    let detail_limit = if detail_text.contains('\n') {
        inner.height / 2
    } else {
        6
    };
    let detail_height = (inner.height / 3)
        .max(detail_text.lines().count() as u16)
        .clamp(1, detail_limit.max(1));
    let [list_area, detail_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(detail_height + 1)]).areas(inner);

    let name_width = set
        .columns
        .iter()
        .map(|column| column.name.width())
        .max()
        .unwrap_or(0)
        .min(RECORD_NAME_WIDTH) as u16;
    let visible = list_area.height as usize;
    let offset = (app.position() + 1).saturating_sub(visible);
    let buffer = frame.buffer_mut();
    for (line, &index) in app.layout.iter().skip(offset).take(visible).enumerate() {
        let y = list_area.y + line as u16;
        let mut style = Style::new().fg(column_color(index));
        if index == app.column {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let name_style = style.add_modifier(Modifier::BOLD);
        put(
            buffer,
            list_area.x,
            y,
            name_width,
            &set.columns[index].name,
            false,
            name_style,
        );
        let value_x = list_area.x + name_width + 2;
        let value_width = list_area.right().saturating_sub(value_x);
        put(
            buffer,
            value_x,
            y,
            value_width,
            &app.shown(index, row.cell(index)),
            false,
            style,
        );
    }

    let detail = Paragraph::new(detail_text)
        .wrap(Wrap { trim: false })
        .block(
            Block::new()
                .borders(ratatui::widgets::Borders::TOP)
                .title(format!(
                    " {} ({}) ",
                    set.columns[app.column].name,
                    set.columns[app.column].kind.label()
                )),
        );
    frame.render_widget(detail, detail_area);
}

fn detail_text(cell: &str) -> std::borrow::Cow<'_, str> {
    if cell.trim_start().starts_with(['{', '['])
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(cell)
        && let Ok(pretty) = serde_json::to_string_pretty(&value)
    {
        return pretty.into();
    }
    cell.into()
}

fn render_profile(frame: &mut Frame, area: Rect, app: &App, profile: &Profile, selected: usize) {
    let column = &app.set().columns[profile.column];
    let color = column_color(profile.column);
    let area = popup(area, 70, area.height);
    let block = Block::bordered().title(format!(" {} ({}) ", column.name, column.kind.label()));
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);

    let mut stats = vec![
        format!(
            "rows {}   empty {}   distinct {}",
            profile.rows, profile.empty, profile.distinct
        ),
        format!(
            "min {}   max {}",
            app.shown(profile.column, profile.min.as_deref().unwrap_or("-")),
            app.shown(profile.column, profile.max.as_deref().unwrap_or("-"))
        ),
    ];
    if let (Some(sum), Some(mean)) = (profile.sum, profile.mean) {
        stats.push(format!("sum {sum:.2}   mean {mean:.2}"));
    }
    let [stats_area, list_area] = Layout::vertical([
        Constraint::Length(stats.len() as u16 + 1),
        Constraint::Min(1),
    ])
    .areas(inner);
    let stats: Vec<Line> = stats.into_iter().map(Line::from).collect();
    frame.render_widget(Paragraph::new(stats), stats_area);

    let filled = (profile.rows - profile.empty).max(1);
    let largest = profile.top.first().map(|(_, count)| *count).unwrap_or(1);
    let count_width = largest.to_string().len() as u16;
    let bar_width = (list_area.width / 4).max(4);
    let value_width = list_area.width.saturating_sub(count_width + bar_width + 12);
    let visible = list_area.height as usize;
    let offset = (selected + 1).saturating_sub(visible);
    let buffer = frame.buffer_mut();
    for (line, (value, count)) in profile.top.iter().skip(offset).take(visible).enumerate() {
        let y = list_area.y + line as u16;
        let mut style = Style::new().fg(color);
        if offset + line == selected {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let value = app.shown(profile.column, value);
        put(buffer, list_area.x, y, value_width, &value, false, style);
        let mut x = list_area.x + value_width + 2;
        put(
            buffer,
            x,
            y,
            count_width,
            &count.to_string(),
            true,
            Style::new(),
        );
        x += count_width + 1;
        let percent = format!("{:.1}%", *count as f64 * 100.0 / filled as f64);
        put(
            buffer,
            x,
            y,
            6,
            &percent,
            true,
            Style::new().fg(Color::DarkGray),
        );
        x += 8;
        let bar = "█".repeat((*count * bar_width as usize / largest).max(1));
        put(buffer, x, y, bar_width, &bar, false, Style::new().fg(color));
    }
}

fn render_columns(frame: &mut Frame, area: Rect, app: &App, input: &str, selected: usize) {
    let set = app.set();
    let matches = app.column_matches(input);
    let area = popup(area, 50, area.height);
    let block = Block::bordered().title(" jump to column ");
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let [input_area, list_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);

    let prompt = Line::from(vec![
        Span::styled("> ", Style::new().add_modifier(Modifier::BOLD)),
        Span::raw(input),
    ]);
    frame.render_widget(Paragraph::new(prompt), input_area);
    let cursor_x = input_area.x + 2 + input.width() as u16;
    frame.set_cursor_position((
        cursor_x.min(input_area.right().saturating_sub(1)),
        input_area.y,
    ));

    let visible = list_area.height as usize;
    let offset = (selected + 1).saturating_sub(visible);
    let buffer = frame.buffer_mut();
    for (line, &index) in matches.iter().skip(offset).take(visible).enumerate() {
        let column = &set.columns[index];
        let mut style = Style::new().fg(column_color(index));
        if offset + line == selected {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let hidden = if app.layout.contains(&index) {
            ""
        } else {
            "  hidden"
        };
        let text = format!("{}  ({}){hidden}", column.name, column.kind.label());
        let y = list_area.y + line as u16;
        put(buffer, list_area.x, y, list_area.width, &text, false, style);
    }
}

fn render_journal(frame: &mut Frame, area: Rect, app: &App, selected: usize) {
    let set = app.set();
    let entries = app.journal.entries(set);
    let area = popup(area, 80, area.height);
    let block = Block::bordered()
        .title(format!(" journal · {} changes ", entries.len()))
        .title_bottom(" Enter go to  x revert  w write  S (in the grid) saves ");
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);

    let visible = inner.height as usize;
    let offset = (selected + 1).saturating_sub(visible);
    let buffer = frame.buffer_mut();
    for (line, entry) in entries.iter().skip(offset).take(visible).enumerate() {
        let (text, color) = match &entry.action {
            Action::Edit {
                column,
                before,
                after,
            } => (
                format!(
                    "line {}  {}  {} → {}",
                    entry.line,
                    set.columns[*column].name,
                    app.shown(*column, before),
                    app.shown(*column, after)
                ),
                column_color(*column),
            ),
            Action::Delete => (format!("line {}  deleted", entry.line), Color::Red),
        };
        let mut style = Style::new().fg(color);
        if offset + line == selected {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let y = inner.y + line as u16;
        put(buffer, inner.x, y, inner.width, &text, false, style);
    }
}

fn render_help(frame: &mut Frame, area: Rect, screen: Screen, offset: usize) {
    let mut lines: Vec<Line> = Vec::new();
    for section in manual::in_app(screen) {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::styled(
            format!(" {}", section.title),
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ));
        for (keys, action) in section.lines() {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("   {keys}"),
                    Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                ),
                Span::raw(action),
            ]));
        }
    }
    let area = popup(area, 100, lines.len() as u16 + 2);
    let visible = area.height.saturating_sub(2) as usize;
    let offset = offset.min(lines.len().saturating_sub(visible));
    frame.render_widget(Clear, area);
    Paragraph::new(lines)
        .scroll((offset as u16, 0))
        .block(Block::bordered().title(" help: j k scroll, q close "))
        .render(area, frame.buffer_mut());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{ReadOptions, read_delimited};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn app(data: &[u8]) -> App {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
            layout: None,
        };
        App::new(read_delimited("x.csv", data, &options).unwrap())
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn grid_shows_header_line_numbers_and_aligned_cells() {
        let mut app = app(b"name,amount\nAna,10\nBia,9\n");
        let lines = screen(&mut app, 40, 6);
        assert_eq!(lines[0], "   name      amount");
        assert_eq!(lines[1], " 2 Ana           10");
        assert_eq!(lines[2], " 3 Bia            9");
        assert!(lines[4].contains("row 1/2"));
    }

    #[test]
    fn grid_scrolls_horizontally_to_keep_cursor_column_visible() {
        let mut app = app(b"first_column,second_column,third_column\naaaa,bbbb,cccc\n");
        press(&mut app, KeyCode::Char('$'));
        let lines = screen(&mut app, 24, 5);
        assert!(lines[0].contains("third_column"));
        assert!(!lines[0].contains("first_column"));
    }

    #[test]
    fn frozen_columns_stay_while_the_rest_scrolls() {
        let mut app = app(b"id,first_column,second_column,third_column\n7,aaaa,bbbb,cccc\n");
        press(&mut app, KeyCode::Char('f'));
        press(&mut app, KeyCode::Char('$'));
        let lines = screen(&mut app, 30, 5);
        assert!(lines[0].starts_with("     id │ "));
        assert!(lines[0].contains("third_column"));
        assert!(!lines[0].contains("first_column"));
        assert!(lines[1].starts_with(" 2    7 │ "));
    }

    #[test]
    fn hidden_and_moved_columns_change_the_grid() {
        let mut app = app(b"a,b,c\n1,2,3\n");
        press(&mut app, KeyCode::Char('-'));
        press(&mut app, KeyCode::Char('L'));
        let lines = screen(&mut app, 30, 5);
        assert_eq!(lines[0], "     c    b");
        assert_eq!(lines[1], " 2   3    2");
    }

    #[test]
    fn column_picker_lists_matches_and_marks_hidden() {
        let mut app = app(b"name,amount,status\nAna,10,PAID\n");
        press(&mut app, KeyCode::Char('-'));
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Char('m'));
        let text = screen(&mut app, 70, 10).join("\n");
        assert!(text.contains("> am"));
        assert!(text.contains("amount  (number 1.234,56)"));
        assert!(text.contains("name  (text)  hidden"));
        assert!(!text.contains("status  (text)"));
    }

    fn json_app(data: &[u8]) -> App {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
            layout: None,
        };
        App::new(crate::reader::read_document("x.json", data, &options).unwrap())
    }

    #[test]
    fn tree_shows_path_folds_sizes_and_aligned_values() {
        let mut app = json_app(
            br#"{"services": {"api": {"image": "a:1", "replicas": 3, "on": true, "x": null}}, "rows": [{"a": 1}]}"#,
        );
        for key in ['j', 'l', 'l', 'l'] {
            press(&mut app, KeyCode::Char(key));
        }
        let lines = screen(&mut app, 50, 12);
        assert_eq!(lines[0], " .services.api");
        assert_eq!(lines[1], " ▾ .  {2}");
        assert_eq!(lines[2], "   ▾ services  {1}");
        assert_eq!(lines[3], "     ▾ api  {4}");
        assert_eq!(lines[4], "         image     \"a:1\"");
        assert_eq!(lines[5], "         replicas  3");
        assert_eq!(lines[6], "         on        true");
        assert_eq!(lines[7], "         x         null");
        assert_eq!(lines[8], "   ▸ rows      [1]  Enter: table");
        assert!(lines[10].contains("node 3/8  (object)"));
        assert!(lines[11].starts_with("? help  h l fold"));
    }

    #[test]
    fn tree_scrolls_to_keep_the_cursor_visible() {
        let mut app = json_app(br#"{"a": 1, "b": 2, "c": 3, "d": 4, "e": 5, "f": 6}"#);
        press(&mut app, KeyCode::Char('G'));
        let lines = screen(&mut app, 30, 6);
        assert_eq!(lines[0], " .f");
        assert_eq!(lines[3], "     f  6");
        assert!(!lines.join("\n").contains("  a  1"));
    }

    #[test]
    fn tree_status_shows_the_search() {
        let mut app = json_app(br#"{"alpha": 1, "beta": {"gamma": "x"}}"#);
        press(&mut app, KeyCode::Char('/'));
        for key in "gam".chars() {
            press(&mut app, KeyCode::Char(key));
        }
        let prompt = screen(&mut app, 50, 8);
        assert_eq!(prompt[7], "search keys and values: gam");
        press(&mut app, KeyCode::Enter);
        let lines = screen(&mut app, 50, 8);
        assert_eq!(lines[2], "   ▾ beta   {1}");
        assert_eq!(lines[3], "       gamma  \"x\"");
        assert!(lines[6].contains("› contains gam"));
    }

    #[test]
    fn value_popup_shows_the_whole_string() {
        let long = "word ".repeat(30);
        let mut app = json_app(format!(r#"{{"text": "{long}"}}"#).as_bytes());
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        let text = screen(&mut app, 60, 12).join("\n");
        assert!(text.contains(".text (string)"));
        assert!(text.matches("word").count() >= 30);
    }

    #[test]
    fn json_table_names_its_path_and_formats_nested_cells_in_the_record() {
        let mut app = json_app(br#"[{"id": 7, "tags": ["a", "b"]}]"#);
        let lines = screen(&mut app, 60, 16);
        assert_eq!(lines[0], "     id  tags");
        assert_eq!(lines[1], " 1    7  [\"a\",\"b\"]");
        assert!(lines[14].contains("[.] row 1/1"));
        assert!(lines[15].starts_with("v tree  ? help  / filter"));
        press(&mut app, KeyCode::Char('l'));
        press(&mut app, KeyCode::Enter);
        let text = screen(&mut app, 60, 16).join("\n");
        assert!(text.contains("  \"a\","));
    }

    #[test]
    fn masked_column_hides_values_everywhere_on_screen() {
        let mut app = app(b"cpf,amount\n529.982.247-25,10\n");
        press(&mut app, KeyCode::Char('m'));
        press(&mut app, KeyCode::Char('='));
        let lines = screen(&mut app, 60, 6);
        assert!(lines[0].starts_with("   cpf * ×"));
        assert!(lines[1].starts_with(" 2 ***.***.***-25 "));
        assert!(lines[4].contains("› cpf ***"));
        press(&mut app, KeyCode::Enter);
        assert!(!screen(&mut app, 60, 12).join("\n").contains("529"));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('p'));
        assert!(!screen(&mut app, 60, 12).join("\n").contains("529"));
    }

    #[test]
    fn diff_status_counts_each_kind_of_change() {
        let options = ReadOptions {
            delimiter: None,
            has_header: true,
            layout: None,
        };
        let left = read_delimited("a.csv", b"id,v\n1,a\n2,b\n", &options).unwrap();
        let right = read_delimited("b.csv", b"id,v\n2,x\n4,d\n5,e\n", &options).unwrap();
        let set = crate::diff::diff_sets(&left.sets[0], &right.sets[0], &[]).unwrap();
        let mut app = App::new(crate::document::Document {
            name: "a ↔ b".to_string(),
            sets: vec![set],
            tree: None,
            path: None,
            source: None,
            notice: None,
            layout: None,
        });
        app.hide_unchanged();
        let lines = screen(&mut app, 70, 8);
        assert_eq!(lines[1], " 2 removed      1  a");
        assert_eq!(lines[2], " 3 changed      2  b → x");
        assert!(lines[6].contains("+2 -1 ~1"));
        assert!(lines[6].contains("› change !=same"));
    }

    #[test]
    fn journal_view_and_status_show_pending_changes() {
        let mut app = app(b"name,amount\nAna,10\nBia,9\n");
        press(&mut app, KeyCode::Char('l'));
        press(&mut app, KeyCode::Char('e'));
        press(&mut app, KeyCode::Char('5'));
        let prompt = screen(&mut app, 70, 10);
        assert_eq!(prompt[9], "edit amount: 105");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('D'));
        let lines = screen(&mut app, 70, 10);
        assert_eq!(lines[1], " 2 Ana          105");
        assert!(lines[8].contains("✎ 2 unsaved"));
        press(&mut app, KeyCode::Char('J'));
        let text = screen(&mut app, 70, 10).join("\n");
        assert!(text.contains("journal · 2 changes"));
        assert!(text.contains("line 2  amount  10 → 105"));
        assert!(text.contains("line 3  deleted"));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('S'));
        let save = screen(&mut app, 70, 10);
        assert_eq!(save[9], "save 2 changes to x.csv? y to confirm:");
    }

    #[test]
    fn help_lists_sections_and_scrolls() {
        let mut app = app(b"a,b\n1,2\n");
        screen(&mut app, 100, 14);
        press(&mut app, KeyCode::Char('?'));
        let lines = screen(&mut app, 100, 14);
        assert!(lines[0].contains("help: j k scroll, q close"));
        assert!(lines[1].contains("Move"));
        assert!(lines[2].contains("h j k l, arrows"));
        assert_eq!(lines[13], "j k scroll  PgUp PgDn page  q close");

        press(&mut app, KeyCode::Char('G'));
        let lines = screen(&mut app, 100, 14);
        assert!(lines[10].contains("~/.config/vcat/layouts"));
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('j'));
        assert!(screen(&mut app, 100, 14)[1].contains("h j k l, arrows"));

        press(&mut app, KeyCode::Char('q'));
        assert!(screen(&mut app, 100, 14)[13].starts_with("? help  / filter"));
    }

    #[test]
    fn hint_follows_the_mode_and_the_pending_changes() {
        let mut app = app(b"a,b\n1,2\n");
        press(&mut app, KeyCode::Char('/'));
        assert_eq!(
            screen(&mut app, 100, 6)[5],
            "filter a:    text  =value  !=value  >n  >=n  <n  <=n  ~regex  = empty",
        );
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert_eq!(screen(&mut app, 100, 6)[5], "j k field  h l row  q back");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('D'));
        assert!(screen(&mut app, 100, 6)[5].starts_with("S save  J journal  z undo  ? help"));
    }

    #[test]
    fn long_cells_are_truncated_with_ellipsis() {
        let long = "x".repeat(60);
        let mut app = app(format!("a,b\n{long},1\n").as_bytes());
        let lines = screen(&mut app, 80, 4);
        assert!(lines[1].contains(&format!("{}…", "x".repeat(39))));
    }

    #[test]
    fn record_view_lists_every_field_of_the_row() {
        let mut app = app(b"name,amount\nAna,10\n");
        press(&mut app, KeyCode::Enter);
        let text = screen(&mut app, 60, 14).join("\n");
        assert!(text.contains("line 2"));
        assert!(text.contains("name    Ana"));
        assert!(text.contains("amount  10"));
    }

    #[test]
    fn profile_view_shows_counts() {
        let mut app = app(b"status\nPAID\nOPEN\nPAID\n");
        press(&mut app, KeyCode::Char('p'));
        let text = screen(&mut app, 70, 12).join("\n");
        assert!(text.contains("rows 3   empty 0   distinct 2"));
        assert!(text.contains("66.7%"));
    }

    #[test]
    fn status_bar_lists_active_filters() {
        let mut app = app(b"status\nPAID\nOPEN\n");
        press(&mut app, KeyCode::Char('='));
        let lines = screen(&mut app, 60, 6);
        assert!(lines[0].contains("status *"));
        assert!(lines[4].contains("row 1/1 of 2"));
        assert!(lines[4].contains("› status =PAID"));
    }
}
