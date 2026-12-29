//! seppia-tui entry point: terminal setup, event loop, cleanup.

use crossterm::event::{self, Event};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use crossterm::{execute, terminal::{EnterAlternateScreen, LeaveAlternateScreen}};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use seppia_tui::app::App;
use seppia_tui::config::{config_path, load_config, resolve_exe, save_config};
use seppia_tui::launch::{parse_supported_flags, KNOWN_GOOD_FLAGS};
use seppia_tui::ui;
use std::io::{self, Stdout};
use std::process::Command;
use std::time::Duration;

fn detect_supported_flags(exe: &str) -> Option<Vec<String>> {
    let out = Command::new(exe).arg("serve").arg("--help-all").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let flags = parse_supported_flags(&String::from_utf8_lossy(&out.stdout));
    if flags.is_empty() {
        None
    } else {
        Some(flags)
    }
}

fn main() -> io::Result<()> {
    let settings = load_config(&config_path());
    let exe = resolve_exe(&settings);
    let supported = detect_supported_flags(&exe)
        .or_else(|| Some(KNOWN_GOOD_FLAGS.iter().map(|s| s.to_string()).collect()));

    let mut app = App::new(settings, exe, supported);

    enable_raw_mode()?;
    let mut stdout: Stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run(&mut terminal, &mut app);

    // Always restore the terminal, even on error (plan §10 step 6).
    app.do_stop();
    let _ = save_config(&config_path(), &app.settings);
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn run(terminal: &mut Terminal<CrosstermBackend<Stdout>>, app: &mut App) -> io::Result<()> {
    loop {
        app.drain_msgs();
        terminal.draw(|frame| ui::render(frame, app))?;
        if app.quit {
            break;
        }
        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(key) = event::read()? {
                if app.handle_key(key) {
                    break;
                }
            }
        }
    }
    Ok(())
}
