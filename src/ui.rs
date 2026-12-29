//! Rendering: header, three panes (stacked when narrow), footer, help overlay.

use crate::app::{configure_fields, field_disabled, field_label, field_value, settings_fields, settings_label, settings_value, App};
use crate::keys::{hints_for, Pane};
use crate::launch::preview_command;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use ratatui::Frame;

fn inner_rect(area: Rect) -> Rect {
    Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

fn pane_block(title: &str, active: bool) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(if active {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        })
        .title(title)
}

fn render_models(frame: &mut Frame, area: Rect, app: &App) {
    let items: Vec<ListItem> = app
        .models
        .iter()
        .map(|m| {
            let markers = match (m.drafter_path.is_some(), m.vision_path.is_some()) {
                (true, true) => " drafter ✓ vision ✓",
                (true, false) => " drafter ✓",
                (false, true) => " vision ✓",
                (false, false) => " plain",
            };
            ListItem::new(format!("{} {markers}", m.display_name))
        })
        .collect();
    let mut state = ListState::default();
    let inner = inner_rect(area);
    if !app.models.is_empty() {
        state.select(Some(app.selected));
        // Scroll so the highlighted row stays visible (ListState is rebuilt
        // each frame, so offset must be derived, not remembered).
        let visible = inner.height as usize;
        *state.offset_mut() = app.selected.saturating_sub(visible.saturating_sub(1));
    }
    frame.render_widget(pane_block("Models", app.pane == Pane::Models), area);
    // Without an explicit highlight style/symbol, ListState::select is
    // invisible — the selected row looked identical to every other row.
    frame.render_stateful_widget(
        List::default()
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
            .highlight_symbol("▶ ")
            .items(items),
        inner,
        &mut state,
    );
}

fn field_lines<T: Copy>(fields: &[T], selected: usize, label: fn(T) -> &'static str, value: fn(&App, T) -> String, app: &App) -> Vec<Line<'static>> {
    fields
        .iter()
        .enumerate()
        .map(|(i, field)| {
            let line = Line::from(format!("{}: {}", label(*field), value(app, *field)));
            if i == selected {
                line.style(Style::default().add_modifier(Modifier::BOLD))
            } else {
                line
            }
        })
        .collect()
}

fn render_configure(frame: &mut Frame, area: Rect, app: &App) {
    let inner = inner_rect(area);
    let visible = inner.height as usize;
    let offset_line = if app.models.is_empty() { 1 } else { 0 };
    // Rows the open dropdown occupies (bordered list below the field line).
    let drop_rows = app
        .dropdown
        .as_ref()
        .map_or(0, |d| d.options.len().min(visible.saturating_sub(4)) + 2);
    // Keep the selected field — and its dropdown — inside the visible pane.
    let scroll = (app.field_index + offset_line).saturating_sub(visible.saturating_sub(1 + drop_rows));
    let mut lines = field_lines(
        configure_fields(),
        app.field_index,
        field_label,
        |app, f| {
            if let Some(edit) = &app.editing {
                if edit.field == f {
                    return format!("{} (editing)", edit.buffer);
                }
            }
            if field_disabled(&app.form, f) {
                return "(n/a)".to_string();
            }
            field_value(&app.form, f)
        },
        app,
    );
    if app.models.is_empty() {
        lines.insert(0, Line::from("(no models found — press r to rescan, check Settings roots)"));
    }
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll as u16, 0)).block(pane_block("Configure", app.pane == Pane::Configure)),
        area,
    );

    // Dropdown overlay below the selected field line.
    let Some(drop) = &app.dropdown else { return };
    let line_y = (app.field_index + offset_line).saturating_sub(scroll);
    let y = inner.y + u16::try_from(line_y).unwrap_or(u16::MAX);
    let avail = area.height.saturating_sub(y - area.y);
    let height = u16::try_from(drop.options.len().min(visible.saturating_sub(4)) + 2).unwrap_or(0).min(avail);
    if height < 2 {
        return;
    }
    let rect = Rect { x: inner.x, y, width: inner.width, height };
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().add_modifier(Modifier::BOLD))
            .title(format!(" {} — ↑/↓ move · Enter pick · Esc cancel ", field_label(drop.field))),
        rect,
    );
    let items: Vec<ListItem> = drop
        .options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let selected = i == drop.selected;
            ListItem::new(format!("{} {}", if selected { "▶" } else { " " }, o)).style(
                if selected { Style::default().add_modifier(Modifier::REVERSED) } else { Style::default() },
            )
        })
        .collect();
    frame.render_widget(
        List::new(items),
        Rect { x: rect.x + 1, y: rect.y + 1, width: rect.width.saturating_sub(2), height: rect.height.saturating_sub(2) },
    );
}

fn render_settings(frame: &mut Frame, area: Rect, app: &App) {
    let lines = field_lines(
        settings_fields(),
        app.settings_index,
        settings_label,
        |app, f| {
            if let Some(edit) = &app.settings_editing {
                if edit.field == f {
                    return format!("{} (editing)", edit.buffer);
                }
            }
            settings_value(&app.settings, f)
        },
        app,
    );
    let visible = inner_rect(area).height as usize;
    let scroll = app.settings_index.saturating_sub(visible.saturating_sub(1));
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll as u16, 0)).block(pane_block("Settings", app.pane == Pane::Settings)),
        area,
    );
}

fn render_profiles(frame: &mut Frame, area: Rect, app: &App) {
    let builtins: Vec<String> = crate::config::builtin_profiles().iter().map(|b| b.name.clone()).collect();
    let items: Vec<ListItem> = app
        .settings
        .profiles
        .iter()
        .map(|p| {
            let tag = if builtins.contains(&p.name) { " (built-in)" } else { "" };
            ListItem::new(format!("{}{} — {}", p.name, tag, p.form.model_id))
        })
        .collect();
    let mut state = ListState::default();
    if !app.settings.profiles.is_empty() {
        state.select(Some(app.profiles_index));
        let visible = inner_rect(area).height as usize;
        *state.offset_mut() = app.profiles_index.saturating_sub(visible.saturating_sub(1));
    }
    frame.render_widget(pane_block("Profiles (Enter load · Space save · x/Delete delete)", app.pane == Pane::Profiles), area);
    frame.render_stateful_widget(
        List::default()
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
            .highlight_symbol("▶ ")
            .items(items),
        inner_rect(area),
        &mut state,
    );
}

fn render_preview(frame: &mut Frame, area: Rect, app: &App) {
    let plan_line = match &app.plan {
        Some(p) if p.feasible => "plan: FEASIBLE".to_string(),
        Some(p) => format!("plan: INFEASIBLE{}", p.shortfall_mib.map_or(String::new(), |s| format!(" (shortfall {s} MiB)"))),
        None => "plan: not run yet (d = dry-run)".to_string(),
    };
    // Show the engine's own placement breakdown (static/est_free/floor/...)
    // so a VRAM refusal names its numbers instead of leaving us guessing.
    let plan_detail: Vec<Line> = app.plan.as_ref().map_or(Vec::new(), |p| {
        let mut detail: Vec<Line> = Vec::new();
        // The gpu[0]: line is wider than the pane; surface the numbers that
        // decide feasibility as one short line instead.
        let mut seen = Vec::new();
        for key in ["est_free=", "floor=", "kv_init=", "scratch="] {
            if let Some(idx) = p.raw.find(key) {
                let rest = &p.raw[idx..];
                if let Some(tok) = rest.split_whitespace().next() {
                    seen.push(tok.to_string());
                }
            }
        }
        if !seen.is_empty() {
            detail.push(Line::from(format!("engine saw: {}", seen.join(" "))));
        }
        detail.extend(
            p.raw
                .lines()
                .filter(|l| l.contains("static=") || l.contains("shortfall=") || l.contains("GPU Memory Plan"))
                .take(4)
                .map(|l| Line::from(l.trim().to_string())),
        );
        detail
    });
    let health_line = format!(
        "ready={} model={} kv={} drafter={} waiting={:?} running={:?}",
        app.health.ready,
        app.health.model_id.as_deref().unwrap_or("—"),
        app.health.kv_format.as_deref().unwrap_or("—"),
        app.health.drafter_kind.as_deref().unwrap_or("—"),
        app.health.waiting,
        app.health.running,
    );
    let mut lines: Vec<Line> = vec![
        Line::from(format!("seppia serve {}", preview_command(&app.form, app.supported_ref()).strip_prefix("seppia serve ").unwrap_or("").to_string())),
        Line::from(plan_line),
    ];
    lines.extend(plan_detail.clone());
    lines.push(Line::from(health_line));
    lines.push(Line::from("— log —"));
    // Keep only the last lines that fit below the header + plan detail.
    let keep = area.height.saturating_sub(4 + plan_detail.len() as u16).max(0) as usize;
    let start = app.log.len().saturating_sub(keep);
    lines.extend(app.log[start..].iter().map(|l| Line::from(l.clone())));
    frame.render_widget(
        Paragraph::new(lines).block(pane_block("Preview + Status", app.pane == Pane::Preview)),
        area,
    );
}

fn render_footer(frame: &mut Frame, area: Rect, app: &App) {
    let hints: Vec<Span> = hints_for(app.pane)
        .iter()
        .flat_map(|(k, desc)| [Span::raw(format!("{k} {desc}")), Span::raw(" · ")])
        .collect();
    let mut line = Line::from(hints);
    line.spans.pop();
    frame.render_widget(Paragraph::new(line), area);
}

fn render_help(frame: &mut Frame, area: Rect) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(25), Constraint::Percentage(50), Constraint::Percentage(25)])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(20), Constraint::Percentage(60), Constraint::Percentage(20)])
        .split(vertical[1]);
    let text = [
        "Tab / Shift+Tab — next / previous pane",
        "j/k or arrows — move selection",
        "Enter / Space — open option dropdown, or type text",
        "d — dry-run: seppia plan --gpu-plan",
        "l / ! — launch immediately (no safeguards)",
        "s — settings   p — profiles   r — rescan   ? — help",
        "Models: j/k / arrows live-select (Configure updates immediately)",
        "Profiles: x / Delete — delete selected profile",
        "q / Ctrl+C — stop child cleanly, then quit",
    ]
    .join("\n");
    frame.render_widget(
        Paragraph::new(text).block(Block::default().borders(Borders::ALL).title("Help")),
        horizontal[1],
    );
}

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(1), Constraint::Length(3)])
        .split(area);

    let gpu_text = match &app.gpu {
        Some(g) => format!("{} {} MiB · free {} MiB", g.name, g.total_mib, g.free_mib),
        None => "GPU: unknown".to_string(),
    };
    let state_text = if app.running.is_some() {
        format!("▶ running (pid {})", app.running.as_ref().map(|r| r.pid).unwrap_or(0))
    } else {
        "● idle".to_string()
    };
    frame.render_widget(
        Paragraph::new(format!("seppia-tui  ·  {gpu_text}  ·  {state_text}  ·  {}", app.status))
            .block(Block::default().borders(Borders::ALL)),
        chunks[0],
    );

    if area.width >= 80 {
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(25), Constraint::Percentage(35), Constraint::Percentage(40)])
            .split(chunks[1]);
        render_models(frame, panes[0], app);
        render_middle(frame, panes[1], app);
        render_preview(frame, panes[2], app);
    } else {
        let panes = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(33), Constraint::Percentage(33), Constraint::Percentage(34)])
            .split(chunks[1]);
        render_models(frame, panes[0], app);
        render_middle(frame, panes[1], app);
        render_preview(frame, panes[2], app);
    }

    render_footer(frame, chunks[2], app);

    if app.help {
        render_help(frame, area);
    }
}

fn render_middle(frame: &mut Frame, area: Rect, app: &App) {
    match app.pane {
        Pane::Settings => render_settings(frame, area, app),
        Pane::Profiles => render_profiles(frame, area, app),
        _ => render_configure(frame, area, app),
    }
}
