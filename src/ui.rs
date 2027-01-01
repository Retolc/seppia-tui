//! Rendering: header, three panes (stacked when narrow), footer, help overlay.

use crate::app::{field_label, field_value, settings_label, settings_value, App};
use crate::keys::{hints_for, Pane};
use crate::launch::preview_command;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

fn inner_rect(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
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

fn configure_field_value(app: &App, field: crate::app::Field) -> String {
    if let Some(edit) = &app.editing {
        if edit.field == field {
            return format!("{} (editing)", edit.buffer);
        }
    }
    field_value(&app.form, field)
}

fn render_configure(frame: &mut Frame, area: Rect, app: &App) {
    // Bordered panels cannot provide an inner row in these tiny areas. Keep
    // the selected field and dropdown choice readable without borders.
    if area.height < 6 {
        let fields = app.visible_configure_fields();
        let field = app.dropdown.as_ref().map_or_else(
            || fields[app.field_index % fields.len()],
            |drop| drop.field,
        );
        let selected_option = app.dropdown.as_ref().and_then(|drop| {
            let selected = drop.selected.min(drop.options.len().saturating_sub(1));
            drop.options.get(selected)
        });
        let mut lines = Vec::new();
        // At one row, keep the dropdown choice rather than clipping it behind
        // a potentially wrapped field value.
        if let Some(option) = selected_option {
            lines.push(Line::from(format!("▶ {option}")));
        }
        lines.push(Line::from(format!(
            "{}: {}",
            field_label(field),
            configure_field_value(app, field)
        )));
        if app.dropdown.is_some() && area.height >= 3 {
            lines.push(Line::from("↑/↓ move · Enter pick · Esc cancel"));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
        return;
    }

    let drop_height = app.dropdown.as_ref().map_or(0, |d| {
        u16::try_from(d.options.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2)
            .min(area.height.saturating_sub(3))
    });
    let fields_area = Rect {
        height: area.height.saturating_sub(drop_height),
        ..area
    };
    let inner = inner_rect(fields_area);
    let visible = inner.height as usize;
    let offset_line = if app.models.is_empty() { 1 } else { 0 };
    let fields = app.visible_configure_fields();
    let selected = app.field_index % fields.len();
    let mut lines = field_lines(
        &fields,
        selected,
        field_label,
        configure_field_value,
        app,
    );
    if app.models.is_empty() {
        lines.insert(0, Line::from("(no models found — press r to rescan, check Settings roots)"));
    }
    // Paragraph scroll offsets count wrapped rows, not input lines. Count the
    // rows before the selected field so a long preceding value cannot hide it.
    let selected_line = selected + offset_line;
    let preceding_rows = lines
        .iter()
        .take(selected_line)
        .map(|line| {
            Paragraph::new(line.clone())
                .wrap(Wrap { trim: false })
                .line_count(inner.width)
        })
        .sum::<usize>();
    let scroll = preceding_rows.saturating_sub(visible.saturating_sub(1));
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0))
            .block(pane_block("Configure", app.pane == Pane::Configure)),
        fields_area,
    );

    let Some(drop) = &app.dropdown else { return };
    if drop_height < 2 {
        return;
    }
    let drop_area = Rect {
        x: area.x,
        y: area.y.saturating_add(fields_area.height),
        width: area.width,
        height: drop_height,
    };
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().add_modifier(Modifier::BOLD))
            .title(format!(" {} — ↑/↓ move · Enter pick · Esc cancel ", field_label(drop.field))),
        drop_area,
    );
    let items: Vec<ListItem> = drop.options.iter().map(|option| ListItem::new(option.clone())).collect();
    let inner = inner_rect(drop_area);
    let mut state = ListState::default();
    if !drop.options.is_empty() {
        let selected = drop.selected.min(drop.options.len() - 1);
        state.select(Some(selected));
        let visible = inner.height as usize;
        *state.offset_mut() = selected.saturating_sub(visible.saturating_sub(1));
    }
    frame.render_stateful_widget(
        List::default()
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
            .highlight_symbol("▶ ")
            .items(items),
        inner,
        &mut state,
    );
}

fn render_smart(frame: &mut Frame, area: Rect, app: &App) {
    let mut lines: Vec<Line> = app.smart_summary_lines().into_iter().map(Line::from).collect();
    if !app.models.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from("d preflight · l preflight + launch · ! launch now"));
    }
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(pane_block("Smart Start", app.pane == Pane::Smart)),
        area,
    );
}

fn render_settings(frame: &mut Frame, area: Rect, app: &App) {
    let fields = app.visible_settings_fields();
    let selected = app.settings_index % fields.len();
    let lines = field_lines(
        &fields,
        selected,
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
    let scroll = selected.saturating_sub(visible.saturating_sub(1));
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
    let mut header: Vec<Line> = vec![
        Line::from(format!("seppia serve {}", preview_command(&app.form, app.supported_ref()).strip_prefix("seppia serve ").unwrap_or("").to_string())),
        Line::from(plan_line),
    ];
    header.extend(plan_detail.clone());
    header.push(Line::from(health_line));
    header.push(Line::from("— log —"));
    // Wrapping changes how many rows the header occupies: count wrapped
    // rows so the log keeps only what actually fits, and commands/paths/
    // logs wrap instead of truncating at the pane edge.
    let inner = inner_rect(area);
    let header_rows: usize = header
        .iter()
        .map(|line| Paragraph::new(line.clone()).wrap(Wrap { trim: false }).line_count(inner.width))
        .sum();
    let keep = inner.height.saturating_sub(header_rows as u16) as usize;
    let start = app.log.len().saturating_sub(keep);
    let mut lines = header;
    lines.extend(app.log[start..].iter().map(|l| Line::from(l.clone())));
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(pane_block("Preview + Status", app.pane == Pane::Preview)),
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
        "l — preflight, then launch if feasible",
        "! — launch now (override, no gate)",
        "Smart Start — model summary + d/l/!; Tab for Advanced fields",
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

    // Three stacked panes need at least four rows each. Below that, show
    // only the active pane instead of squeezing inactive panes into strips.
    if chunks[1].height < 12 {
        match app.pane {
            Pane::Models => render_models(frame, chunks[1], app),
            Pane::Preview => render_preview(frame, chunks[1], app),
            _ => render_middle(frame, chunks[1], app),
        }
    } else if area.width >= 80 {
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(25), Constraint::Percentage(35), Constraint::Percentage(40)])
            .split(chunks[1]);
        render_models(frame, panes[0], app);
        render_middle(frame, panes[1], app);
        render_preview(frame, panes[2], app);
    } else {
        // Narrow but not tiny: prioritise the active work area instead of
        // fixed thirds. Models collapses to a one-row summary and Preview
        // to a compact status strip — unless either is the active pane.
        let total = chunks[1].height;
        let summary_h = if app.pane != Pane::Models { 1 } else { 0 };
        let status_h = if app.pane != Pane::Preview { 3.min(total.saturating_sub(summary_h)) } else { 0 };
        let active_h = total.saturating_sub(summary_h).saturating_sub(status_h);
        let mut y = chunks[1].y;
        if summary_h > 0 {
            frame.render_widget(
                Paragraph::new(models_summary_line(app)),
                Rect::new(chunks[1].x, y, chunks[1].width, summary_h),
            );
            y += summary_h;
        }
        let active = Rect::new(chunks[1].x, y, chunks[1].width, active_h);
        match app.pane {
            Pane::Models => render_models(frame, active, app),
            Pane::Preview => render_preview(frame, active, app),
            _ => render_middle(frame, active, app),
        }
        if status_h > 0 {
            render_status_compact(frame, Rect::new(chunks[1].x, y + active_h, chunks[1].width, status_h), app);
        }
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
        Pane::Smart => render_smart(frame, area, app),
        _ => render_configure(frame, area, app),
    }
}

/// One-row model summary for the narrow stack: enough to know what is
/// selected without spending pane height on the full list.
fn models_summary_line(app: &App) -> Line<'static> {
    let name = app.models.get(app.selected).map(|m| m.display_name.as_str()).unwrap_or("none");
    let total = app.models.len();
    let pos = if total == 0 { 0 } else { app.selected + 1 };
    Line::from(format!("Models: ▶ {name} ({pos} of {total})"))
}

/// Compact status strip for the narrow stack: the plan verdict plus the
/// current status line, nothing else.
fn render_status_compact(frame: &mut Frame, area: Rect, app: &App) {
    let plan_line = match &app.plan {
        Some(p) if p.feasible => "plan: FEASIBLE".to_string(),
        Some(p) => format!(
            "plan: INFEASIBLE{}",
            p.shortfall_mib.map_or(String::new(), |s| format!(" (shortfall {s} MiB)"))
        ),
        None => "plan: not run yet (d = dry-run)".to_string(),
    };
    frame.render_widget(
        Paragraph::new(vec![Line::from(format!("{plan_line} · {}", app.status))])
            .wrap(Wrap { trim: false })
            .block(pane_block("Status", false)),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Dropdown, Field};
    use crate::config::default_settings;
    use crate::discovery::ModelEntry;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn test_app() -> App {
        let mut app = App::new(default_settings(), "seppia".into(), None);
        app.models = vec![ModelEntry {
            path: std::path::PathBuf::from("/m/test.gguf"),
            display_name: "test".into(),
            model_id: "test".into(),
            drafter_path: None,
            vision_path: None,
            is_sharded: false,
        }];
        app
    }

    fn buffer_string(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        if buffer.area.width == 0 {
            return String::new();
        }
        buffer
            .content()
            .chunks(buffer.area.width as usize)
            .map(|row| {
                row.iter().fold(String::new(), |mut text, cell| {
                    text.push_str(cell.symbol());
                    text
                })
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn render_full(app: &App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        buffer_string(&terminal)
    }

    fn render_configure_at(app: &App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_configure(frame, Rect::new(0, 0, width, height), app))
            .unwrap();
        buffer_string(&terminal)
    }

    #[test]
    fn tiny_terminal_shows_only_active_pane() {
        let mut app = test_app();
        app.pane = Pane::Models;
        app.status = "idle".into();
        let rendered = render_full(&app, 20, 8);
        assert!(rendered.contains("Models"), "active pane missing:\n{rendered}");
        assert!(!rendered.contains("Configure"), "inactive pane squeezed into tiny terminal:\n{rendered}");
        assert!(!rendered.contains("Preview + Status"), "inactive preview squeezed into tiny terminal:\n{rendered}");
    }

    #[test]
    fn long_configure_value_wraps() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 0;
        app.form.model_id = "m".repeat(100);
        let rendered = render_configure_at(&app, 20, 8);
        assert!(rendered.contains("model-id:"), "selected field missing:\n{rendered}");
        assert!(rendered.contains(&"m".repeat(18)), "long value was not wrapped:\n{rendered}");
    }

    #[test]
    fn dropdown_does_not_cover_selected_field() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 1;
        app.dropdown = Some(Dropdown {
            field: Field::Ctx,
            options: vec!["auto".into(), "4096".into()],
            selected: 0,
        });
        let rendered = render_configure_at(&app, 30, 10);
        assert!(rendered.contains("context:"), "dropdown covered selected field:\n{rendered}");
        assert!(rendered.contains("auto"), "dropdown options missing:\n{rendered}");
    }

    #[test]
    fn wrapped_preceding_value_keeps_selected_field_visible() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 1;
        app.form.model_id = "m".repeat(100);
        let rendered = render_configure_at(&app, 20, 8);
        assert!(rendered.contains("context:"), "selected field was pushed out by wrapped rows:\n{rendered}");
    }

    #[test]
    fn dropdown_keeps_selected_option_visible() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 1;
        app.form.model_id = "test".into();
        app.dropdown = Some(Dropdown {
            field: Field::Ctx,
            options: vec![
                "auto".into(),
                "4096".into(),
                "8192".into(),
                "16384".into(),
                "32768".into(),
                "65536".into(),
                "131072".into(),
                "selected-262144".into(),
                "524288".into(),
                "1048576".into(),
            ],
            selected: 7,
        });
        let rendered = render_configure_at(&app, 30, 10);
        assert!(rendered.contains("context:"), "selected field missing:\n{rendered}");
        assert!(rendered.contains("selected-262144"), "selected dropdown option was scrolled out:\n{rendered}");
    }

    #[test]
    fn narrow_medium_terminal_shows_only_active_pane() {
        let mut app = test_app();
        app.pane = Pane::Models;
        let rendered = render_full(&app, 30, 15);
        assert!(rendered.contains("Models"), "active pane missing:\n{rendered}");
        assert!(!rendered.contains("Configure"), "inactive configure pane squeezed into narrow terminal:\n{rendered}");
        assert!(!rendered.contains("Preview + Status"), "inactive preview squeezed into narrow terminal:\n{rendered}");
    }

    #[test]
    fn tiny_dropdown_keeps_selected_option_visible() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 1;
        app.dropdown = Some(Dropdown {
            field: Field::Ctx,
            options: vec![
                "auto".into(),
                "4096".into(),
                "8192".into(),
                "16384".into(),
                "32768".into(),
                "65536".into(),
                "131072".into(),
                "selected-262144".into(),
                "524288".into(),
                "1048576".into(),
            ],
            selected: 7,
        });
        for height in [1, 3, 4, 5] {
            let rendered = render_configure_at(&app, 30, height);
            assert!(rendered.contains("selected-262144"), "selected option missing at height {height}:\n{rendered}");
        }
    }

    #[test]
    fn tiny_dropdown_uses_active_edit_buffer() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 1;
        app.dropdown = Some(Dropdown {
            field: Field::Ctx,
            options: vec!["auto".into()],
            selected: 0,
        });
        app.editing = Some(crate::app::EditState {
            field: Field::Ctx,
            buffer: "uncommitted".into(),
        });
        let rendered = render_configure_at(&app, 30, 3);
        assert!(rendered.contains("uncommitted"), "active edit buffer was hidden:\n{rendered}");
    }

    #[test]
    fn tiny_configure_wraps_long_values() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 0;
        app.form.model_id = "m".repeat(100);
        let rendered = render_configure_at(&app, 20, 3);
        assert!(rendered.contains(&"m".repeat(18)), "long value was truncated instead of wrapped:\n{rendered}");
    }

    #[test]
    fn smart_pane_renders_summary() {
        let mut app = test_app();
        app.pane = Pane::Smart;
        // Deterministic form: App::new's rescan may have picked up a real
        // home-root model whose long paths would distort the summary.
        app.form = crate::launch::Form::default();
        let rendered = render_full(&app, 40, 28);
        assert!(rendered.contains("Smart Start"), "smart pane missing:\n{rendered}");
        assert!(rendered.contains("test"), "model name missing:\n{rendered}");
        assert!(rendered.contains("mtp=unknown"), "honest unknown missing:\n{rendered}");
        assert!(rendered.contains("preflight"), "preflight line missing:\n{rendered}");
    }

    #[test]
    fn smart_pane_renders_in_tiny_terminal() {
        let mut app = test_app();
        app.pane = Pane::Smart;
        // Must not panic at extreme sizes; the titled block still shows.
        let rendered = render_full(&app, 20, 8);
        assert!(rendered.contains("Smart Start"), "smart pane missing:\n{rendered}");
    }

    #[test]
    fn narrow_medium_stack_prioritizes_active_pane() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        let rendered = render_full(&app, 40, 20);
        assert!(rendered.contains("Configure"), "active pane missing:\n{rendered}");
        assert!(rendered.contains("Models: ▶"), "model summary missing:\n{rendered}");
        assert!(rendered.contains("Status"), "compact status missing:\n{rendered}");
        assert!(
            !rendered.contains("Preview + Status"),
            "full preview squeezed into narrow terminal:\n{rendered}"
        );
    }

    #[test]
    fn narrow_medium_models_pane_shows_list_and_status() {
        let mut app = test_app();
        app.pane = Pane::Models;
        let rendered = render_full(&app, 40, 20);
        assert!(rendered.contains("test"), "model list missing:\n{rendered}");
        assert!(rendered.contains("Models"), "models pane missing:\n{rendered}");
        assert!(rendered.contains("Status"), "compact status missing:\n{rendered}");
        assert!(
            !rendered.contains("Models: ▶"),
            "summary duplicated the active models pane:\n{rendered}"
        );
    }

    #[test]
    fn preview_wraps_long_command() {
        let mut app = test_app();
        app.pane = Pane::Preview;
        // Deterministic short paths + a long model-id: the command must
        // wrap, not truncate at the pane edge.
        app.form = crate::launch::Form::default();
        app.form.model_path = "/m/test.gguf".into();
        app.form.model_id = "z".repeat(80);
        let rendered = render_full(&app, 30, 30);
        assert!(
            rendered.contains(&"z".repeat(20)),
            "long command was truncated instead of wrapped:\n{rendered}"
        );
    }
}
