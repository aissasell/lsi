use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crossterm::queue;
use crossterm::style::{Attribute, Color as CrosstermColor, SetAttribute, SetForegroundColor};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Table, Wrap};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, ClipboardMode, EntryMessage, InputMode, MessageKind, SidePane};
use crate::fs_entry::{format_permissions, format_size, format_time, FileEntry};
use crate::icons::{get_icon, IconCategory};
use crate::keybinds::Keybinds;
use crate::metadata::{MetadataData, MetadataRow};
use crate::preview::PreviewData;
use crate::theme::Theme;

const ENTRY_TEXT_MODIFIERS: Modifier = Modifier::BOLD
    .union(Modifier::ITALIC)
    .union(Modifier::UNDERLINED)
    .union(Modifier::CROSSED_OUT);
const DATE_MODIFIED_HEADER: &str = "Date Modified";

fn format_visible_times(app: &App) -> Vec<String> {
    if !app.show_time {
        return Vec::new();
    }
    app.visible_entries
        .iter()
        .map(|e| format_time(e.modified))
        .collect()
}

fn time_column_width(formatted_times: &[String]) -> usize {
    let min_w = DATE_MODIFIED_HEADER.width();
    formatted_times
        .iter()
        .map(|t| t.width())
        .max()
        .unwrap_or(min_w)
        .max(min_w)
}

/// Renders the entire `lsi` interface for the current frame.
pub fn draw(frame: &mut Frame, app: &mut App) {
    let theme = app.theme();
    let area = frame.area();
    let compact = area.height < 6;
    let show_borders = app.show_borders && !compact;

    // Paint background across the full frame.
    frame.render_widget(
        Block::default().style(Style::default().bg(theme.bg).fg(theme.fg)),
        area,
    );

    let footer_h = if app.show_footer {
        if compact {
            1
        } else {
            2
        }
    } else if matches!(
        app.input_mode,
        InputMode::Search
            | InputMode::Find
            | InputMode::ConfirmDelete
            | InputMode::CreateItem
            | InputMode::RenameItem
    ) {
        1
    } else {
        0
    };

    let (body_area, footer_area) = if footer_h > 0 {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(footer_h)])
            .split(area);
        (chunks[0], Some(chunks[1]))
    } else {
        (area, None)
    };

    if app.side_pane != SidePane::None && area.width >= 60 {
        let constraints = if app.has_metadata_columns() {
            [Constraint::Percentage(60), Constraint::Percentage(40)]
        } else {
            [Constraint::Percentage(40), Constraint::Percentage(60)]
        };
        let body_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(constraints)
            .split(body_area);
        let inner_w = if show_borders {
            body_chunks[1].width.saturating_sub(2)
        } else {
            body_chunks[1].width.saturating_sub(1)
        };
        let inner_h = if show_borders {
            body_chunks[1].height.saturating_sub(2)
        } else {
            body_chunks[1].height
        };
        app.set_preview_area(inner_w, inner_h);
        render_table(frame, app, &theme, body_chunks[0], show_borders);
        match app.side_pane {
            SidePane::Preview => render_preview(frame, app, &theme, body_chunks[1], show_borders),
            SidePane::Metadata => render_metadata(frame, app, &theme, body_chunks[1], show_borders),
            SidePane::None => {}
        }
    } else {
        render_table(frame, app, &theme, body_area, show_borders);
    }

    if let Some(footer_rect) = footer_area {
        render_footer(frame, app, &theme, footer_rect, footer_h == 1);
    }

    if app.input_mode == InputMode::Help {
        render_help_modal(frame, app, &theme, area);
    } else if app.input_mode == InputMode::OpenWith {
        render_open_with_modal(frame, app, &theme, area);
    }
}

/// Prints the full directory listing (`app.visible_entries`) directly to `out` with active theme colors,
/// columns, and icons, ignoring `max_rows` and omitting interactive chrome/selection markers.
pub fn write_listing<W: Write>(app: &App, out: &mut W) -> io::Result<()> {
    let theme = app.theme();

    if app.visible_entries.is_empty() {
        let empty_hint = if app.find_active && app.find_in_flight {
            " (searching…) "
        } else if app.find_active || !app.search_query.is_empty() {
            " (no matching entries) "
        } else {
            " (empty directory) "
        };
        let line = Line::from(Span::styled(empty_hint, Style::default().fg(theme.muted)));
        write_styled_line(&line, out)?;
        out.write_all(b"\n")?;
        return out.flush();
    }

    let perm_w = 11_usize;
    let size_w = if app.show_size {
        app.visible_entries
            .iter()
            .map(|e| {
                let (num, unit) = format_size(e.size, e.is_dir);
                num.len() + unit.len()
            })
            .max()
            .unwrap_or(4)
            .max(4)
    } else {
        0
    };
    let (user_w, group_w) = if app.show_ownership {
        let uw = app
            .visible_entries
            .iter()
            .map(|e| e.owner.width())
            .max()
            .unwrap_or(4)
            .max(4);
        let gw = app
            .visible_entries
            .iter()
            .map(|e| e.group.width())
            .max()
            .unwrap_or(5)
            .max(5);
        (uw, gw)
    } else {
        (0, 0)
    };
    let formatted_times = format_visible_times(app);
    let time_w = if app.show_time {
        time_column_width(&formatted_times)
    } else {
        0
    };

    let header_style = Style::default()
        .fg(theme.muted)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);

    if app.show_permissions {
        write_padded_cell(
            &Line::from(Span::styled("Permissions", header_style)),
            perm_w,
            false,
            out,
        )?;
        out.write_all(b" ")?;
    }
    if app.show_size {
        write_padded_cell(
            &Line::from(Span::styled("Size", header_style)),
            size_w,
            true,
            out,
        )?;
        out.write_all(b" ")?;
    }
    if app.show_ownership {
        write_padded_cell(
            &Line::from(Span::styled("User", header_style)),
            user_w,
            false,
            out,
        )?;
        out.write_all(b" ")?;
        write_padded_cell(
            &Line::from(Span::styled("Group", header_style)),
            group_w,
            false,
            out,
        )?;
        out.write_all(b" ")?;
    }
    if app.show_time {
        write_padded_cell(
            &Line::from(Span::styled(DATE_MODIFIED_HEADER, header_style)),
            time_w,
            false,
            out,
        )?;
        out.write_all(b" ")?;
    }
    write_styled_line(&Line::from(Span::styled("Name", header_style)), out)?;
    out.write_all(b"\n")?;

    for (idx, entry) in app.visible_entries.iter().enumerate() {
        if app.show_permissions {
            let line = permission_line(entry, &theme);
            write_padded_cell(&line, perm_w, false, out)?;
            out.write_all(b" ")?;
        }
        if app.show_size {
            let line = size_line(entry, &theme);
            write_padded_cell(&line, size_w, true, out)?;
            out.write_all(b" ")?;
        }
        if app.show_ownership {
            let user_color = if entry.uid == app.current_uid {
                theme.owner_self
            } else {
                theme.owner_other
            };
            let user_line = Line::from(Span::styled(
                entry.owner.as_str(),
                Style::default().fg(user_color),
            ));
            write_padded_cell(&user_line, user_w, false, out)?;
            out.write_all(b" ")?;

            let group_line = Line::from(Span::styled(
                entry.group.as_str(),
                Style::default().fg(theme.group_fg),
            ));
            write_padded_cell(&group_line, group_w, false, out)?;
            out.write_all(b" ")?;
        }
        if app.show_time {
            let time_str = formatted_times.get(idx).map(String::as_str).unwrap_or("-");
            let time_line = Line::from(Span::styled(time_str, Style::default().fg(theme.date_fg)));
            write_padded_cell(&time_line, time_w, false, out)?;
            out.write_all(b" ")?;
        }
        let name = name_line_marked(
            entry,
            app.show_icons,
            false,
            None,
            None,
            app.find_rel_dir(&entry.path),
            &theme,
        );
        write_styled_line(&name, out)?;
        out.write_all(b"\n")?;
    }

    out.flush()
}

fn write_padded_cell<W: Write>(
    line: &Line<'_>,
    width: usize,
    right_align: bool,
    out: &mut W,
) -> io::Result<()> {
    let pad = width.saturating_sub(line.width());
    if right_align && pad > 0 {
        out.write_all(&vec![b' '; pad])?;
    }
    write_styled_line(line, out)?;
    if !right_align && pad > 0 {
        out.write_all(&vec![b' '; pad])?;
    }
    Ok(())
}

fn write_styled_line<W: Write>(line: &Line<'_>, out: &mut W) -> io::Result<()> {
    for span in &line.spans {
        let style = line.style.patch(span.style);
        let mods = style.add_modifier;
        let has_style = style.fg.is_some()
            || mods.intersects(
                Modifier::BOLD
                    | Modifier::UNDERLINED
                    | Modifier::ITALIC
                    | Modifier::DIM
                    | Modifier::CROSSED_OUT,
            );

        if let Some(fg) = style.fg {
            queue!(out, SetForegroundColor(ratatui_to_crossterm_color(fg)))?;
        }
        if mods.contains(Modifier::BOLD) {
            queue!(out, SetAttribute(Attribute::Bold))?;
        }
        if mods.contains(Modifier::DIM) {
            queue!(out, SetAttribute(Attribute::Dim))?;
        }
        if mods.contains(Modifier::ITALIC) {
            queue!(out, SetAttribute(Attribute::Italic))?;
        }
        if mods.contains(Modifier::UNDERLINED) {
            queue!(out, SetAttribute(Attribute::Underlined))?;
        }
        if mods.contains(Modifier::CROSSED_OUT) {
            queue!(out, SetAttribute(Attribute::CrossedOut))?;
        }

        out.write_all(span.content.as_bytes())?;

        if has_style {
            queue!(out, SetAttribute(Attribute::Reset))?;
        }
    }
    Ok(())
}

const fn ratatui_to_crossterm_color(color: Color) -> CrosstermColor {
    match color {
        Color::Reset => CrosstermColor::Reset,
        Color::Black => CrosstermColor::Black,
        Color::Red => CrosstermColor::DarkRed,
        Color::Green => CrosstermColor::DarkGreen,
        Color::Yellow => CrosstermColor::DarkYellow,
        Color::Blue => CrosstermColor::DarkBlue,
        Color::Magenta => CrosstermColor::DarkMagenta,
        Color::Cyan => CrosstermColor::DarkCyan,
        Color::Gray => CrosstermColor::Grey,
        Color::DarkGray => CrosstermColor::DarkGrey,
        Color::LightRed => CrosstermColor::Red,
        Color::LightGreen => CrosstermColor::Green,
        Color::LightYellow => CrosstermColor::Yellow,
        Color::LightBlue => CrosstermColor::Blue,
        Color::LightMagenta => CrosstermColor::Magenta,
        Color::LightCyan => CrosstermColor::Cyan,
        Color::White => CrosstermColor::White,
        Color::Rgb(r, g, b) => CrosstermColor::Rgb { r, g, b },
        Color::Indexed(idx) => CrosstermColor::AnsiValue(idx),
    }
}

fn render_table(frame: &mut Frame, app: &mut App, theme: &Theme, area: Rect, show_borders: bool) {
    let mut header_cells = Vec::new();
    let mut widths = Vec::new();

    if app.show_permissions {
        header_cells.push(Cell::from("Permissions"));
        widths.push(Constraint::Length(11));
    }
    if app.show_size {
        header_cells.push(Cell::from(Line::from("Size").right_aligned()));
        let max_size_w = app
            .visible_entries
            .iter()
            .map(|e| {
                let (num, unit) = format_size(e.size, e.is_dir);
                num.len() + unit.len()
            })
            .max()
            .unwrap_or(4)
            .max(4) as u16;
        widths.push(Constraint::Length(max_size_w));
    }
    if app.show_ownership {
        header_cells.push(Cell::from("User"));
        let max_user_w = app
            .visible_entries
            .iter()
            .map(|e| e.owner.width())
            .max()
            .unwrap_or(4)
            .clamp(4, 16) as u16;
        widths.push(Constraint::Length(max_user_w));

        header_cells.push(Cell::from("Group"));
        let max_group_w = app
            .visible_entries
            .iter()
            .map(|e| e.group.width())
            .max()
            .unwrap_or(5)
            .clamp(5, 16) as u16;
        widths.push(Constraint::Length(max_group_w));
    }
    let formatted_times = format_visible_times(app);
    if app.show_time {
        header_cells.push(Cell::from(DATE_MODIFIED_HEADER));
        let max_time_w = time_column_width(&formatted_times) as u16;
        widths.push(Constraint::Length(max_time_w));
    }

    header_cells.push(Cell::from("Name"));
    widths.push(Constraint::Min(10));

    let header_row = Row::new(header_cells)
        .style(
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )
        .height(1);

    let rows: Vec<Row> = app
        .visible_entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            build_entry_row(
                entry,
                app,
                theme,
                formatted_times.get(idx).map(String::as_str),
            )
        })
        .collect();

    let empty_hint = if app.visible_entries.is_empty() {
        if app.find_active && app.find_in_flight {
            " (searching…) "
        } else if app.find_active || !app.search_query.is_empty() {
            " (no matching entries) "
        } else {
            " (empty directory) "
        }
    } else {
        ""
    };

    if !show_borders && app.visible_entries.is_empty() {
        let empty = Paragraph::new(Line::from(Span::styled(
            empty_hint,
            Style::default().fg(theme.muted),
        )))
        .style(Style::default().bg(theme.bg).fg(theme.fg));
        frame.render_widget(empty, area);
        return;
    }

    let block = if show_borders {
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border))
            .title(empty_hint)
            .style(Style::default().bg(theme.bg).fg(theme.fg))
    } else {
        Block::default().style(Style::default().bg(theme.bg).fg(theme.fg))
    };

    let inner = block.inner(area);
    let selected_mods = theme.styles.selected_fg;
    let cleared_mods = ENTRY_TEXT_MODIFIERS.difference(selected_mods);
    let table = Table::new(rows, widths.clone())
        .header(header_row)
        .block(block)
        .column_spacing(1)
        .row_highlight_style(
            Style::default()
                .bg(theme.selected_bg)
                .fg(theme.selected_fg)
                .add_modifier(selected_mods)
                .remove_modifier(cleared_mods),
        )
        .highlight_symbol("❯ ");

    frame.render_stateful_widget(table, area, &mut app.table_state);

    // `row_highlight_style` paints `selected_fg` and highlight modifiers across the entire active row,
    // so re-apply the semantic message color (and clear highlight modifiers) onto any visible message slice.
    if let Some(selected_idx) = app.table_state.selected() {
        let offset = app.table_state.offset();
        if selected_idx >= offset {
            let row_y = inner
                .y
                .saturating_add(1)
                .saturating_add((selected_idx - offset) as u16);
            if row_y < inner.y.saturating_add(inner.height) {
                if let Some(entry) = app.visible_entries.get(selected_idx) {
                    if let Some(msg) = app.entry_message(&entry.path) {
                        let sym_w = "❯ ".width() as u16;
                        let cols_area = Rect {
                            x: inner.x.saturating_add(sym_w),
                            y: row_y,
                            width: inner.width.saturating_sub(sym_w),
                            height: 1,
                        };
                        let col_rects = Layout::horizontal(&widths).spacing(1).split(cols_area);
                        if let Some(name_col) = col_rects.last() {
                            let is_selected = app.selected_paths.contains(&entry.path);
                            let clip_mode = app
                                .clipboard
                                .as_ref()
                                .filter(|clip| clip.paths.iter().any(|p| p == &entry.path))
                                .map(|clip| clip.mode);
                            let prefix_w = name_line_marked(
                                entry,
                                app.show_icons,
                                is_selected,
                                clip_mode,
                                None,
                                app.find_rel_dir(&entry.path),
                                theme,
                            )
                            .width() as u16;
                            let msg_x = name_col.x.saturating_add(prefix_w).saturating_add(2);
                            let msg_end = msg_x
                                .saturating_add(msg.text.width() as u16)
                                .min(name_col.x.saturating_add(name_col.width));
                            let fg = entry_message_color(msg.kind, theme);
                            let buf = frame.buffer_mut();
                            for x in msg_x..msg_end {
                                let cell = &mut buf[(x, row_y)];
                                cell.set_fg(fg);
                                cell.modifier.remove(ENTRY_TEXT_MODIFIERS);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn build_entry_row<'a>(
    entry: &FileEntry,
    app: &App,
    theme: &Theme,
    formatted_time: Option<&str>,
) -> Row<'a> {
    let mut cells = Vec::new();

    if app.show_permissions {
        cells.push(Cell::from(permission_line(entry, theme)));
    }
    if app.show_size {
        cells.push(Cell::from(size_line(entry, theme).right_aligned()));
    }
    if app.show_ownership {
        let user_color = if entry.uid == app.current_uid {
            theme.owner_self
        } else {
            theme.owner_other
        };
        cells.push(Cell::from(Span::styled(
            entry.owner.clone(),
            Style::default().fg(user_color),
        )));
        cells.push(Cell::from(Span::styled(
            entry.group.clone(),
            Style::default().fg(theme.group_fg),
        )));
    }
    if app.show_time {
        cells.push(Cell::from(Span::styled(
            formatted_time.unwrap_or("-").to_string(),
            Style::default().fg(theme.date_fg),
        )));
    }

    let is_selected = app.selected_paths.contains(&entry.path);
    let clip_mode = app
        .clipboard
        .as_ref()
        .filter(|clip| clip.paths.iter().any(|p| p == &entry.path))
        .map(|clip| clip.mode);
    let entry_message = app.entry_message(&entry.path);

    cells.push(Cell::from(name_line_marked(
        entry,
        app.show_icons,
        is_selected,
        clip_mode,
        entry_message,
        app.find_rel_dir(&entry.path),
        theme,
    )));
    Row::new(cells)
}

const fn entry_message_color(kind: MessageKind, theme: &Theme) -> Color {
    match kind {
        MessageKind::Success => theme.message_success,
        MessageKind::Alert => theme.message_alert,
    }
}

fn permission_line<'a>(entry: &FileEntry, theme: &Theme) -> Line<'a> {
    let perm = format_permissions(entry.mode, entry.is_dir, entry.is_symlink);
    let spans: Vec<Span<'a>> = perm
        .chars()
        .enumerate()
        .map(|(idx, ch)| {
            let color = match (idx, ch) {
                (0, 'd' | 'l' | 's' | 'p' | 'b' | 'c') => theme.perm_dir,
                (_, 'r') => theme.perm_read,
                (_, 'w') => theme.perm_write,
                (_, 'x') => theme.perm_exec,
                (_, 's' | 'S' | 't' | 'T') => theme.perm_special,
                _ => theme.perm_none,
            };
            Span::styled(ch.to_string(), Style::default().fg(color))
        })
        .collect();
    Line::from(spans)
}

fn size_line<'a>(entry: &FileEntry, theme: &Theme) -> Line<'a> {
    let (num, unit) = format_size(entry.size, entry.is_dir);
    if entry.is_dir {
        Line::from(Span::styled(num, Style::default().fg(theme.muted)))
    } else {
        Line::from(vec![
            Span::styled(num, Style::default().fg(theme.size_number)),
            Span::styled(unit, Style::default().fg(theme.size_unit)),
        ])
    }
}

fn name_line<'a>(entry: &FileEntry, show_icons: bool, theme: &Theme) -> Line<'a> {
    name_line_marked(entry, show_icons, false, None, None, None, theme)
}

fn name_line_marked<'a>(
    entry: &FileEntry,
    show_icons: bool,
    is_selected: bool,
    clip_mode: Option<ClipboardMode>,
    entry_message: Option<&EntryMessage>,
    rel_dir: Option<&str>,
    theme: &Theme,
) -> Line<'a> {
    let icon = get_icon(entry, show_icons);
    let (color, modifiers) = category_color_and_style(entry, icon.category, theme);
    let name_style = Style::default().fg(color).add_modifier(modifiers);

    let mut spans = Vec::new();
    if is_selected {
        spans.push(Span::styled(
            "● ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }
    match clip_mode {
        Some(ClipboardMode::Cut) => {
            spans.push(Span::styled(
                "✂ ",
                Style::default().fg(theme.broken_symlink_fg),
            ));
        }
        Some(ClipboardMode::Copy) => {
            spans.push(Span::styled("+ ", Style::default().fg(theme.exec_fg)));
        }
        None => {}
    }

    if show_icons && !icon.glyph.is_empty() {
        spans.push(Span::styled(
            format!("{} ", icon.glyph),
            Style::default().fg(color),
        ));
    }

    if let Some(dir_prefix) = rel_dir.filter(|d| !d.is_empty()) {
        spans.push(Span::styled(
            dir_prefix.to_string(),
            Style::default().fg(theme.muted),
        ));
    }

    spans.push(Span::styled(entry.name.clone(), name_style));

    if entry.is_symlink {
        if let Some(target) = &entry.symlink_target {
            let arrow_color = if entry.symlink_broken {
                theme.broken_symlink_fg
            } else {
                theme.muted
            };
            let (target_color, target_mods) = if entry.symlink_broken {
                (theme.broken_symlink_fg, theme.styles.broken_symlink_fg)
            } else {
                (theme.symlink_fg, theme.styles.symlink_fg)
            };
            spans.push(Span::styled(" -> ", Style::default().fg(arrow_color)));
            spans.push(Span::styled(
                target.display().to_string(),
                Style::default().fg(target_color).add_modifier(target_mods),
            ));
        }
    }

    if let Some(msg) = entry_message {
        spans.push(Span::styled(
            format!("  {}", msg.text),
            Style::default().fg(entry_message_color(msg.kind, theme)),
        ));
    }

    Line::from(spans)
}

fn category_color_and_style(
    entry: &FileEntry,
    category: IconCategory,
    theme: &Theme,
) -> (Color, Modifier) {
    if entry.symlink_broken {
        return (theme.broken_symlink_fg, theme.styles.broken_symlink_fg);
    }
    if entry.is_hidden && !entry.is_dir {
        return (theme.hidden_fg, theme.styles.hidden_fg);
    }
    match category {
        IconCategory::Directory => (theme.dir_fg, theme.styles.dir_fg),
        IconCategory::Symlink => (theme.symlink_fg, theme.styles.symlink_fg),
        IconCategory::BrokenSymlink => (theme.broken_symlink_fg, theme.styles.broken_symlink_fg),
        IconCategory::Executable => (theme.exec_fg, theme.styles.exec_fg),
        IconCategory::Code => (theme.code_fg, theme.styles.code_fg),
        IconCategory::Config => (theme.config_fg, theme.styles.config_fg),
        IconCategory::Document => (theme.doc_fg, theme.styles.doc_fg),
        IconCategory::Archive => (theme.archive_fg, theme.styles.archive_fg),
        IconCategory::Media => (theme.media_fg, theme.styles.media_fg),
        IconCategory::Regular => (theme.file_fg, theme.styles.file_fg),
    }
}

fn side_pane_block(theme: &Theme, show_borders: bool, title: Option<String>) -> Block<'static> {
    if show_borders {
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border))
            .style(Style::default().bg(theme.bg).fg(theme.fg));
        if let Some(t) = title {
            block = block.title(Span::styled(
                t,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        block
    } else {
        Block::default()
            .borders(Borders::LEFT)
            .border_style(Style::default().fg(theme.border))
            .style(Style::default().bg(theme.bg).fg(theme.fg))
    }
}

fn render_preview(frame: &mut Frame, app: &App, theme: &Theme, area: Rect, show_borders: bool) {
    let block = side_pane_block(theme, show_borders, None);

    #[cfg(feature = "image-preview")]
    if let PreviewData::Image { protocol, .. } = &app.preview_data {
        let hide_kitty_under_modal = app.uses_kitty_graphics()
            && matches!(app.input_mode, InputMode::Help | InputMode::OpenWith);
        if !hide_kitty_under_modal {
            let inner = block.inner(area);
            frame.render_widget(block, area);
            if protocol.needs_placeholder(inner).is_some() {
                let notice = Paragraph::new(Line::from(Span::styled(
                    "Resizing image…",
                    Style::default().fg(theme.muted),
                )));
                frame.render_widget(notice, inner);
            } else {
                frame.render_widget(
                    ratatui_image::Image::new(protocol).allow_clipping(true),
                    inner,
                );
            }
            return;
        }
    }

    let lines: Vec<Line> = match &app.preview_data {
        PreviewData::Empty => vec![Line::from(Span::styled(
            if app.should_show_preview_loading() {
                "Loading preview…"
            } else {
                "No item selected"
            },
            Style::default().fg(theme.muted),
        ))],
        PreviewData::Directory {
            entries,
            total_count,
        } => {
            if entries.is_empty() {
                vec![Line::from(Span::styled(
                    "(empty directory)",
                    Style::default().fg(theme.muted),
                ))]
            } else {
                let mut out: Vec<Line> = entries
                    .iter()
                    .map(|child| name_line(child, app.show_icons, theme))
                    .collect();
                if *total_count > entries.len() {
                    out.push(Line::from(Span::styled(
                        format!("… and {} more items", total_count - entries.len()),
                        Style::default().fg(theme.muted),
                    )));
                }
                out
            }
        }
        PreviewData::Text {
            lines, truncated, ..
        } => {
            if lines.is_empty() {
                vec![Line::from(Span::styled(
                    "(empty file)",
                    Style::default().fg(theme.muted),
                ))]
            } else {
                let mut out: Vec<Line> = lines
                    .iter()
                    .enumerate()
                    .map(|(idx, segments)| {
                        let mut spans = Vec::with_capacity(segments.len() + 1);
                        spans.push(Span::styled(
                            format!("{:>3} ", idx + 1),
                            Style::default().fg(theme.muted),
                        ));
                        for seg in segments {
                            let mut style = Style::default().fg(seg.fg.unwrap_or(theme.fg));
                            if !seg.modifiers.is_empty() {
                                style = style.add_modifier(seg.modifiers);
                            }
                            spans.push(Span::styled(seg.text.clone(), style));
                        }
                        Line::from(spans)
                    })
                    .collect();
                if *truncated {
                    out.push(Line::from(Span::styled(
                        "… (preview truncated)",
                        Style::default().fg(theme.accent),
                    )));
                }
                out
            }
        }
        #[cfg(feature = "image-preview")]
        PreviewData::Image { .. } => Vec::new(),
        PreviewData::Metadata { title, rows, note } => {
            let mut out = vec![Line::from(Span::styled(
                title.clone(),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))];
            let key_width = rows.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
            for (k, v) in rows {
                out.push(Line::from(vec![
                    Span::styled(
                        format!("{k:<key_width$} : "),
                        Style::default().fg(theme.muted),
                    ),
                    Span::styled(v.clone(), Style::default().fg(theme.fg)),
                ]));
            }
            if let Some(msg) = note {
                out.push(Line::from(""));
                out.push(Line::from(Span::styled(
                    msg.clone(),
                    Style::default().fg(theme.code_fg),
                )));
            }
            out
        }
        PreviewData::Binary { size, detail } => {
            let (num, unit) = format_size(*size, false);
            let mut out = vec![
                Line::from(Span::styled(
                    "Binary file",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    format!("Size: {num}{unit} ({size} bytes)"),
                    Style::default().fg(theme.muted),
                )),
            ];
            if let Some(extra) = detail {
                out.push(Line::from(Span::styled(
                    extra.clone(),
                    Style::default().fg(theme.code_fg),
                )));
            }
            out
        }
        PreviewData::Error(msg) => vec![Line::from(Span::styled(
            msg.clone(),
            Style::default().fg(theme.broken_symlink_fg),
        ))],
    };

    let preview = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false })
        .scroll((app.preview_scroll, 0));
    frame.render_widget(preview, area);
}

fn push_metadata_rows(out: &mut Vec<Line<'static>>, rows: &[MetadataRow], theme: &Theme) {
    let key_width = rows.iter().map(|r| r.label.len()).max().unwrap_or(0);
    for row in rows {
        let val_fg = if row.highlight {
            theme.broken_symlink_fg
        } else {
            theme.fg
        };
        out.push(Line::from(vec![
            Span::styled(
                format!(" {:<width$}  ", row.label, width = key_width),
                Style::default().fg(theme.muted),
            ),
            Span::styled(row.value.clone(), Style::default().fg(val_fg)),
        ]));
    }
}

fn render_metadata(frame: &mut Frame, app: &App, theme: &Theme, area: Rect, show_borders: bool) {
    let title = app
        .selected_entry()
        .map(|e| format!(" Metadata: {} ", e.name))
        .unwrap_or_else(|| " Metadata ".to_string());
    let block = side_pane_block(theme, show_borders, Some(title));

    let lines: Vec<Line<'static>> = match &app.metadata_data {
        MetadataData::Empty => vec![Line::from(Span::styled(
            "No item selected",
            Style::default().fg(theme.muted),
        ))],
        MetadataData::Loading(rows) => {
            let mut out = Vec::with_capacity(rows.len() + 2);
            push_metadata_rows(&mut out, rows, theme);
            if !rows.is_empty() {
                out.push(Line::from(""));
            }
            out.push(Line::from(Span::styled(
                " Loading details…",
                Style::default().fg(theme.muted),
            )));
            out
        }
        MetadataData::Entries(rows) => {
            if rows.is_empty() {
                vec![Line::from(Span::styled(
                    " (all metadata fields disabled)",
                    Style::default().fg(theme.muted),
                ))]
            } else {
                let mut out = Vec::with_capacity(rows.len());
                push_metadata_rows(&mut out, rows, theme);
                out
            }
        }
        MetadataData::Error(msg) => vec![Line::from(Span::styled(
            msg.clone(),
            Style::default().fg(theme.broken_symlink_fg),
        ))],
    };

    let pane = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false })
        .scroll((app.preview_scroll, 0));
    frame.render_widget(pane, area);
}

fn format_display_path(path: &Path, home_dir: Option<&Path>) -> String {
    if let Some(home) = home_dir {
        if home.parent().is_some() {
            if let Ok(rel) = path.strip_prefix(home) {
                return if rel.as_os_str().is_empty() {
                    "~".to_string()
                } else {
                    format!("~{}{}", std::path::MAIN_SEPARATOR, rel.display())
                };
            }
        }
    }
    path.display().to_string()
}

fn format_footer_path(path: &Path) -> String {
    #[cfg(windows)]
    let cleaned = PathBuf::from(crate::term_cwd::clean_windows_path(
        &path.to_string_lossy(),
    ));
    #[cfg(windows)]
    let path = cleaned.as_path();

    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from);
    if let Some(home_dir) = home.as_deref() {
        if home_dir.parent().is_some() {
            if path.strip_prefix(home_dir).is_ok() {
                return format_display_path(path, Some(home_dir));
            }
            if let Ok(canon_home) = std::fs::canonicalize(home_dir) {
                #[cfg(windows)]
                let canon_home = PathBuf::from(crate::term_cwd::clean_windows_path(
                    &canon_home.to_string_lossy(),
                ));
                if canon_home != home_dir {
                    return format_display_path(path, Some(&canon_home));
                }
            }
        }
    }
    path.display().to_string()
}

fn truncate_path_left(path: &str, max_width: usize) -> String {
    if path.width() <= max_width {
        return path.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }

    let budget = max_width - 1;
    let mut used = 0_usize;
    let mut start_byte = path.len();
    for (idx, ch) in path.char_indices().rev() {
        let w = ch.width().unwrap_or(0);
        if used + w > budget {
            break;
        }
        used += w;
        start_byte = idx;
    }

    let tail = &path[start_byte..];
    if let Some(sep_idx) = tail.find(['/', '\\']) {
        if sep_idx + 1 < tail.len() {
            return format!("…{}", &tail[sep_idx..]);
        }
    }
    format!("…{tail}")
}

fn render_footer(frame: &mut Frame, app: &App, theme: &Theme, area: Rect, compact: bool) {
    let kb = &app.keybinds;
    let status_line = if app.input_mode == InputMode::Search {
        Line::from(vec![
            Span::styled(
                " / ",
                Style::default()
                    .bg(theme.accent)
                    .fg(theme.selected_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {}▌", app.search_query),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "   ({}: lock filter, {}: clear)",
                    Keybinds::primary_short(&kb.search_confirm),
                    Keybinds::primary_short(&kb.search_cancel),
                ),
                Style::default().fg(theme.muted),
            ),
        ])
    } else if app.input_mode == InputMode::Find {
        let scope = if app.find_respect_gitignore {
            "gitignore"
        } else {
            "all"
        };
        let count_label = if app.find_in_flight {
            format!("searching… {}", app.visible_entries.len())
        } else if app.find_truncated {
            format!("{}+", app.visible_entries.len())
        } else {
            format!("{}", app.visible_entries.len())
        };
        Line::from(vec![
            Span::styled(
                " FIND ",
                Style::default()
                    .bg(theme.accent)
                    .fg(theme.selected_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {}▌", app.find_query),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "   [{count_label} · {scope}]  ({}: lock, {}: ignore, {}: cancel)",
                    Keybinds::primary_short(&kb.find_confirm),
                    Keybinds::primary_short(&kb.find_toggle_ignore),
                    Keybinds::primary_short(&kb.find_cancel),
                ),
                Style::default().fg(theme.muted),
            ),
        ])
    } else if app.input_mode == InputMode::CreateItem {
        let kind_hint = if app.create_input.trim_end().ends_with('/') {
            "folder"
        } else {
            "file (end with / for folder)"
        };
        Line::from(vec![
            Span::styled(
                " NEW ",
                Style::default()
                    .bg(theme.accent)
                    .fg(theme.selected_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {}▌", app.create_input),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "   [{kind_hint}]  ({}: create, {}: cancel)",
                    Keybinds::primary_short(&kb.create_confirm),
                    Keybinds::primary_short(&kb.create_cancel),
                ),
                Style::default().fg(theme.muted),
            ),
        ])
    } else if app.input_mode == InputMode::RenameItem {
        let (before, after) = app.split_rename_input();
        Line::from(vec![
            Span::styled(
                " RENAME ",
                Style::default()
                    .bg(theme.accent)
                    .fg(theme.selected_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {before}"),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "▌",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                after.to_string(),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "   ({}: rename, {}: cancel)",
                    Keybinds::primary_short(&kb.rename_confirm),
                    Keybinds::primary_short(&kb.rename_cancel),
                ),
                Style::default().fg(theme.muted),
            ),
        ])
    } else if app.input_mode == InputMode::ConfirmDelete {
        let target_desc = if app.pending_delete.len() == 1 {
            app.pending_delete[0]
                .file_name()
                .map(|n| format!("'{}'", n.to_string_lossy()))
                .unwrap_or_else(|| "1 item".to_string())
        } else {
            format!("{} items", app.pending_delete.len())
        };
        let confirm_key = Keybinds::primary_short(&kb.confirm_delete);
        let cancel_key = Keybinds::primary_short(&kb.cancel_delete);
        let prompt_keys = if confirm_key == "y" && cancel_key == "n" {
            "(y/N)".to_string()
        } else {
            format!("({confirm_key}/{cancel_key})")
        };
        Line::from(vec![
            Span::styled(
                " DELETE ",
                Style::default()
                    .bg(theme.broken_symlink_fg)
                    .fg(theme.selected_fg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" Permanently delete {target_desc}? {prompt_keys}"),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        let total = app.visible_entries.len();
        let pos = match app.table_state.selected() {
            Some(idx) if total > 0 => format!("[{}/{}]", idx + 1, total),
            _ => format!("[0/{total}]"),
        };

        let mut spans = vec![Span::styled(
            format!(" {pos} "),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )];

        if app.find_active {
            let suffix = if app.find_in_flight {
                "…"
            } else if app.find_truncated {
                "+"
            } else {
                ""
            };
            let label = if app.find_query.is_empty() {
                format!("[find{suffix}] ")
            } else {
                format!("[find: \"{}\"{suffix}] ", app.find_query)
            };
            spans.push(Span::styled(
                label,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        if !app.selected_paths.is_empty() {
            spans.push(Span::styled(
                format!("[{} sel] ", app.selected_paths.len()),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        if let Some(clip) = &app.clipboard {
            let (label, color) = match clip.mode {
                ClipboardMode::Copy => (format!("[{} yanked] ", clip.paths.len()), theme.exec_fg),
                ClipboardMode::Cut => (
                    format!("[{} cut] ", clip.paths.len()),
                    theme.broken_symlink_fg,
                ),
            };
            spans.push(Span::styled(label, Style::default().fg(color)));
        }

        let compact_hints = if compact {
            Some(format!(
                "   {}:Quit(cd)  {}/{}:Quit  {}:Help",
                Keybinds::primary_short(&kb.quit_cd),
                Keybinds::primary_short(&kb.quit),
                Keybinds::primary_short(&kb.cancel),
                Keybinds::primary_short(&kb.toggle_help),
            ))
        } else {
            None
        };

        if let Some(msg) = &app.status_message {
            spans.push(Span::styled(
                msg.clone(),
                Style::default().fg(theme.code_fg),
            ));
        } else {
            let prefix_width: usize = spans.iter().map(|s| s.content.width()).sum();
            let suffix_width: usize = compact_hints.as_deref().map_or(0, UnicodeWidthStr::width);
            let available = usize::from(area.width).saturating_sub(prefix_width + suffix_width);
            let full_path = format_footer_path(&app.current_dir);
            let display_path = truncate_path_left(&full_path, available);
            if !display_path.is_empty() {
                spans.push(Span::styled(
                    display_path,
                    Style::default().fg(theme.footer_fg),
                ));
            }
        }

        if let Some(hints) = compact_hints {
            spans.push(Span::styled(hints, Style::default().fg(theme.muted)));
        }

        Line::from(spans)
    };

    if compact {
        let status_widget = Paragraph::new(status_line)
            .style(Style::default().bg(theme.footer_bg).fg(theme.footer_fg));
        frame.render_widget(status_widget, area);
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let status_widget =
        Paragraph::new(status_line).style(Style::default().bg(theme.footer_bg).fg(theme.footer_fg));
    frame.render_widget(status_widget, rows[0]);

    let hints_text = format!(
        " {}:Quit(cd)  {}/{}:Quit  {}:New  {}:Rename  {}:Sel  {}/{}/{}:Copy/Cut/Paste  {}:Trash  {}:Perm  {}:Meta  {}:Hidden  {}:Theme  {}:Help",
        Keybinds::primary_short(&kb.quit_cd),
        Keybinds::primary_short(&kb.quit),
        Keybinds::primary_short(&kb.cancel),
        Keybinds::primary_short(&kb.create_item),
        Keybinds::primary_short(&kb.rename_item),
        Keybinds::primary_short(&kb.toggle_select),
        Keybinds::primary_short(&kb.yank),
        Keybinds::primary_short(&kb.cut),
        Keybinds::primary_short(&kb.paste),
        Keybinds::primary_short(&kb.trash),
        Keybinds::primary_short(&kb.toggle_permissions),
        Keybinds::primary_short(&kb.toggle_metadata),
        Keybinds::primary_short(&kb.toggle_hidden),
        Keybinds::primary_short(&kb.cycle_theme),
        Keybinds::primary_short(&kb.toggle_help),
    );
    let hints = Paragraph::new(Line::from(Span::styled(
        hints_text,
        Style::default().fg(theme.muted),
    )))
    .style(Style::default().bg(theme.footer_bg));
    frame.render_widget(hints, rows[1]);
}

fn render_help_modal(frame: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let kb = &app.keybinds;
    let modal_width = 72_u16
        .min(area.width.saturating_sub(4))
        .max(area.width.min(20));
    let modal_height = 30_u16
        .min(area.height.saturating_sub(2))
        .max(area.height.min(6));
    let popup_area = centered_rect(modal_width, modal_height, area);

    frame.render_widget(Clear, popup_area);

    let keybinds = [
        (
            format!(
                "{} / {}",
                Keybinds::format_short(&kb.move_down),
                Keybinds::format_short(&kb.move_up),
            ),
            "Scroll down / up",
        ),
        (
            format!(
                "{} / {}",
                Keybinds::format_short(&kb.jump_top),
                Keybinds::format_short(&kb.jump_bottom),
            ),
            "Jump to top / bottom",
        ),
        (
            format!(
                "{} / {}",
                Keybinds::format_short(&kb.page_down),
                Keybinds::format_short(&kb.page_up),
            ),
            "Page down / up",
        ),
        (
            Keybinds::format_short(&kb.open),
            "Open folder or file (default opener)",
        ),
        (
            Keybinds::format_short(&kb.open_with),
            "Open with… (choose opener)",
        ),
        (
            Keybinds::format_short(&kb.open_editor),
            "Open file in $EDITOR",
        ),
        (
            Keybinds::format_short(&kb.go_parent),
            "Go to parent directory",
        ),
        (
            format!(
                "{}   and   {}",
                Keybinds::format_short(&kb.history_back),
                Keybinds::format_short(&kb.history_forward),
            ),
            "History back / forward",
        ),
        (
            format!(
                "{}   and   {}",
                Keybinds::format_short(&kb.jump_home),
                Keybinds::format_short(&kb.refresh),
            ),
            "Jump to home / refresh",
        ),
        (
            Keybinds::format_short(&kb.toggle_select),
            "Toggle selection on current item",
        ),
        (
            format!(
                "{} / {} / {}",
                Keybinds::format_short(&kb.yank),
                Keybinds::format_short(&kb.cut),
                Keybinds::format_short(&kb.paste),
            ),
            "Yank (copy) / cut / paste items",
        ),
        (
            Keybinds::format_short(&kb.copy_path),
            "Copy file path(s) to clipboard",
        ),
        (
            format!(
                "{} / {}",
                Keybinds::format_short(&kb.trash),
                Keybinds::format_short(&kb.permanent_delete),
            ),
            "Move to Trash / permanently delete",
        ),
        (
            Keybinds::format_short(&kb.create_item),
            "Create new file or folder (end with /)",
        ),
        (
            Keybinds::format_short(&kb.rename_item),
            "Rename selected file or folder",
        ),
        (
            Keybinds::format_short(&kb.toggle_hidden),
            "Toggle hidden files & folders",
        ),
        (
            format!(
                "{} / {} / {} / {} / {}",
                Keybinds::primary_short(&kb.toggle_permissions),
                Keybinds::primary_short(&kb.toggle_ownership),
                Keybinds::primary_short(&kb.toggle_time),
                Keybinds::primary_short(&kb.toggle_size),
                Keybinds::primary_short(&kb.toggle_icons),
            ),
            "Toggle perms / owner / time / size / icons",
        ),
        (
            Keybinds::format_short(&kb.toggle_long),
            "Toggle all long metadata columns",
        ),
        (
            format!(
                "{} / {}",
                Keybinds::format_short(&kb.toggle_borders),
                Keybinds::format_short(&kb.toggle_footer),
            ),
            "Toggle borders / footer",
        ),
        (
            Keybinds::format_short(&kb.cycle_theme),
            "Cycle color themes",
        ),
        (
            format!(
                "{} / {} / {}",
                Keybinds::format_short(&kb.cycle_sort),
                Keybinds::format_short(&kb.toggle_reverse_sort),
                Keybinds::format_short(&kb.toggle_dirs_first),
            ),
            "Cycle sort / reverse / dirs-first",
        ),
        (
            Keybinds::format_short(&kb.toggle_preview),
            "Toggle preview pane",
        ),
        (
            Keybinds::format_short(&kb.toggle_metadata),
            "Toggle metadata pane",
        ),
        (
            format!(
                "{} / {}",
                Keybinds::format_short(&kb.preview_scroll_down),
                Keybinds::format_short(&kb.preview_scroll_up),
            ),
            "Scroll preview / metadata down / up",
        ),
        (Keybinds::format_short(&kb.search), "Live filter entries"),
        (
            Keybinds::format_short(&kb.find),
            "Recursive search (subfolders)",
        ),
        (
            Keybinds::format_short(&kb.cancel),
            "Clear selection / filter / find / yank-cut / quit",
        ),
        (
            Keybinds::format_short(&kb.quit_cd),
            "Quit and cd (writes --cwd-file)",
        ),
        (
            Keybinds::format_short(&kb.exit_list),
            "Quit, cd, and list directory contents",
        ),
        (
            Keybinds::format_short(&kb.quit),
            "Quit without changing directory",
        ),
        (Keybinds::format_short(&kb.toggle_help), "Toggle help modal"),
    ];

    let lines: Vec<Line> = keybinds
        .into_iter()
        .map(|(keys, desc)| {
            Line::from(vec![
                Span::styled(
                    format!(" {keys:<30} "),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(desc, Style::default().fg(theme.fg)),
            ])
        })
        .collect();

    let inner_w = popup_area.width.saturating_sub(2).max(1);
    let inner_h = popup_area.height.saturating_sub(2).max(1);
    let total_lines: usize = lines
        .iter()
        .map(|l| l.width().max(1).div_ceil(usize::from(inner_w)))
        .sum();
    let title = format!(
        " lsi Keybinds (press {} or {} to close, {} to quit) ",
        Keybinds::primary_short(&kb.toggle_help),
        Keybinds::primary_short(&kb.close_help),
        Keybinds::primary_short(&kb.quit_cd),
    );
    app.set_help_scroll_bounds(total_lines, inner_h);

    let mut block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.accent));

    if total_lines > usize::from(inner_h) {
        let max_scroll = total_lines.saturating_sub(usize::from(inner_h));
        block = block.title_bottom(format!(
            " ↑/↓ scroll ({}/{}) ",
            usize::from(app.help_scroll) + 1,
            max_scroll + 1
        ));
    }

    let modal = Paragraph::new(lines)
        .block(block)
        .scroll((app.help_scroll, 0))
        .wrap(Wrap { trim: false });

    frame.render_widget(modal, popup_area);
}

fn render_open_with_modal(frame: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let desired_height = u16::try_from(app.open_with_choices.len().max(1).saturating_add(2))
        .unwrap_or(u16::MAX)
        .clamp(3, 16);
    let modal_height = desired_height.min(area.height).max(area.height.min(3));
    let modal_width = 64_u16
        .min(area.width.saturating_sub(4))
        .max(area.width.min(28));
    let popup_area = centered_rect(modal_width, modal_height, area);

    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" Open with… (Enter/1-9: open, Esc: cancel) ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.accent))
        .style(Style::default().bg(theme.bg).fg(theme.fg));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    let visible_count = usize::from(inner.height.max(1));
    let selected = app
        .open_with_selected
        .min(app.open_with_choices.len().saturating_sub(1));
    let offset = if selected >= visible_count {
        selected + 1 - visible_count
    } else {
        0
    };

    let mut lines = Vec::new();
    for (idx, opener) in app
        .open_with_choices
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_count)
    {
        let is_selected = idx == selected;
        let num_label = if idx < 9 {
            format!("[{}]", idx + 1)
        } else {
            "   ".to_string()
        };
        let prefix = if is_selected { "❯ " } else { "  " };
        let desc = opener.desc();

        let base_style = if is_selected {
            Style::default()
                .bg(theme.selected_bg)
                .fg(theme.selected_fg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        let num_style = if is_selected {
            base_style
        } else {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        };

        let spans = vec![
            Span::styled(prefix, num_style),
            Span::styled(format!("{num_label} "), num_style),
            Span::styled(desc.to_string(), base_style),
        ];
        lines.push(Line::from(spans));
    }

    let list = Paragraph::new(lines).style(Style::default().bg(theme.bg).fg(theme.fg));
    frame.render_widget(list, inner);
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Args;
    use crate::config::LoadedConfig;
    use clap::Parser;
    use crossterm::event::{KeyCode, KeyEvent};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::fs;

    #[test]
    fn renders_table_preview_and_help_modal_without_panicking() {
        let base = std::env::temp_dir().join(format!("lsi_ui_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(
            base.join("src/main.rs"),
            "fn main() { println!(\"hi\"); }\n",
        )
        .unwrap();

        let args = Args::try_parse_from([
            "lsi",
            "-l",
            "--preview",
            "--theme",
            "catppuccin",
            base.to_str().unwrap(),
        ])
        .unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        let backend = TestBackend::new(120, 35);
        let mut terminal = Terminal::new(backend).unwrap();

        app.wait_for_preview_for_test(std::time::Duration::from_secs(2));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buf_str = buffer_to_string(&terminal);
        assert!(buf_str.contains("Permissions"));
        assert!(buf_str.contains("Date Modified"));
        assert!(buf_str.contains("Cargo.toml"));
        assert!(!buf_str.contains("Preview:"));
        assert!(buf_str.contains("main.rs"));

        app.handle_key(KeyEvent::from(KeyCode::Char('?')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let help_str = buffer_to_string(&terminal);
        assert!(help_str.contains("lsi Keybinds"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_inline_viewport_standard_and_compact_heights() {
        use ratatui::backend::Backend;
        use ratatui::layout::Position;
        use ratatui::{TerminalOptions, Viewport};

        let base = std::env::temp_dir().join(format!("lsi_inline_ui_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

        // Standard inline viewport (height >= 6) anchored at non-zero cursor row y = 5
        let args = Args::try_parse_from(["lsi", "-n", "12", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        let height = app.desired_inline_height();
        assert_eq!(height, 7);

        let mut backend = TestBackend::new(100, 30);
        backend.set_cursor_position(Position::new(0, 5)).unwrap();
        let mut terminal = Terminal::with_options(
            backend,
            TerminalOptions {
                viewport: Viewport::Inline(height),
            },
        )
        .unwrap();
        assert_eq!(terminal.get_frame().area(), Rect::new(0, 5, 100, 7));

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let out = buffer_to_string(&terminal);
        assert!(out.contains("Cargo.toml"));
        assert!(out.contains("src"));

        // Compact inline viewport (height < 6) anchored at non-zero cursor row y = 4
        let compact_args =
            Args::try_parse_from(["lsi", "-n", "5", base.to_str().unwrap()]).unwrap();
        let mut compact_app = App::new_with_config(compact_args, LoadedConfig::default()).unwrap();
        let compact_h = compact_app.desired_inline_height();
        assert_eq!(compact_h, 4);

        let mut compact_backend = TestBackend::new(100, 20);
        compact_backend
            .set_cursor_position(Position::new(0, 4))
            .unwrap();
        let mut compact_terminal = Terminal::with_options(
            compact_backend,
            TerminalOptions {
                viewport: Viewport::Inline(compact_h),
            },
        )
        .unwrap();
        assert_eq!(compact_terminal.get_frame().area(), Rect::new(0, 4, 100, 4));

        compact_terminal
            .draw(|frame| draw(frame, &mut compact_app))
            .unwrap();
        let compact_out = buffer_to_string(&compact_terminal);
        assert!(compact_out.contains("Cargo.toml"));
        assert!(compact_out.contains("?:Help"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_without_borders_and_without_footer() {
        let base = std::env::temp_dir().join(format!("lsi_noborder_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

        let args =
            Args::try_parse_from(["lsi", "--no-borders", "--no-footer", base.to_str().unwrap()])
                .unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        assert!(!app.show_borders);
        assert!(!app.show_footer);
        assert_eq!(app.desired_inline_height(), 3);

        let backend = TestBackend::new(80, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let out = buffer_to_string(&terminal);
        assert!(out.contains("Cargo.toml"));
        assert!(out.contains("src"));
        assert!(!out.contains('╭'));
        assert!(!out.contains('╰'));
        assert!(!out.contains("?:Help"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_selection_clipboard_and_confirm_delete_prompt() {
        use crossterm::event::KeyModifiers;

        let base = std::env::temp_dir().join(format!("lsi_ops_ui_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

        let args = Args::try_parse_from(["lsi", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // Multi-select first item ('src') with Space
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        let backend = TestBackend::new(100, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let sel_out = buffer_to_string(&terminal);
        assert!(sel_out.contains("● "));
        assert!(sel_out.contains("[1 sel]"));

        // Yank with 'y' shows '+' marker and '[1 yanked]' badge
        app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let yank_out = buffer_to_string(&terminal);
        assert!(yank_out.contains("+ "));
        assert!(yank_out.contains("[1 yanked]"));

        // Shift+Delete renders permanent delete confirmation prompt
        app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let del_out = buffer_to_string(&terminal);
        assert!(del_out.contains("DELETE"));
        assert!(del_out.contains("Permanently delete"));
        assert!(del_out.contains("(y/N)"));

        // Cancel delete and open NEW creation prompt via 'a'
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        app.handle_key(KeyEvent::from(KeyCode::Char('a')));
        app.handle_key(KeyEvent::from(KeyCode::Char('d')));
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let new_out = buffer_to_string(&terminal);
        assert!(new_out.contains("NEW"));
        assert!(new_out.contains("d/"));
        assert!(new_out.contains("[folder]"));

        // Cancel create and open RENAME prompt prefilled with highlighted 'Cargo.toml'
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        app.handle_key(KeyEvent::from(KeyCode::Char('r')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let rename_out = buffer_to_string(&terminal);
        assert!(rename_out.contains("RENAME"));
        assert!(rename_out.contains("Cargo.toml▌"));
        assert!(rename_out.contains("(Enter: rename, Esc: cancel)"));

        // Moving cursor left places '▌' before 'toml'
        for _ in 0..4 {
            app.handle_key(KeyEvent::from(KeyCode::Left));
        }
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let cursor_out = buffer_to_string(&terminal);
        assert!(cursor_out.contains("Cargo.▌toml"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_custom_keybinds_in_footer_and_help_modal() {
        use crate::config::LoadedConfig;

        let base =
            std::env::temp_dir().join(format!("lsi_custom_kb_ui_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

        let keybinds = Keybinds::from_toml_str(
            r#"
rename_item = "F2"
toggle_help = "F1"
"#,
        )
        .unwrap();
        let loaded = LoadedConfig {
            keybinds,
            ..LoadedConfig::default()
        };
        let args = Args::try_parse_from(["lsi", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, loaded).unwrap();

        let backend = TestBackend::new(140, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let footer_out = buffer_to_string(&terminal);
        assert!(footer_out.contains("F2:Rename"));
        assert!(footer_out.contains("F1:Help"));

        app.handle_key(KeyEvent::from(KeyCode::F(1)));
        assert_eq!(app.input_mode, InputMode::Help);
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let help_out = buffer_to_string(&terminal);
        assert!(help_out.contains("F2"));
        assert!(help_out.contains("F1"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_highlighted_text_and_image_preview_without_panicking() {
        let base =
            std::env::temp_dir().join(format!("lsi_real_preview_ui_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(
            base.join("demo.rs"),
            "pub fn hello() -> &'static str {\n    \"world\"\n}\n",
        )
        .unwrap();

        #[cfg(feature = "image-preview")]
        {
            let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
                image::ImageBuffer::from_pixel(16, 12, image::Rgba([20, 180, 90, 255]));
            img.save(base.join("sample.png")).unwrap();
        }

        let args = Args::try_parse_from(["lsi", "--preview", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        let backend = TestBackend::new(120, 25);
        let mut terminal = Terminal::new(backend).unwrap();

        // First draw sets preview area while worker loads demo.rs
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        app.wait_for_preview_for_test(std::time::Duration::from_secs(2));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let code_out = buffer_to_string(&terminal);
        assert!(!code_out.contains("Preview:"));
        assert!(code_out.contains("hello"));

        #[cfg(feature = "image-preview")]
        {
            app.move_selection(1);
            assert_eq!(app.selected_entry().unwrap().name, "sample.png");
            app.wait_for_preview_for_test(std::time::Duration::from_secs(2));
            terminal.draw(|frame| draw(frame, &mut app)).unwrap();
            let img_out = buffer_to_string(&terminal);
            assert!(img_out.contains("sample.png"));
            assert!(!img_out.contains("Preview:"));
            assert!(matches!(
                app.preview_data,
                PreviewData::Image {
                    width: 16,
                    height: 12,
                    ..
                }
            ));
        }

        app.preview_data = PreviewData::Metadata {
            title: "Video file".to_string(),
            rows: vec![
                ("Format".to_string(), "MP4".to_string()),
                ("Resolution".to_string(), "1920×1080".to_string()),
            ],
            note: Some("Install ffmpeg".to_string()),
        };
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let meta_out = buffer_to_string(&terminal);
        assert!(meta_out.contains("Video file"));
        assert!(meta_out.contains("1920×1080"));
        assert!(meta_out.contains("Install ffmpeg"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn write_listing_outputs_all_entries_beyond_max_rows_without_chrome_or_markers() {
        let base = std::env::temp_dir().join(format!("lsi_list_on_exit_ui_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src/main.rs"), "fn main() {}\n").unwrap();
        for idx in 1..=10 {
            fs::write(base.join(format!("file_{idx:02}.txt")), "hello\n").unwrap();
        }

        let args = Args::try_parse_from([
            "lsi",
            "-l",
            "--preview",
            "--list-on-exit",
            "-n",
            "4",
            base.to_str().unwrap(),
        ])
        .unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        assert_eq!(app.on_exit, crate::config::ExitBehavior::List);
        assert_eq!(app.max_rows, 4);
        assert_eq!(app.visible_entries.len(), 11);

        let initial_backend = TestBackend::new(100, app.desired_inline_height());
        let mut initial_terminal = Terminal::new(initial_backend).unwrap();
        initial_terminal
            .draw(|frame| draw(frame, &mut app))
            .unwrap();
        app.wait_for_preview_for_test(std::time::Duration::from_secs(2));

        // Populate clipboard, multi-select marker, and help modal before clean exit
        app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        app.handle_key(KeyEvent::from(KeyCode::Char('?')));

        app.prepare_list_on_exit();

        let mut raw_buf = Vec::new();
        write_listing(&app, &mut raw_buf).unwrap();
        let raw_out = String::from_utf8(raw_buf).unwrap();
        assert!(raw_out.contains("\x1b["));

        let out = strip_ansi(&raw_out);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 12); // 1 header row + all 11 entries
        assert!(lines[0].contains("Permissions"));
        assert!(lines[0].contains("Size"));
        assert!(lines[0].contains("User"));
        assert!(lines[0].contains("Group"));
        assert!(lines[0].contains("Date Modified"));
        assert!(lines[0].contains("Name"));

        assert!(out.contains("src"));
        for idx in 1..=10 {
            assert!(
                out.contains(&format!("file_{idx:02}.txt")),
                "missing file_{idx:02}.txt in output"
            );
        }

        assert!(!out.contains('❯'));
        assert!(!out.contains("main.rs"));
        assert!(!out.contains('╭'));
        assert!(!out.contains('╰'));
        assert!(!out.contains('│'));
        assert!(!out.contains("?:Help"));
        assert!(!out.contains("[0/"));
        assert!(!out.contains("[1/"));
        assert!(!out.contains("lsi Keybinds"));
        assert!(!out.contains("● "));
        assert!(!out.contains("+ "));

        // Empty directory still renders cleanly
        let empty_dir = base.join("empty_sub");
        fs::create_dir_all(&empty_dir).unwrap();
        let empty_args =
            Args::try_parse_from(["lsi", "--list-on-exit", empty_dir.to_str().unwrap()]).unwrap();
        let empty_app = App::new_with_config(empty_args, LoadedConfig::default()).unwrap();
        let mut empty_buf = Vec::new();
        write_listing(&empty_app, &mut empty_buf).unwrap();
        let empty_out = strip_ansi(&String::from_utf8(empty_buf).unwrap());
        assert_eq!(empty_out.trim(), "(empty directory)");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_custom_entry_styles_highlight_override_and_list_on_exit_ansi() {
        use crate::theme::Theme;

        let base = std::env::temp_dir().join(format!("lsi_styled_ui_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("README.md"), "# docs\n").unwrap();
        fs::write(base.join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(base.join("datafile"), "plain\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/nonexistent/missing_target", base.join("broken_link"))
            .unwrap();

        let custom_theme = Theme::from_toml_str(
            r##"
            selected_fg = ["#ffffff", "regular"]
            dir_fg = ["#89b4fa", "regular"]
            doc_fg = ["#61afef", "underlined"]
            code_fg = ["#e5c07b", "bold", "italic"]
            file_fg = ["#dce0e8", "barred"]
            broken_symlink_fg = ["#f38ba8", "barred"]
        "##,
        )
        .unwrap();

        let loaded = LoadedConfig {
            custom_theme: Some(custom_theme),
            custom_theme_name: Some("styled".to_string()),
            ..LoadedConfig::default()
        };
        let args = Args::try_parse_from([
            "lsi",
            "--theme",
            "styled",
            "--no-borders",
            "--no-footer",
            base.to_str().unwrap(),
        ])
        .unwrap();
        let mut app = App::new_with_config(args, loaded).unwrap();

        // Select 'src' initially (row 0), leaving file entries unselected so we inspect their own styles
        assert_eq!(app.selected_entry().unwrap().name, "src");

        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let find_row_with = |term: &Terminal<TestBackend>, needle: &str| -> u16 {
            let buf = term.backend().buffer();
            for y in 0..buf.area.height {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                if row.contains(needle) {
                    return y;
                }
            }
            panic!("could not find row containing '{needle}'");
        };

        let find_substr_x = |term: &Terminal<TestBackend>, y: u16, needle: &str| -> u16 {
            let buf = term.backend().buffer();
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            let byte_pos = row.find(needle).unwrap();
            row[..byte_pos].chars().count() as u16
        };

        // Unselected README.md -> UNDERLINED; icon & size remain unstyled
        let doc_y = find_row_with(&terminal, "README.md");
        let doc_x = find_substr_x(&terminal, doc_y, "README.md");
        let buf = terminal.backend().buffer();
        assert_eq!(buf[(doc_x, doc_y)].modifier, Modifier::UNDERLINED);
        // Size column cell (at x=0) and icon cell (before filename) stay unstyled
        assert_eq!(buf[(0, doc_y)].modifier, Modifier::empty());
        assert_eq!(buf[(doc_x - 2, doc_y)].modifier, Modifier::empty());

        // Unselected main.rs -> BOLD | ITALIC
        let code_y = find_row_with(&terminal, "main.rs");
        let code_x = find_substr_x(&terminal, code_y, "main.rs");
        assert_eq!(
            buf[(code_x, code_y)].modifier,
            Modifier::BOLD | Modifier::ITALIC
        );

        // Unselected datafile -> CROSSED_OUT
        let file_y = find_row_with(&terminal, "datafile");
        let file_x = find_substr_x(&terminal, file_y, "datafile");
        assert_eq!(buf[(file_x, file_y)].modifier, Modifier::CROSSED_OUT);

        #[cfg(unix)]
        {
            let link_y = find_row_with(&terminal, "broken_link");
            let link_x = find_substr_x(&terminal, link_y, "broken_link");
            let arrow_x = find_substr_x(&terminal, link_y, "->");
            let target_x = find_substr_x(&terminal, link_y, "missing_target");
            assert_eq!(buf[(link_x, link_y)].modifier, Modifier::CROSSED_OUT);
            assert_eq!(buf[(arrow_x, link_y)].modifier, Modifier::empty());
            assert_eq!(buf[(target_x, link_y)].modifier, Modifier::CROSSED_OUT);
        }

        // Move selection to 'datafile' and verify selected_fg ("regular") overrides CROSSED_OUT
        let datafile_idx = app
            .visible_entries
            .iter()
            .position(|e| e.name == "datafile")
            .unwrap();
        app.move_selection(datafile_idx as isize);
        assert_eq!(app.selected_entry().unwrap().name, "datafile");
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buf_after = terminal.backend().buffer();
        let file_y2 = find_row_with(&terminal, "datafile");
        let file_x2 = find_substr_x(&terminal, file_y2, "datafile");
        assert_eq!(buf_after[(file_x2, file_y2)].modifier, Modifier::empty());

        // Unselected 'src' keeps dir_fg ("regular") -> Modifier::empty()
        let src_y = find_row_with(&terminal, "src");
        let src_x = find_substr_x(&terminal, src_y, "src");
        assert_eq!(buf_after[(src_x, src_y)].modifier, Modifier::empty());

        // Switch selected_fg to italic and verify highlight overrides BOLD|UNDERLINED|CROSSED_OUT with ITALIC
        app.custom_theme.as_mut().unwrap().styles.selected_fg = Modifier::ITALIC;
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buf_italic = terminal.backend().buffer();
        assert_eq!(buf_italic[(file_x2, file_y2)].modifier, Modifier::ITALIC);

        // Verify write_listing emits ANSI SGR codes including CrossedOut (\x1b[9m)
        let mut raw_buf = Vec::new();
        write_listing(&app, &mut raw_buf).unwrap();
        let raw_out = String::from_utf8(raw_buf).unwrap();
        assert!(
            raw_out.contains("\x1b[9m"),
            "missing SGR CrossedOut in {raw_out:?}"
        );
        assert!(
            raw_out.contains("\x1b[4m"),
            "missing SGR Underlined in {raw_out:?}"
        );
        assert!(
            raw_out.contains("\x1b[3m"),
            "missing SGR Italic in {raw_out:?}"
        );
        assert!(
            raw_out.contains("\x1b[1m"),
            "missing SGR Bold in {raw_out:?}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_open_with_modal_for_file_and_directory() {
        use crate::openers::{OpenConfig, OpenRule, OpenerSpec, Openers, UseList};
        use std::collections::HashMap;

        let base = std::env::temp_dir().join(format!("lsi_open_with_ui_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("docs")).unwrap();
        fs::write(base.join("guide.pdf"), "%PDF-1.4\n").unwrap();

        let mut opener_map = HashMap::new();
        opener_map.insert(
            "pdf".to_string(),
            vec![OpenerSpec {
                run: "zathura %s1".to_string(),
                block: false,
                orphan: true,
                desc: Some("Zathura".to_string()),
                for_os: None,
            }],
        );
        let open_cfg = OpenConfig {
            prepend_rules: vec![OpenRule {
                url: Some("*.pdf".to_string()),
                mime: None,
                use_openers: UseList::Multiple(vec!["pdf".to_string(), "open".to_string()]),
            }],
            rules: None,
            append_rules: Vec::new(),
        };
        let (openers, warnings) = Openers::from_config(&opener_map, &open_cfg);
        assert!(warnings.is_empty());

        let loaded = LoadedConfig {
            openers,
            ..LoadedConfig::default()
        };
        let args = Args::try_parse_from(["lsi", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, loaded).unwrap();

        // Highlight guide.pdf (index 1 after docs/) and open modal via 'O'
        app.move_selection(1);
        assert_eq!(app.selected_entry().unwrap().name, "guide.pdf");
        app.handle_key(KeyEvent::from(KeyCode::Char('O')));
        assert_eq!(app.input_mode, InputMode::OpenWith);

        let backend = TestBackend::new(100, app.desired_inline_height().max(8));
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let out = buffer_to_string(&terminal);
        assert!(out.contains("Open with… (Enter/1-9: open, Esc: cancel)"));
        assert!(out.contains("[1] Zathura"));
        assert!(!out.contains("zathura %s1"));
        assert!(!out.contains(" — "));
        assert!(out.contains("[2] Open (system)"));

        // Verify modal wraps 2 choices tightly (top border + 2 rows + bottom border = 4 rows)
        let lines: Vec<&str> = out.lines().collect();
        let top_y = lines
            .iter()
            .position(|l| l.contains("Open with… (Enter/1-9: open, Esc: cancel)"))
            .unwrap();
        assert!(lines[top_y + 1].contains("[1] Zathura"));
        assert!(lines[top_y + 2].contains("[2] Open (system)"));
        assert!(lines[top_y + 3].contains('╰'));

        // Close via Esc, move to 'docs', open via Shift+Enter
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);
        app.select_first();
        assert_eq!(app.selected_entry().unwrap().name, "docs");
        app.handle_key(KeyEvent::new(
            KeyCode::Enter,
            crossterm::event::KeyModifiers::SHIFT,
        ));
        assert_eq!(app.input_mode, InputMode::OpenWith);
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let dir_out = buffer_to_string(&terminal);
        assert!(dir_out.contains("Open with… (Enter/1-9: open, Esc: cancel)"));
        assert!(dir_out.contains("[1] Open (system)"));
        assert!(dir_out.contains("[2] Edit ($EDITOR)"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_inline_entry_messages_after_name_with_theme_colors_separate_from_markers() {
        use crate::theme::Theme;

        let base =
            std::env::temp_dir().join(format!("lsi_entry_msg_ui_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("alpha.txt"), "a\n").unwrap();
        fs::write(base.join("beta.txt"), "b\n").unwrap();

        let custom_theme = Theme::from_toml_str(
            r##"
            message_success = "#22cc66"
            message_alert = "#ee4455"
        "##,
        )
        .unwrap();
        let loaded = LoadedConfig {
            custom_theme: Some(custom_theme),
            custom_theme_name: Some("msg-theme".to_string()),
            ..LoadedConfig::default()
        };
        let args = Args::try_parse_from([
            "lsi",
            "--theme",
            "msg-theme",
            "--no-borders",
            "--no-footer",
            "--no-icons",
            base.to_str().unwrap(),
        ])
        .unwrap();
        let mut app = App::new_with_config(args, loaded).unwrap();

        let alpha = fs::canonicalize(base.join("alpha.txt")).unwrap();
        let beta = fs::canonicalize(base.join("beta.txt")).unwrap();

        // Mark alpha as yanked (+ ) AND copied (✓ path copied), while selected on row 0
        app.clipboard = Some(crate::app::Clipboard {
            mode: ClipboardMode::Copy,
            paths: vec![alpha.clone()],
        });
        app.set_entry_message(
            alpha,
            MessageKind::Success,
            "✓ path copied",
            Some(std::time::Duration::from_secs(5)),
        );
        app.set_entry_message(
            beta,
            MessageKind::Alert,
            "✗ copy failed",
            Some(std::time::Duration::from_secs(5)),
        );

        let backend = TestBackend::new(100, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buf = terminal.backend().buffer();

        let find_cell_x = |y: u16, needle: &str| -> u16 {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            let byte_pos = row.find(needle).unwrap();
            unicode_width::UnicodeWidthStr::width(&row[..byte_pos]) as u16
        };

        let active_theme = app.theme();
        let alpha_y = (0..buf.area.height)
            .find(|&y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.contains("alpha.txt")
            })
            .unwrap();
        let plus_x = find_cell_x(alpha_y, "+ ");
        let alpha_x = find_cell_x(alpha_y, "alpha.txt");
        let ok_msg_x = find_cell_x(alpha_y, "✓ path copied");
        assert!(plus_x < alpha_x);
        assert!(alpha_x < ok_msg_x);
        assert_eq!(buf[(alpha_x, alpha_y)].fg, active_theme.selected_fg);
        assert_eq!(buf[(ok_msg_x, alpha_y)].fg, Color::Rgb(0x22, 0xcc, 0x66));
        assert_eq!(buf[(ok_msg_x, alpha_y)].bg, active_theme.selected_bg);
        assert_eq!(buf[(ok_msg_x, alpha_y)].modifier, Modifier::empty());

        let beta_y = (0..buf.area.height)
            .find(|&y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.contains("beta.txt")
            })
            .unwrap();
        let beta_x = find_cell_x(beta_y, "beta.txt");
        let err_msg_x = find_cell_x(beta_y, "✗ copy failed");
        assert!(beta_x < err_msg_x);
        assert_eq!(buf[(err_msg_x, beta_y)].fg, Color::Rgb(0xee, 0x44, 0x55));

        // Verify offset calculation remains accurate with borders and all (-l) metadata columns enabled
        app.show_borders = true;
        app.show_permissions = true;
        app.show_ownership = true;
        app.show_time = true;
        app.show_size = true;
        let bordered_backend = TestBackend::new(140, 10);
        let mut bordered_terminal = Terminal::new(bordered_backend).unwrap();
        bordered_terminal
            .draw(|frame| draw(frame, &mut app))
            .unwrap();
        let bordered_buf = bordered_terminal.backend().buffer();
        let bordered_alpha_y = (0..bordered_buf.area.height)
            .find(|&y| {
                let row: String = (0..bordered_buf.area.width)
                    .map(|x| bordered_buf[(x, y)].symbol())
                    .collect();
                row.contains("alpha.txt")
            })
            .unwrap();
        let bordered_row: String = (0..bordered_buf.area.width)
            .map(|x| bordered_buf[(x, bordered_alpha_y)].symbol())
            .collect();
        let bordered_ok_byte = bordered_row.find("✓ path copied").unwrap();
        let bordered_ok_x =
            unicode_width::UnicodeWidthStr::width(&bordered_row[..bordered_ok_byte]) as u16;
        assert_eq!(
            bordered_buf[(bordered_ok_x, bordered_alpha_y)].fg,
            Color::Rgb(0x22, 0xcc, 0x66)
        );
        assert_eq!(
            bordered_buf[(bordered_ok_x, bordered_alpha_y)].bg,
            active_theme.selected_bg
        );
        assert_eq!(
            bordered_buf[(bordered_ok_x, bordered_alpha_y)].modifier,
            Modifier::empty()
        );

        // --list-on-exit output omits transient inline entry messages
        let mut raw_buf = Vec::new();
        write_listing(&app, &mut raw_buf).unwrap();
        let stripped = strip_ansi(&String::from_utf8(raw_buf).unwrap());
        assert!(!stripped.contains("✓ path copied"));
        assert!(!stripped.contains("✗ copy failed"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn date_modified_column_sizes_dynamically_with_uniform_column_spacing() {
        use std::time::{Duration, SystemTime};

        let base = std::env::temp_dir().join(format!("lsi_date_col_width_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("alpha.txt"), "hello\n").unwrap();

        let args = Args::try_parse_from([
            "lsi",
            "-l",
            "--no-icons",
            "--no-borders",
            "--no-footer",
            base.to_str().unwrap(),
        ])
        .unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // 1. Short timestamp ("2 mins ago", 10 chars < 13-char "Date Modified" header)
        app.visible_entries[0].modified = Some(SystemTime::now() - Duration::from_secs(120));

        let backend = TestBackend::new(120, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let tui_out = buffer_to_string(&terminal);
        let tui_lines: Vec<&str> = tui_out.lines().collect();
        assert!(tui_lines[0].contains("Permissions Size "));
        assert!(tui_lines[0].contains("Date Modified Name"));
        assert!(!tui_lines[0].contains("Date Modified  Name"));
        assert!(tui_lines[1].contains("2 mins ago    alpha.txt"));

        let mut list_buf = Vec::new();
        write_listing(&app, &mut list_buf).unwrap();
        let list_out = strip_ansi(&String::from_utf8(list_buf).unwrap());
        let list_lines: Vec<&str> = list_out.lines().collect();
        assert!(list_lines[0].contains("Permissions Size "));
        assert!(list_lines[0].contains("Date Modified Name"));
        assert!(!list_lines[0].contains("Date Modified  Name"));
        assert!(list_lines[1].contains("2 mins ago    alpha.txt"));

        // 2. Wide timestamp ("2 days ago HH:MM", 16 chars > 13-char header) expands cleanly with 1-space gap
        let two_days_ts = Some(SystemTime::now() - Duration::from_secs(2 * 86_400));
        let expected_ts = format_time(two_days_ts);
        assert_eq!(expected_ts.width(), 16);
        app.visible_entries[0].modified = two_days_ts;

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let wide_tui = buffer_to_string(&terminal);
        let wide_tui_lines: Vec<&str> = wide_tui.lines().collect();
        assert!(wide_tui_lines[0].contains("Date Modified    Name"));
        assert!(wide_tui_lines[1].contains(&format!("{expected_ts} alpha.txt")));
        assert!(!wide_tui_lines[1].contains(&format!("{expected_ts}  alpha.txt")));

        let mut wide_list_buf = Vec::new();
        write_listing(&app, &mut wide_list_buf).unwrap();
        let wide_list = strip_ansi(&String::from_utf8(wide_list_buf).unwrap());
        let wide_list_lines: Vec<&str> = wide_list.lines().collect();
        assert!(wide_list_lines[0].contains("Date Modified    Name"));
        assert!(wide_list_lines[1].contains(&format!("{expected_ts} alpha.txt")));
        assert!(!wide_list_lines[1].contains(&format!("{expected_ts}  alpha.txt")));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn renders_metadata_pane_footer_hint_and_help_modal() {
        let base = std::env::temp_dir().join(format!("lsi_ui_meta_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("note.txt"), "hello\nworld\n").unwrap();

        let args = Args::try_parse_from(["lsi", "--metadata", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        let backend = TestBackend::new(110, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let meta_out = buffer_to_string(&terminal);
        assert!(meta_out.contains("Metadata: note.txt"));
        assert!(meta_out.contains("Text File"));
        assert!(meta_out.contains("2 (LF)"));
        assert!(meta_out.contains("m:Meta"));

        app.handle_key(KeyEvent::from(KeyCode::Char('?')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let help_out = buffer_to_string(&terminal);
        assert!(help_out.contains("Toggle metadata pane"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn help_modal_scrolls_on_short_viewport() {
        let base = std::env::temp_dir().join(format!("lsi_ui_help_scroll_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("a.txt"), "hi\n").unwrap();

        let args = Args::try_parse_from(["lsi", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        app.handle_key(KeyEvent::from(KeyCode::Char('?')));

        let backend = TestBackend::new(80, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let top_out = buffer_to_string(&terminal);
        assert!(top_out.contains("scroll (1/"));
        assert!(!top_out.contains("Toggle help modal"));

        app.handle_key(KeyEvent::from(KeyCode::Char('G')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let bottom_out = buffer_to_string(&terminal);
        assert!(bottom_out.contains("Toggle help modal"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn side_pane_expands_to_60_percent_when_metadata_columns_hidden() {
        let base = std::env::temp_dir().join(format!("lsi_ui_split_ratio_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("a.txt"), "hello\n").unwrap();

        let args = Args::try_parse_from(["lsi", "--preview", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        let backend = TestBackend::new(100, 20);
        let mut terminal = Terminal::new(backend).unwrap();

        // Default has Size visible -> 60% table / 40% side pane (border starts at column 60)
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert_eq!(terminal.backend().buffer()[(60, 0)].symbol(), "╭");

        // Toggle 'L' on (all 4 metadata columns visible) -> still 60% / 40%
        app.handle_key(KeyEvent::from(KeyCode::Char('L')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert_eq!(terminal.backend().buffer()[(60, 0)].symbol(), "╭");

        // Toggle 'L' off (all metadata columns hidden) -> 40% table / 60% side pane
        app.handle_key(KeyEvent::from(KeyCode::Char('L')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert_eq!(terminal.backend().buffer()[(40, 0)].symbol(), "╭");

        // Same 40% / 60% split applies when switching to Metadata pane (`m`)
        app.handle_key(KeyEvent::from(KeyCode::Char('m')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert_eq!(terminal.backend().buffer()[(40, 0)].symbol(), "╭");

        // Re-enabling a single metadata column (`S`) restores 60% / 40%
        app.handle_key(KeyEvent::from(KeyCode::Char('S')));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert_eq!(terminal.backend().buffer()[(60, 0)].symbol(), "╭");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn formats_footer_display_path_with_tilde_and_boundaries() {
        let home = PathBuf::from("/home/alice");
        assert_eq!(format_display_path(&home, Some(&home)), "~");

        let sub = home.join("Projects").join("lsi");
        assert_eq!(
            format_display_path(&sub, Some(&home)),
            format!(
                "~{}{}",
                std::path::MAIN_SEPARATOR,
                PathBuf::from("Projects").join("lsi").display()
            )
        );

        let sibling = PathBuf::from("/home/alice2/foo");
        assert_eq!(
            format_display_path(&sibling, Some(&home)),
            sibling.display().to_string()
        );

        let etc_ssh = PathBuf::from("/etc/ssh");
        assert_eq!(
            format_display_path(&etc_ssh, Some(&home)),
            etc_ssh.display().to_string()
        );

        let usr_7zip = PathBuf::from("/usr/lib/7zip");
        assert_eq!(
            format_display_path(&usr_7zip, Some(&home)),
            usr_7zip.display().to_string()
        );

        let root = PathBuf::from("/");
        assert_eq!(
            format_display_path(&root, Some(&home)),
            root.display().to_string()
        );
        assert_eq!(
            format_display_path(&etc_ssh, None),
            etc_ssh.display().to_string()
        );
        assert_eq!(
            format_display_path(&etc_ssh, Some(&root)),
            etc_ssh.display().to_string()
        );
    }

    #[test]
    fn footer_displays_current_folder_and_preserves_status_notifications() {
        let base = std::env::temp_dir().join(format!("lsi_ui_footer_path_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("hello.txt"), "hello\n").unwrap();

        let args = Args::try_parse_from(["lsi", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        app.status_message = None;

        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).unwrap();

        let row_text = |term: &Terminal<TestBackend>, y: u16| -> String {
            let buf = term.backend().buffer();
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        };

        let expected_path = format_footer_path(&app.current_dir);

        // Normal state: footer status line (y = 10) shows current folder, not entry perms
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let status_row = row_text(&terminal, 10);
        assert!(status_row.contains(&expected_path));
        assert!(!status_row.contains("-rw-"));

        // Action notification state: status_message replaces path while active
        app.status_message = Some("Copied 1 item".to_string());
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let notif_row = row_text(&terminal, 10);
        assert!(notif_row.contains("Copied 1 item"));

        // Empty directory still renders [0/0] and current folder
        let empty_dir = base.join("empty");
        fs::create_dir_all(&empty_dir).unwrap();
        let empty_args = Args::try_parse_from(["lsi", empty_dir.to_str().unwrap()]).unwrap();
        let mut empty_app = App::new_with_config(empty_args, LoadedConfig::default()).unwrap();
        empty_app.status_message = None;
        let expected_empty_path = format_footer_path(&empty_app.current_dir);

        terminal.draw(|frame| draw(frame, &mut empty_app)).unwrap();
        let empty_row = row_text(&terminal, 10);
        assert!(empty_row.contains("[0/0]"));
        assert!(empty_row.contains(&expected_empty_path));

        // Narrow terminal left-truncates long nested path and preserves the leaf folder
        let deep_dir = base
            .join("very-long-parent-segment")
            .join("another-long-segment")
            .join("target-leaf");
        fs::create_dir_all(&deep_dir).unwrap();
        let deep_args = Args::try_parse_from(["lsi", deep_dir.to_str().unwrap()]).unwrap();
        let mut deep_app = App::new_with_config(deep_args, LoadedConfig::default()).unwrap();
        deep_app.status_message = None;
        let mut narrow_term = Terminal::new(TestBackend::new(34, 12)).unwrap();
        narrow_term.draw(|frame| draw(frame, &mut deep_app)).unwrap();
        let narrow_row = row_text(&narrow_term, 10);
        assert!(narrow_row.contains('…'));
        assert!(narrow_row.contains("target-leaf"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn truncates_long_footer_paths_from_the_left() {
        let short = "~/Projects/lsi";
        assert_eq!(truncate_path_left(short, 40), short);
        assert_eq!(truncate_path_left(short, short.width()), short);
        assert_eq!(truncate_path_left(short, 0), "");
        assert_eq!(truncate_path_left(short, 1), "…");

        let deep = "~/Projects/org/monorepo/packages/web/src/components";
        let truncated = truncate_path_left(deep, 22);
        assert!(truncated.starts_with("…/"));
        assert!(truncated.ends_with("/components"));
        assert!(truncated.width() <= 22);

        let single = "abcdefghijklmnopqrstuvwxyz";
        let single_trunc = truncate_path_left(single, 10);
        assert!(single_trunc.starts_with('…'));
        assert_eq!(single_trunc.width(), 10);
        assert!(single_trunc.ends_with("rstuvwxyz"));
    }

    #[test]
    fn renders_find_prompt_relative_paths_and_locked_badge() {
        let base = std::env::temp_dir().join(format!("lsi_ui_find_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("sub/deep")).unwrap();
        fs::write(base.join("sub/deep/needle.rs"), "fn main() {}\n").unwrap();

        let args = Args::try_parse_from(["lsi", base.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        app.handle_key(KeyEvent::from(KeyCode::Char('f')));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while app.find_in_flight && std::time::Instant::now() < deadline {
            app.poll_find_results();
            if app.find_in_flight {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        assert!(!app.find_in_flight);

        for ch in "needle".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }

        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let find_out = buffer_to_string(&terminal);
        assert!(find_out.contains("FIND"));
        assert!(find_out.contains("needle"));
        assert!(find_out.contains("gitignore"));
        assert!(find_out.contains("sub/deep/"));
        assert!(find_out.contains("needle.rs"));

        // Lock results with Enter and verify footer badge + relative path remain visible
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let locked_out = buffer_to_string(&terminal);
        assert!(locked_out.contains("[find: \"needle\"]"));
        assert!(locked_out.contains("sub/deep/"));
        assert!(locked_out.contains("needle.rs"));

        let _ = fs::remove_dir_all(&base);
    }

    fn strip_ansi(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut chars = input.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    fn buffer_to_string(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                s.push_str(buf[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }
}
