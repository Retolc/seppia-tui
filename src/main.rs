//! seppia-tui entry point: terminal setup, event loop, cleanup.

use crossterm::event::{self, Event};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use crossterm::{execute, terminal::{EnterAlternateScreen, LeaveAlternateScreen}};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use seppia_tui::app::App;
use seppia_tui::config::{config_path, load_config, resolve_exe};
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

/// Headless inspection: resolve a saved/built-in profile exactly like the
/// Profiles pane does and print the form it fills plus the final argv.
fn print_profile(name: Option<&str>) -> io::Result<()> {
    let settings = load_config(&config_path());
    let exe = resolve_exe(&settings);
    let supported = detect_supported_flags(&exe)
        .or_else(|| Some(KNOWN_GOOD_FLAGS.iter().map(|s| s.to_string()).collect()));
    let mut app = App::new(settings, exe, supported);
    let idx = match name {
        Some(n) => app.settings.profiles.iter().position(|p| p.name == n),
        None => Some(0),
    };
    let Some(idx) = idx else {
        println!("no profile named {:?}", name);
        return Ok(());
    };
    app.load_profile(idx);
    let profile_name = app.settings.profiles[idx].name.clone();
    println!("profile: {profile_name}");
    println!("status: {}", app.status);
    for field in seppia_tui::app::configure_fields().iter() {
        println!("  {:<18} {}", seppia_tui::app::field_label(*field), seppia_tui::app::field_value(&app.form, *field));
    }
    println!("argv: {}", seppia_tui::launch::preview_command(&app.form, app.supported_ref()));
    Ok(())
}

/// Headless capability inspection: probe the engine for one model and print
/// the facts the Configure filtering is built on. Diagnostic aid for
/// verifying what the TUI will offer for a given model.
fn print_model_facts(path: &str) -> io::Result<()> {
    use seppia_tui::capabilities::{ctx_options, drafter_options, kv_options, ModelFacts, Support};
    let settings = load_config(&config_path());
    let exe = resolve_exe(&settings);
    let model = std::path::Path::new(path);
    println!("model: {path}");
    match seppia_tui::capabilities::read_gguf_info(model) {
        Some(info) => println!("gguf:   architecture={:?} context_length={:?}", info.architecture, info.context_length),
        None => println!("gguf:   unreadable"),
    }
    let mut facts = ModelFacts::default();
    if let Some(info) = seppia_tui::capabilities::read_gguf_info(model) {
        facts.architecture = info.architecture;
        facts.context_limit = info.context_length;
    }
    match seppia_tui::launch::probe_model_facts(&exe, path) {
        Some(doctor) => {
            println!("doctor: family={:?} dflash2={:?} mmproj={:?}", doctor.architecture, doctor.dflash2, doctor.mmproj);
            facts.merge(doctor);
        }
        None => println!("doctor: probe failed"),
    }
    facts.kv_formats = seppia_tui::launch::probe_model_kv_formats(&exe, path);
    println!("kv:     supported={:?}", facts.kv_formats);
    for (backend, slot) in [
        ("dspark", &mut facts.dspark),
        ("mtp", &mut facts.mtp),
        ("suffix", &mut facts.suffix),
        ("hybrid", &mut facts.hybrid),
    ] {
        *slot = seppia_tui::launch::probe_drafter_backend(&exe, path, backend).unwrap_or(Support::Unknown);
        println!("drafter {backend}: {slot:?}");
    }
    println!("--> drafter options: {:?}", drafter_options(Some(&facts)));
    println!("--> kv options:      {:?}", kv_options(Some(&facts)));
    println!("--> ctx options:     {:?}", ctx_options(Some(&facts)));
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--print-profile") {
        return print_profile(args.get(2).map(String::as_str));
    }
    if args.get(1).map(String::as_str) == Some("--print-model-facts") {
        return match args.get(2) {
            Some(path) => print_model_facts(path),
            None => Err(io::Error::new(io::ErrorKind::InvalidInput, "usage: seppia-tui --print-model-facts <model.gguf>")),
        };
    }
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
    let save_result = app.save_settings();
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    if result.is_ok() {
        save_result?;
    }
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
