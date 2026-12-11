//! Phase 1: a text-only station list in the terminal, to check the data
//! before the map is built.
//!
//!   js8-mapaware [--host 127.0.0.1] [--port 2442] [--window 120]
//!                [--db FILE] [--dump FILE]

use js8_mapaware::client::Client;
use js8_mapaware::model::{Model, now_ms};
use js8_mapaware::stations::{self, Kind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Args {
    host: String,
    port: u16,
    window_min: i64,
    db: PathBuf,
    dump: Option<PathBuf>,
}

fn args() -> Args {
    let mut a = Args {
        host: "127.0.0.1".into(),
        port: 2442,
        window_min: 120,
        db: dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("JS8-MapAware").join("mapaware.db"),
        dump: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().unwrap_or_else(|| { eprintln!("{k} needs a value"); std::process::exit(2) });
        match k.as_str() {
            "--host" => a.host = v(),
            "--port" => a.port = v().parse().expect("--port number"),
            "--window" => a.window_min = v().parse().expect("--window minutes"),
            "--db" => a.db = PathBuf::from(v()),
            "--dump" => a.dump = Some(PathBuf::from(v())),
            "-h" | "--help" => {
                println!("js8-mapaware [--host H] [--port 2442] [--window MINUTES] [--db FILE] [--dump FILE]");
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

fn print(m: &Model, window_ms: i64) {
    let now = now_ms();
    let list = stations::build(m, window_ms, now);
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
    println!("{:<10} {:<7} {:<7} {:>6} {:>9} {:>6} {:>4} {:>7}", "CALL", "TYPE", "GRID", "I-HEAR", "HEARS-ME", "OFFSET", "HB", "LAST");
    for s in &list {
        println!(
            "{:<10} {:<7} {:<7} {:>+6.0} {:>9} {:>6.0} {:>4} {:>7}",
            s.call,
            if s.kind == Kind::Mutual { "MUTUAL" } else { "heard" },
            if s.grid.is_empty() { "-" } else { &s.grid },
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
    let model = match Model::open(&a.db) {
        Ok(m) => m,
        Err(e) => { eprintln!("Can't open {}: {e}", a.db.display()); std::process::exit(1) }
    };
    println!("JS8-MapAware (receive only) — data file {}", a.db.display());
    let model = Arc::new(Mutex::new(model));
    let _client = Client::start(a.host, a.port, model.clone(), Arc::new(|| {}), a.dump);
    let window_ms = a.window_min * 60_000;
    let mut last_gen = u64::MAX;
    let mut quiet = 0;
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let m = model.lock().unwrap();
        quiet += 1;
        if m.generation != last_gen || quiet >= 12 {
            last_gen = m.generation;
            quiet = 0;
            print(&m, window_ms);
        }
    }
}
