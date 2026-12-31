//! JS8-MapAware: opens the map window. `--console` prints the station list
//! in the terminal instead (handy for checking the data).
//!
//!   js8-mapaware [--host 127.0.0.1] [--port 2442] [--console] [--window 120]
//!                [--db FILE] [--dump FILE]
//!   js8-mapaware --update-licences          download FCC / ISED data now
//!   js8-mapaware --licences-from DIR        build it from files already downloaded

// On Windows, don't open a console window next to the map (release builds).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use js8_mapaware::client::Client;
use js8_mapaware::model::{Model, now_ms};
use js8_mapaware::licence::{self, Licences, UpdateState};
use js8_mapaware::stations::{self, Kind, Loc};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Args {
    host: Option<String>,
    port: Option<u16>,
    window_min: i64,
    db: PathBuf,
    dump: Option<PathBuf>,
    console: bool,
    update_licences: bool,
    licences_from: Option<PathBuf>,
}

fn args() -> Args {
    let mut a = Args {
        host: None,
        port: None,
        window_min: 120,
        db: dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("JS8-MapAware").join("mapaware.db"),
        dump: None,
        console: false,
        update_licences: false,
        licences_from: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().unwrap_or_else(|| { eprintln!("{k} needs a value"); std::process::exit(2) });
        match k.as_str() {
            "--host" => a.host = Some(v()),
            "--port" => a.port = Some(v().parse().expect("--port number")),
            "--window" => a.window_min = v().parse().expect("--window minutes"),
            "--db" => a.db = PathBuf::from(v()),
            "--dump" => a.dump = Some(PathBuf::from(v())),
            "--console" => a.console = true,
            "--update-licences" => a.update_licences = true,
            "--licences-from" => a.licences_from = Some(PathBuf::from(v())),
            "-V" | "--version" => {
                // An update runs this to check the new program (src/update.rs).
                println!("JS8-MapAware {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-h" | "--help" => {
                println!("js8-mapaware [--host H] [--port 2442] [--console] [--window MINUTES (console)] [--db FILE] [--dump FILE]");
                println!("js8-mapaware --update-licences | --licences-from DIR");
                std::process::exit(0);
            }
            _ => { eprintln!("unknown option {k}"); std::process::exit(2) }
        }
    }
    a
}

fn age(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m", s / 60) } else { format!("{}h{:02}m", s / 3600, s / 60 % 60) }
}

fn print(m: &Model, window_ms: i64, lic: &mut Option<Licences>) {
    let now = now_ms();
    let mut list = stations::build(m, window_ms, now);
    if let Some(l) = lic {
        l.fill(&mut list);
    }
    let mutual = list.iter().filter(|s| s.kind == Kind::Mutual).count();
    let placed = list.iter().filter(|s| s.latlon.is_some()).count();
    println!(
        "\n=== {}  me: {} {}  dial: {:.3} MHz  | {} stations ({} mutual, {} heartbeat, {} on map, {} no grid)",
        chrono::Utc::now().format("%H:%M:%SZ"),
        if m.my_call.is_empty() { "?" } else { &m.my_call },
        m.my_grid,
        m.my_dial / 1e6,
        list.len(),
        mutual,
        list.iter().filter(|s| s.via_hb).count(),
        placed,
        list.len() - placed
    );
    println!("    {}", m.status);
    println!("{:<10} {:<7} {:<7} {:<5} {:>6} {:>9} {:>6} {:>4} {:>7}", "CALL", "TYPE", "GRID", "FROM", "I-HEAR", "HEARS-ME", "OFFSET", "HB", "LAST");
    for s in &list {
        println!(
            "{:<10} {:<7} {:<7} {:<5} {:>+6.0} {:>9} {:>6.0} {:>4} {:>7}",
            s.call,
            if s.kind == Kind::Mutual { "MUTUAL" } else { "heard" },
            if s.grid.is_empty() { "-" } else { &s.grid },
            match s.loc { Loc::Js8Call => "js8", Loc::StatRep => "statrep", Loc::Text => "text", Loc::Cache => "cache", Loc::Fcc => "FCC", Loc::Ised => "ISED", Loc::None => "-" },
            s.snr_rx,
            s.snr_tx.map(|v| format!("{v:+}")).unwrap_or_else(|| "-".into()),
            s.offset,
            if s.via_hb { "HB" } else { "" },
            age(now - s.last_seen)
        );
    }
}

fn main() {
    let a = args();
    if let Some(dir) = &a.licences_from {
        match licence::build_from_dir(dir, &licence::default_path()) {
            Ok(m) => println!("Built {}: {m}", licence::default_path().display()),
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        }
        return;
    }
    if a.update_licences {
        let state = Arc::new(Mutex::new(UpdateState::Idle));
        let s2 = state.clone();
        let watch = std::thread::spawn(move || {
            let mut last = String::new();
            loop {
                std::thread::sleep(Duration::from_millis(500));
                match &*s2.lock().unwrap() {
                    UpdateState::Running(t) if *t != last => { println!("{t}"); last = t.clone(); }
                    UpdateState::Running(_) | UpdateState::Idle => {}
                    _ => break,
                }
            }
        });
        let r = licence::update(&licence::default_path(), &state);
        *state.lock().unwrap() = UpdateState::Done(String::new());
        let _ = watch.join();
        match r {
            Ok(m) => println!("{m}"),
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        }
        return;
    }
    let model = match Model::open(&a.db) {
        Ok(m) => m,
        Err(e) => { eprintln!("Can't open {}: {e}", a.db.display()); std::process::exit(1) }
    };
    let model = Arc::new(Mutex::new(model));
    if !a.console {
        let mut viewport = eframe::egui::ViewportBuilder::default()
            .with_title(concat!("JS8-MapAware ", env!("CARGO_PKG_VERSION")))
            .with_app_id("js8-mapaware")
            .with_icon(std::sync::Arc::new(window_icon()))
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0]);
        // Open where it was last closed, at the same size.
        if let Some((pos, size, maxed)) = js8_mapaware::app::saved_window() {
            viewport = viewport.with_position(pos).with_inner_size(size).with_maximized(maxed);
        }
        let options = eframe::NativeOptions { viewport, ..Default::default() };
        let (host, port, dump) = (a.host, a.port, a.dump);
        let r = eframe::run_native(
            "JS8-MapAware",
            options,
            Box::new(move |cc| Ok(Box::new(js8_mapaware::app::SharedApp::new(cc, model, host, port, dump)))),
        );
        if let Err(e) = r {
            eprintln!("Couldn't open the map window: {e}");
            std::process::exit(1);
        }
        // Updated: start the new program, with the same options.
        if let Some(exe) = js8_mapaware::update::RESTART.lock().unwrap().take()
            && let Err(e) = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).spawn()
        {
            eprintln!("Updated, but couldn't start {}: {e}", exe.display());
        }
        return;
    }
    println!("JS8-MapAware (receive only) — data file {}", a.db.display());
    let host = a.host.unwrap_or_else(|| js8_mapaware::app::JS8_DEFAULT_HOST.into());
    let port = a.port.unwrap_or(js8_mapaware::app::JS8_DEFAULT_PORT);
    let _client = Client::start(host, port, model.clone(), Arc::new(|| {}), a.dump);
    let window_ms = a.window_min * 60_000;
    let mut lic = Licences::open(&licence::default_path());
    let mut last_gen = u64::MAX;
    let mut quiet = 0;
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let m = model.lock().unwrap();
        quiet += 1;
        if m.generation != last_gen || quiet >= 12 {
            last_gen = m.generation;
            quiet = 0;
            print(&m, window_ms, &mut lic);
        }
    }
}

/// The window / taskbar icon (built into the program).
fn window_icon() -> eframe::egui::IconData {
    let png = include_bytes!("../assets/icon/js8-mapaware-256.png");
    match image::load_from_memory(png) {
        Ok(img) => {
            let img = img.into_rgba8();
            let (width, height) = img.dimensions();
            eframe::egui::IconData { rgba: img.into_raw(), width, height }
        }
        Err(_) => eframe::egui::IconData::default(),
    }
}
