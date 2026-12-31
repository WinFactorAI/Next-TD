//! The file compare's overlays (the TUI side of `next_td_core::diff`): the
//! target picker's stages, and the side-by-side view of a text compare.
//!
//! Render only — the keys that drive them live in
//! [`super::file_manager::handle_input`], the state in
//! [`crate::app::file_manager`]. One shared shape: a centred popup over the
//! file manager, the same `Clear` + rounded border the other popups use.

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph},
    Frame,
};

use crate::app::{DiffTargetStage, DiffTargetState, DiffViewState, FmPanel, ViewState};
use crate::ui::file_manager::{fit_name, format_mtime, format_size, render_fm_text_input};
use crate::ui::theme::Theme;
use next_td_core::diff::{BlockDecision, DiffKind, DiffOutcome, TextDiff};
use next_td_core::ssh::client::Host;

// ---------------------------------------------------------------------------
// Compare-target picker
// ---------------------------------------------------------------------------

/// Renders the compare-target picker: the menu of three options, a typed
/// path on the other pane's side, or another host's picker and its typed
/// path. The file under the active panel's cursor — the compare's base —
/// heads the menu.
pub fn render_fm_diff_target(
    frame: &mut Frame,
    area: Rect,
    state: &DiffTargetState,
    hosts: &[Host],
    view: &ViewState,
) {
    match &state.stage {
        DiffTargetStage::Menu { cursor } => {
            render_menu(frame, area, &fm_diff_base_path(view), *cursor, &view.theme)
        }
        DiffTargetStage::Path { field } => {
            render_fm_text_input(frame, area, " Target Path ", field, &view.theme);
        }
        DiffTargetStage::HostMenu { cursor } => {
            render_host_menu(frame, area, hosts, *cursor, &view.theme)
        }
        DiffTargetStage::HostPath { host_name, field } => {
            let title = format!(" Path on '{host_name}' ");
            render_fm_text_input(frame, area, &title, field, &view.theme);
        }
    }
}

/// The compare's base path, the way `fm_diff_base` reads it: the active
/// panel's cursor entry's path, empty when that entry is not a plain file
/// (a directory or the `..` row has nothing to compare).
fn fm_diff_base_path(view: &ViewState) -> String {
    let fm = &view.file_manager;
    let panel = match fm.active_panel {
        FmPanel::Local => &fm.local,
        FmPanel::Remote => &fm.remote,
    };
    match panel.cursor_entry() {
        Some(entry) if !entry.is_dir && entry.name != ".." => entry.path.clone(),
        _ => String::new(),
    }
}

/// The three ways to pick the compare's target (the right side), in menu
/// order.
const MENU_OPTIONS: [&str; 3] = [
    "The same file name in the other pane",
    "A typed path on the other pane",
    "Another host — pick its path",
];

/// The compare-target menu: the base file heads it, then the three options.
fn render_menu(frame: &mut Frame, area: Rect, base_path: &str, cursor: usize, theme: &Theme) {
    let popup_area = crate::ui::popup::centred_rect(60, 30, area);
    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" Compare — Pick Target ")
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.accent));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("  base: {base_path}"),
            Style::default()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ))),
        rows[0],
    );

    let items: Vec<ListItem> = MENU_OPTIONS
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let style = if i == cursor {
                // The same highlight the other pickers put on the cursor row.
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_primary)
            };
            ListItem::new(Line::from(Span::styled(format!("  {label}"), style)))
        })
        .collect();
    frame.render_widget(List::new(items), rows[1]);

    frame.render_widget(
        Paragraph::new(hint_line(
            &[("j/k", "move"), ("Enter", "select"), ("Esc", "cancel")],
            theme,
        )),
        rows[2],
    );
}

/// The compare-target host picker: the same shape as the file manager's own
/// host picker, feeding the compare instead of the remote panel.
fn render_host_menu(frame: &mut Frame, area: Rect, hosts: &[Host], cursor: usize, theme: &Theme) {
    let popup_area = crate::ui::popup::centred_rect(60, 70, area);
    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" Compare — Pick Host ")
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.accent));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    if hosts.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "  No hosts configured. Add a host from the Dashboard (1).",
                Style::default().fg(theme.text_muted),
            )),
            inner,
        );
        return;
    }

    let list_height = inner.height.saturating_sub(1) as usize;
    let list_area = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let hint_area = Rect {
        y: inner.y + inner.height.saturating_sub(1),
        height: 1,
        ..inner
    };

    let offset = if cursor >= list_height {
        cursor - list_height + 1
    } else {
        0
    };

    let items: Vec<ListItem> = hosts
        .iter()
        .enumerate()
        .skip(offset)
        .take(list_height)
        .map(|(i, h)| {
            let is_cursor = i == cursor;
            let name_span = Span::styled(
                format!("  {} ", h.name),
                if is_cursor {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_primary)
                },
            );
            let host_span = Span::styled(
                format!("{}@{}", h.user, h.hostname),
                Style::default().fg(theme.text_muted),
            );
            ListItem::new(Line::from(vec![name_span, host_span]))
        })
        .collect();

    frame.render_widget(List::new(items), list_area);

    frame.render_widget(
        Paragraph::new(hint_line(
            &[("j/k", "move"), ("Enter", "pick"), ("Esc", "back")],
            theme,
        )),
        hint_area,
    );
}

// ---------------------------------------------------------------------------
// Compare view
// ---------------------------------------------------------------------------

/// Cells the line-number gutter takes on each side of the compare view: one
/// for the applied marker, three for the number.
const GUTTER_WIDTH: u16 = 4;

/// Renders the side-by-side compare view. A text compare draws its aligned
/// rows — changed lines red on the left (deleted) half and green on the
/// right (kept) half, a block with a decision drawn in the accent colour
/// with a direction arrow in the gutter (→ to the right, ← to the left),
/// the cursor row on the selection background — anything else (identical,
/// binary, past the cap) draws the two sides' facts and a verdict instead.
pub fn render_fm_diff_view(frame: &mut Frame, area: Rect, dv: &DiffViewState, theme: &Theme) {
    let popup_area = crate::ui::popup::centred_rect(92, 88, area);
    frame.render_widget(Clear, popup_area);

    let title = match &dv.outcome.kind {
        DiffKind::Text(_) => {
            let applied = dv
                .decisions
                .iter()
                .filter(|&&d| d != BlockDecision::Keep)
                .count();
            format!(" Compare · {applied}/{} applied ", dv.decisions.len())
        }
        _ => " Compare ".to_string(),
    };

    let block = Block::default()
        .title(title)
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.accent));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    match &dv.outcome.kind {
        DiffKind::Text(diff) => {
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1),
                    Constraint::Min(0),
                    Constraint::Length(1),
                ])
                .split(inner);

            frame.render_widget(
                Paragraph::new(header_line(&dv.outcome, rows[0].width, theme)),
                rows[0],
            );
            render_text_rows(frame, rows[1], dv, diff, theme);
            frame.render_widget(
                Paragraph::new(hint_line(
                    &[
                        ("j/k", "move"),
                        ("Space", "cycle"),
                        ("A", "apply all"),
                        ("U", "reset"),
                        ("x", "swap"),
                        ("Enter", "write"),
                        ("Esc", "close"),
                    ],
                    theme,
                )),
                rows[2],
            );
        }
        _ => {
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(0), Constraint::Length(1)])
                .split(inner);

            frame.render_widget(
                Paragraph::new(facts_lines(
                    &dv.outcome,
                    verdict_of(&dv.outcome.kind, theme),
                    theme,
                )),
                rows[0],
            );
            frame.render_widget(
                Paragraph::new(hint_line(&[("Esc", "close")], theme)),
                rows[1],
            );
        }
    }

    // The write-back confirm sits on top of the view; its keys are answered
    // before the view's own (see `handle_diff_view_input`).
    if dv.confirming {
        render_confirm(frame, area, dv, theme);
    }
}

/// The one-line header of a text compare: each side's path, labeled and kept
/// to its half — red for the left (deleted) side, green for the right.
fn header_line(outcome: &DiffOutcome, width: u16, theme: &Theme) -> Line<'static> {
    let total = width as usize;
    let half = total / 2;
    let left = fit_name(
        &format!("left {}", outcome.left.path),
        half.saturating_sub(2),
    );
    let right = fit_name(
        &format!("right {}", outcome.right.path),
        total.saturating_sub(half).saturating_sub(2),
    );
    Line::from(vec![
        Span::styled(
            format!("  {left}"),
            Style::default()
                .fg(theme.text_error)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {right}"),
            Style::default()
                .fg(theme.text_success)
                .add_modifier(Modifier::BOLD),
        ),
    ])
}

/// The aligned rows of a text compare, split across two halves. The window
/// starts at the view's persisted scroll, moved so the cursor row stays on
/// it; the computed scroll is stored back through the shared reference, the
/// panels' own scroll.
fn render_text_rows(
    frame: &mut Frame,
    area: Rect,
    dv: &DiffViewState,
    diff: &TextDiff,
    theme: &Theme,
) {
    let halves = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    let vis = area.height as usize;
    let text_width = halves[0].width.saturating_sub(GUTTER_WIDTH) as usize;
    if vis == 0 || text_width == 0 {
        return;
    }

    let mut scroll = dv.scroll.get().min(dv.rows.len().saturating_sub(vis));
    if dv.cursor < scroll {
        scroll = dv.cursor;
    } else if dv.cursor >= scroll + vis {
        scroll = dv.cursor + 1 - vis;
    }
    dv.scroll.set(scroll);

    let cursor_style = Style::default().bg(theme.selected_bg);
    let gutter_style = Style::default().fg(theme.text_muted);
    let arrow_style = Style::default()
        .fg(theme.text_success)
        .add_modifier(Modifier::BOLD);

    let mut left_items = Vec::new();
    let mut right_items = Vec::new();
    // The block the previous visible row belonged to: an arrow marks the
    // block's first visible row, so exactly one lands per block on screen.
    let mut window_block: Option<u32> = None;
    for (idx, row) in dv.rows.iter().enumerate().skip(scroll).take(vis) {
        let decision = row
            .block
            .and_then(|b| dv.decisions.get(b as usize))
            .copied();
        let applied = decision.is_some_and(|d| d != BlockDecision::Keep);
        let block_head = applied && row.block != window_block;
        window_block = row.block;
        let row_style = if idx == dv.cursor {
            cursor_style
        } else {
            Style::default()
        };
        let left_fg = if applied {
            theme.accent
        } else if row.block.is_some() {
            theme.text_error
        } else {
            theme.text_secondary
        };
        let right_fg = if applied {
            theme.accent
        } else if row.block.is_some() {
            theme.text_success
        } else {
            theme.text_secondary
        };

        // Left half: the marker slot, the line number, the line. The arrow
        // points where the block's lines travel: → splices the left lines
        // over the right side, ← takes the right lines in here.
        let (marker, marker_style) = if block_head {
            let arrow = if decision == Some(BlockDecision::ToLeft) {
                "←"
            } else {
                "→"
            };
            (arrow, arrow_style)
        } else {
            (" ", gutter_style)
        };
        let number = row
            .left
            .map(|i| format!("{:>3}", i + 1))
            .unwrap_or_else(|| "   ".to_string());
        let mut left_spans = vec![
            Span::styled(marker.to_string(), marker_style),
            Span::styled(number, gutter_style),
        ];
        if let Some(i) = row.left {
            left_spans.push(Span::styled(
                truncate_cells(display_line(&diff.left_lines[i as usize]), text_width),
                Style::default().fg(left_fg),
            ));
        }
        left_items.push(ListItem::new(Line::from(left_spans)).style(row_style));

        // Right half: the same, minus the marker slot's arrow — a decision is
        // marked once, on the left, where its arrow sits.
        let number = row
            .right
            .map(|i| format!("{:>3}", i + 1))
            .unwrap_or_else(|| "   ".to_string());
        let mut right_spans = vec![
            Span::styled(" ", gutter_style),
            Span::styled(number, gutter_style),
        ];
        if let Some(i) = row.right {
            right_spans.push(Span::styled(
                truncate_cells(display_line(&diff.right_lines[i as usize]), text_width),
                Style::default().fg(right_fg),
            ));
        }
        right_items.push(ListItem::new(Line::from(right_spans)).style(row_style));
    }

    frame.render_widget(List::new(left_items), halves[0]);
    frame.render_widget(List::new(right_items), halves[1]);
}

/// The write-back confirm overlay: a small popup over the compare view.
fn render_confirm(frame: &mut Frame, area: Rect, dv: &DiffViewState, theme: &Theme) {
    let popup_area = crate::ui::popup::centred_rect(46, 7, area);
    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" Write ")
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.warning_border));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    if inner.height < 2 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);

    // Both sides are named: either of them (or both) may be the one written,
    // depending on where the decisions point.
    let width = inner.width.saturating_sub(4) as usize;
    let body = vec![
        Line::from(Span::styled(
            "  Write the merge?",
            Style::default()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("  {}", fit_name(&dv.outcome.left.path, width)),
            Style::default().fg(theme.text_secondary),
        )),
        Line::from(Span::styled(
            format!("  {}", fit_name(&dv.outcome.right.path, width)),
            Style::default().fg(theme.text_secondary),
        )),
    ];
    frame.render_widget(Paragraph::new(body), rows[0]);
    frame.render_widget(
        Paragraph::new(hint_line(&[("y", "write"), ("n", "cancel")], theme)),
        rows[1],
    );
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// One hint row for the bottom of a popup: each pair's key in bold cyan, its
/// description muted — the shape the file manager's popups hint in.
fn hint_line(pairs: &[(&str, &str)], theme: &Theme) -> Line<'static> {
    let mut spans = vec![Span::raw("  ")];
    for (i, (key, desc)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(
            key.to_string(),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" :{desc}"),
            Style::default().fg(theme.text_muted),
        ));
    }
    Line::from(spans)
}

/// The facts of a metadata-only compare: each side's path, size, mtime and
/// hash, then the verdict.
fn facts_lines(outcome: &DiffOutcome, verdict: (&str, Color), theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (label, side) in [("left", &outcome.left), ("right", &outcome.right)] {
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {label:<5} "),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                side.path.clone(),
                Style::default()
                    .fg(theme.text_primary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::raw("        "),
            Span::styled(
                format!(
                    "{}  {}",
                    format_size(side.size),
                    format_mtime(side.modified)
                ),
                Style::default().fg(theme.text_secondary),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::raw("        "),
            Span::styled(
                format!("sha256 {}", side.sha256),
                Style::default().fg(theme.text_muted),
            ),
        ]));
        lines.push(Line::from(""));
    }
    let (text, color) = verdict;
    lines.push(Line::from(Span::styled(
        format!("  {text}"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )));
    lines
}

/// The one-line verdict of a metadata-only compare, and its colour. A text
/// compare renders its rows instead; the verdict is not for it.
fn verdict_of(kind: &DiffKind, theme: &Theme) -> (&'static str, Color) {
    match kind {
        DiffKind::Same => ("identical", theme.text_success),
        DiffKind::Binary => ("binary — metadata shown", theme.text_warning),
        DiffKind::TooLarge => ("too large — metadata shown", theme.text_warning),
        DiffKind::Text(_) => ("", theme.text_muted),
    }
}

/// A diff line for display: the content without the line ending the diff
/// keeps on it.
fn display_line(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r'])
}

/// The first `width` chars of `text`. No sanitizing of its own — the
/// frame-level `defuse_controls` covers hostile bytes.
fn truncate_cells(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

    use super::*;
    use next_td_core::diff::{
        aligned_rows, DiffBlock, DiffSideSpec, DiffSides, LineSpan, SideMeta,
    };

    /// A tiny text compare: left `a b c` against right `a x c` — one block
    /// at line 2, three aligned rows, the cursor on the changed one.
    fn text_view_state() -> DiffViewState {
        let diff = TextDiff {
            left_lines: ["a\n", "b\n", "c\n"].map(String::from).to_vec(),
            right_lines: ["a\n", "x\n", "c\n"].map(String::from).to_vec(),
            blocks: vec![DiffBlock {
                left: LineSpan { start: 1, len: 1 },
                right: LineSpan { start: 1, len: 1 },
            }],
        };
        let rows = aligned_rows(&diff);
        DiffViewState {
            outcome: Box::new(DiffOutcome {
                kind: DiffKind::Text(Box::new(diff)),
                left: SideMeta {
                    path: "/l/app.conf".to_string(),
                    size: 6,
                    modified: None,
                    sha256: "aa".to_string(),
                },
                right: SideMeta {
                    path: "/srv/app.conf".to_string(),
                    size: 6,
                    modified: None,
                    sha256: "bb".to_string(),
                },
            }),
            rows,
            decisions: vec![BlockDecision::Keep],
            cursor: 1,
            scroll: Cell::new(0),
            sides: Box::new(DiffSides {
                left: DiffSideSpec::Local {
                    path: "/l/app.conf".to_string(),
                },
                right: DiffSideSpec::Remote {
                    path: "/srv/app.conf".to_string(),
                },
            }),
            confirming: false,
        }
    }

    /// Draws the compare view on the same TestBackend pipeline the other
    /// render tests use.
    fn draw(dv: &DiffViewState) -> Buffer {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let theme = Theme::default();
        terminal
            .draw(|frame| render_fm_diff_view(frame, frame.area(), dv, &theme))
            .expect("draw");
        terminal.backend().buffer().clone()
    }

    /// The rows strip and its two halves — the same geometry the render
    /// builds, recomputed from the same helpers.
    fn geometry(buf_area: Rect) -> (Rect, Rect, Rect) {
        let popup = crate::ui::popup::centred_rect(92, 88, buf_area);
        let inner = Rect {
            x: popup.x + 1,
            y: popup.y + 1,
            width: popup.width.saturating_sub(2),
            height: popup.height.saturating_sub(2),
        };
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);
        let halves = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(rows[1]);
        (rows[1], halves[0], halves[1])
    }

    fn cells(buf: &Buffer, x: u16, y: u16, n: u16) -> String {
        (x..x + n).map(|i| buf[(i, y)].symbol()).collect()
    }

    #[test]
    fn changed_rows_are_numbered_on_both_sides_and_coloured() {
        let dv = text_view_state();
        let buf = draw(&dv);
        let (rows_area, left, right) = geometry(Rect::new(0, 0, 120, 40));

        // The changed row sits under the header (scroll 0, row 1): both
        // gutters show the same line number, 2.
        let y = rows_area.y + 1;
        assert_eq!(cells(&buf, left.x, y, GUTTER_WIDTH), "   2");
        assert_eq!(cells(&buf, right.x, y, GUTTER_WIDTH), "   2");
        // Deleted side red, kept side green; the equal rows around it plain.
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y)].symbol(), "b");
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y)].fg, Color::Red);
        assert_eq!(buf[(right.x + GUTTER_WIDTH, y)].symbol(), "x");
        assert_eq!(buf[(right.x + GUTTER_WIDTH, y)].fg, Color::Green);
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y - 1)].symbol(), "a");
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y - 1)].fg, Color::Gray);
        assert_eq!(buf[(right.x + GUTTER_WIDTH, y + 1)].symbol(), "c");
        assert_eq!(buf[(right.x + GUTTER_WIDTH, y + 1)].fg, Color::Gray);
    }

    #[test]
    fn the_cursor_row_carries_the_selection_background() {
        let dv = text_view_state();
        let buf = draw(&dv);
        let (rows_area, left, _right) = geometry(Rect::new(0, 0, 120, 40));
        // Cursor on row 1, the changed one; row 0 is not highlighted.
        let y = rows_area.y + 1;
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y)].bg, Color::DarkGray);
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y - 1)].bg, Color::Reset);
    }

    #[test]
    fn an_applied_block_shows_its_arrow_in_the_accent() {
        let mut dv = text_view_state();
        dv.decisions[0] = BlockDecision::ToRight;
        let buf = draw(&dv);
        let popup = crate::ui::popup::centred_rect(92, 88, Rect::new(0, 0, 120, 40));
        let (rows_area, left, right) = geometry(Rect::new(0, 0, 120, 40));
        let y = rows_area.y + 1;

        // The → sits in the left gutter of the block's first row — the block
        // travels to the right — and the applied rows on both halves take
        // the accent colour.
        assert_eq!(buf[(left.x, y)].symbol(), "→");
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y)].fg, Color::Cyan);
        assert_eq!(buf[(right.x + GUTTER_WIDTH, y)].fg, Color::Cyan);
        // The unchanged rows outside the block stay plain.
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y - 1)].fg, Color::Gray);

        // The title counts what is applied.
        let title: String = (popup.x..popup.x + popup.width)
            .map(|x| buf[(x, popup.y)].symbol())
            .collect();
        assert!(title.contains("1/1 applied"), "{title}");
    }

    #[test]
    fn a_to_left_block_shows_the_reverse_arrow() {
        let mut dv = text_view_state();
        dv.decisions[0] = BlockDecision::ToLeft;
        let buf = draw(&dv);
        let (rows_area, left, right) = geometry(Rect::new(0, 0, 120, 40));
        let y = rows_area.y + 1;

        // The arrow points the other way — the right side's line takes the
        // left half over — and the block's rows are accent-marked as applied
        // all the same.
        assert_eq!(buf[(left.x, y)].symbol(), "←");
        assert_eq!(buf[(left.x + GUTTER_WIDTH, y)].fg, Color::Cyan);
        assert_eq!(buf[(right.x + GUTTER_WIDTH, y)].fg, Color::Cyan);

        // The title counts it like any applied block.
        let popup = crate::ui::popup::centred_rect(92, 88, Rect::new(0, 0, 120, 40));
        let title: String = (popup.x..popup.x + popup.width)
            .map(|x| buf[(x, popup.y)].symbol())
            .collect();
        assert!(title.contains("1/1 applied"), "{title}");
    }

    #[test]
    fn the_confirm_overlay_sits_on_top_of_the_view() {
        let mut dv = text_view_state();
        dv.confirming = true;
        // The overlay is small by design: at the usual size it shows its
        // title over the view; the ask itself needs a taller terminal.
        let buf = draw(&dv);
        let text: String = buf
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(text.contains(" Write "), "{text}");

        let backend = TestBackend::new(120, 100);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let theme = Theme::default();
        terminal
            .draw(|frame| render_fm_diff_view(frame, frame.area(), &dv, &theme))
            .expect("draw");
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(text.contains(" Write "), "{text}");
        // Both sides are named — either may be the one written.
        assert!(text.contains("Write the merge?"), "{text}");
        assert!(text.contains("/l/app.conf"), "{text}");
        assert!(text.contains("/srv/app.conf"), "{text}");
        assert!(text.contains(":write"), "{text}");
        assert!(text.contains(":cancel"), "{text}");
    }

    #[test]
    fn a_metadata_compare_shows_facts_and_verdict() {
        let mut dv = text_view_state();
        let (left, right) = (dv.outcome.left.clone(), dv.outcome.right.clone());
        *dv.outcome = DiffOutcome {
            kind: DiffKind::Same,
            left,
            right,
        };
        dv.rows.clear();
        let buf = draw(&dv);
        let text: String = buf
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(text.contains("sha256 aa"), "{text}");
        assert!(text.contains("sha256 bb"), "{text}");
        assert!(text.contains("identical"), "{text}");
    }
}
