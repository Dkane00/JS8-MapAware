//! A pretend JS8Call for testing JS8-MapAware without a radio.
//!
//!   fake-js8call [--port 2443] [--mycall W6MZT] [--fast]
//!
//! It listens like JS8Call's TCP API and plays out made-up stations:
//! heartbeats with grids, plain spots, SNR reports to "my" call (mutual), a
//! station that never sends a grid. It answers
//! the information requests JS8-MapAware sends, and prints any request it
//! does not expect (none should ever be a transmit command).
//! Use a port other than 2442 so it can't clash with the real JS8Call.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DIAL: f64 = 7_078_000.0;

/// (call, grid, snr, offset). An empty grid = never sends one.
const STATIONS: &[(&str, &str, i32, i32)] = &[
    ("K1FAKE", "FN42", -8, 1050),
    ("N2TEST", "FN20", -15, 1210),
    ("W3DEMO", "", -4, 1330),
    ("K4MOCK", "EM73", -11, 1495),
    ("N5SIM", "EM12KX", -19, 1620),
    ("W7FAUX", "DN31", -2, 1780),
    ("K9DUMY", "EN52", 3, 1905),
    ("AB0TRY", "DM79", -21, 2040),
];

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

#[derive(Default)]
struct Band {
    /// offset -> (call, text, snr, utc)
    activity: Vec<(i32, String, String, i32, i64)>,
    /// call -> (grid, snr, utc)
    calls: Vec<(String, String, i32, i64)>,
}

impl Band {
    fn heard(&mut self, call: &str, grid: &str, offset: i32, text: &str, snr: i32) {
        let t = now_ms();
        self.activity.retain(|a| a.0 != offset);
        self.activity.push((offset, call.into(), text.into(), snr, t));
        self.calls.retain(|c| c.0 != call);
        self.calls.push((call.into(), grid.into(), snr, t));
    }
}

fn line(kind: &str, value: &str, params: Value) -> String {
    format!("{}\n", json!({"type": kind, "value": value, "params": params}))
}

/// MCForms "#MDHm" fill-in time code for a moment (UTC).
fn datecode(ms: i64) -> String {
    use chrono::{Datelike, Timelike};
    let t = chrono::DateTime::from_timestamp_millis(ms).unwrap();
    let l = |v: u32| char::from(b'A' + v as u8);
    let day = if t.day() <= 26 { l(t.day() - 1) } else { char::from(b'0' + (t.day() - 27) as u8) };
    let m = t.minute() / 2;
    let min = if m < 26 { l(m) } else { char::from(b'0' + (m - 26) as u8) };
    format!("{}{}{}{}", l(t.month() - 1), day, l(t.hour()), min)
}

fn main() {
    let mut port = 2443u16;
    let mut mycall = "W6MZT".to_string();
    let mut step = Duration::from_secs(6);
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--port" => port = it.next().and_then(|v| v.parse().ok()).expect("--port number"),
            "--mycall" => mycall = it.next().expect("--mycall CALL").to_uppercase(),
            "--fast" => step = Duration::from_millis(300),
            _ => {
                eprintln!("fake-js8call [--port 2443] [--mycall W6MZT] [--fast]");
                std::process::exit(2)
            }
        }
    }
    let band = Arc::new(Mutex::new(Band::default()));
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind port");
    println!("fake JS8Call on 127.0.0.1:{port}, my call {mycall}");
    for conn in listener.incoming().flatten() {
        let band = band.clone();
        let mycall = mycall.clone();
        thread::spawn(move || serve(conn, band, mycall, step));
    }
}

fn serve(conn: TcpStream, band: Arc<Mutex<Band>>, mycall: String, step: Duration) {
    println!("client connected");
    let out = Arc::new(Mutex::new(conn.try_clone().unwrap()));
    // Answer requests.
    {
        let out = out.clone();
        let band = band.clone();
        let mycall = mycall.clone();
        thread::spawn(move || {
            for req in BufReader::new(conn).lines().map_while(Result::ok) {
                let v: Value = serde_json::from_str(&req).unwrap_or(Value::Null);
                let kind = v["type"].as_str().unwrap_or("");
                let reply = match kind {
                    "STATION.GET_CALLSIGN" => line("STATION.CALLSIGN", &mycall, json!({})),
                    "STATION.GET_GRID" => line("STATION.GRID", "CM87", json!({})),
                    "STATION.GET_INFO" => line("STATION.INFO", "", json!({})),
                    "RIG.GET_FREQ" => line("RIG.FREQ", "", json!({"DIAL": DIAL, "FREQ": DIAL + 1500.0, "OFFSET": 1500})),
                    "RX.GET_BAND_ACTIVITY" => {
                        let b = band.lock().unwrap();
                        let mut p = serde_json::Map::new();
                        for (off, _, text, snr, utc) in &b.activity {
                            p.insert(off.to_string(), json!({"DIAL": DIAL, "FREQ": DIAL + *off as f64, "OFFSET": off, "SNR": snr, "TEXT": text, "UTC": utc}));
                        }
                        p.insert("_ID".into(), json!(1));
                        line("RX.BAND_ACTIVITY", "", Value::Object(p))
                    }
                    "RX.GET_CALL_ACTIVITY" => {
                        let b = band.lock().unwrap();
                        let mut p = serde_json::Map::new();
                        for (call, grid, snr, utc) in &b.calls {
                            p.insert(call.clone(), json!({"GRID": grid, "SNR": snr, "UTC": utc}));
                        }
                        p.insert("_ID".into(), json!(2));
                        line("RX.CALL_ACTIVITY", "", Value::Object(p))
                    }
                    other => {
                        println!("!! unexpected request: {other}  ({req})");
                        continue;
                    }
                };
                if out.lock().unwrap().write_all(reply.as_bytes()).is_err() {
                    break;
                }
            }
            println!("client gone");
        });
    }
    // Play out the made-up band.
    let mut n = 0usize;
    loop {
        thread::sleep(step);
        let (call, grid, snr, off) = STATIONS[n % STATIONS.len()];
        let snr = snr + (n as i32 % 5) - 2;
        let mut msgs = Vec::new();
        match (n + n / STATIONS.len()) % 4 {
            // Heartbeat: RX.DIRECTED to @HB plus a spot.
            0 => {
                let text = format!("{call}: @HB HEARTBEAT {grid}").trim().to_string();
                band.lock().unwrap().heard(call, grid, off, &text, snr);
                msgs.push(line("RX.DIRECTED", &text, json!({"FROM": call, "TO": "@HB", "CMD": " HEARTBEAT", "GRID": grid, "TEXT": text, "SNR": snr, "DIAL": DIAL, "FREQ": DIAL + off as f64, "OFFSET": off, "UTC": now_ms()})));
                msgs.push(line("RX.SPOT", "", json!({"CALL": call, "GRID": grid, "SNR": snr, "DIAL": DIAL, "FREQ": DIAL + off as f64, "OFFSET": off})));
            }
            // Plain spot (CQ).
            1 => {
                let text = format!("{call}: @ALLCALL CQ CQ {grid}").trim().to_string();
                band.lock().unwrap().heard(call, grid, off, &text, snr);
                msgs.push(line("RX.SPOT", "", json!({"CALL": call, "GRID": grid, "SNR": snr, "DIAL": DIAL, "FREQ": DIAL + off as f64, "OFFSET": off})));
            }
            // SNR report to me, only from some stations -> they become mutual.
            2 if !n.is_multiple_of(3) => {
                let rep = format!("{:+03}", -20 + (n as i32 % 15));
                let text = format!("{call}: {mycall} SNR {rep}");
                band.lock().unwrap().heard(call, grid, off, &text, snr);
                msgs.push(line("RX.DIRECTED", &text, json!({"FROM": call, "TO": mycall, "CMD": " SNR", "EXTRA": rep, "TEXT": text, "SNR": snr, "DIAL": DIAL, "FREQ": DIAL + off as f64, "OFFSET": off, "UTC": now_ms()})));
            }
            // Two other stations working each other (band activity only,
            // as JS8Call shows traffic that isn't to us or our groups).
            2 => {
                let (other, _, _, _) = STATIONS[(n + 3) % STATIONS.len()];
                let text = format!("{call}: {other} HOW COPY? ♢");
                band.lock().unwrap().heard(call, grid, off, &text, snr);
                msgs.push(line("RX.ACTIVITY", &format!("{call}: {other} HOW COPY? "), json!({"DIAL": DIAL, "FREQ": DIAL + off as f64, "OFFSET": off, "SNR": snr, "UTC": now_ms()})));
            }
            // A CommStat StatRep to @MAGNET, from every third station.
            3 if n.is_multiple_of(3) => {
                let text = format!("{call}: @MAGNET ,{grid},3,T{:02},111111111111,ALL OK,{{&%}}", n % 100);
                band.lock().unwrap().heard(call, grid, off, &text, snr);
                msgs.push(line("RX.DIRECTED", &text, json!({"FROM": call, "TO": "@MAGNET", "CMD": "", "GRID": "", "TEXT": text, "SNR": snr, "DIAL": DIAL, "FREQ": DIAL + off as f64, "OFFSET": off, "UTC": now_ms()})));
            }
            // An MCForm (from four series) to @SITREP, from some others.
            3 if n % 3 == 1 => {
                let st = ["NJ", "CO", "TX", "IL", "GA"][n % 5];
                let form = ["104", "305", "505", "701"][(n / 3) % 4];
                let text = format!("{call}: @SITREP F!{form} 1{}0 ST[{st}]GR[{grid}] all quiet here #{}", if n.is_multiple_of(2) { "0" } else { "E" }, datecode(now_ms()));
                band.lock().unwrap().heard(call, grid, off, &text, snr);
                msgs.push(line("RX.DIRECTED", &text, json!({"FROM": call, "TO": "@SITREP", "CMD": "", "GRID": "", "TEXT": text, "SNR": snr, "DIAL": DIAL, "FREQ": DIAL + off as f64, "OFFSET": off, "UTC": now_ms()})));
            }
            _ => {}
        }
        let mut o = out.lock().unwrap();
        for m in msgs {
            if o.write_all(m.as_bytes()).is_err() {
                return;
            }
        }
        n += 1;
    }
}
