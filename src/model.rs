//! Everything JS8-MapAware has heard, kept in memory for speed and saved to a
//! small SQLite file so it survives a restart (7 days, like Spotter).
//!
//! The rules for turning JS8Call's messages into records follow JS8Map
//! Spotter by KW3KW (GPL-3.0); see NOTICE.md.

use crate::api::{self, Directed, Event, Heard};
use crate::grid;
use rusqlite::{Connection, params};
use std::collections::HashSet;
use std::path::Path;

pub const KEEP_DAYS: i64 = 7;
const DAY_MS: i64 = 24 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Spot,
    Directed,
    BandActivity,
    CallActivity,
}

impl Source {
    fn code(self) -> i64 {
        self as i64
    }
    fn from_code(c: i64) -> Source {
        match c {
            1 => Source::Directed,
            2 => Source::BandActivity,
            3 => Source::CallActivity,
            _ => Source::Spot,
        }
    }
}

/// One sighting of a station.
#[derive(Debug, Clone)]
pub struct SpotRec {
    pub call: String,
    pub grid: String,
    pub snr: f64,
    pub dial: f64,
    pub offset: f64,
    pub speed: i64,
    pub ts: i64,
    pub source: Source,
}

/// A directed message, or an SNR report worked out from band activity or
/// from our own transmissions.
#[derive(Debug, Clone)]
pub struct DirectedRec {
    pub from: String,
    pub to: String,
    pub text: String,
    pub cmd: String,
    /// The SNR the sender reports for the station it addresses.
    pub rsnr: Option<i32>,
    /// How well we heard the sender.
    pub snr: f64,
    pub dial: f64,
    pub offset: f64,
    pub ts: i64,
}

/// A line of band activity text, kept only when a station's text changes.
#[derive(Debug, Clone)]
pub struct BandTextRec {
    pub call: String,
    pub text: String,
    pub snr: f64,
    pub dial: f64,
    pub offset: f64,
    pub ts: i64,
}

#[derive(Default)]
pub struct Model {
    pub my_call: String,
    pub my_grid: String,
    pub my_dial: f64,
    pub connected: bool,
    pub status: String,
    pub spots: Vec<SpotRec>,
    pub directed: Vec<DirectedRec>,
    pub band_text: Vec<BandTextRec>,
    /// Stations JS8Call reports with a decode time before this are ignored
    /// (set when JS8Call's lists are cleared).
    pub clear_ms: i64,
    /// Goes up by one on every change, so a screen knows when to redraw.
    pub generation: u64,
    /// Stations in JS8Call's last band activity list (to spot a clear).
    last_band_count: usize,
    /// Decodes already stored from JS8Call's lists: (call, source, decode time).
    /// JS8Call re-sends whole lists on every poll; each decode counts once.
    seen: HashSet<(String, Source, i64)>,
    db: Option<Connection>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The number after "SNR" in a report like "K1ABC: W6MZT SNR -05".
/// None for questions (SNR?) and HEARING lists.
pub fn snr_in_text(text: &str) -> Option<i32> {
    let up = text.to_ascii_uppercase();
    if up.contains("SNR?") || up.contains("HEARING") {
        return None;
    }
    let words: Vec<&str> = up.split_whitespace().collect();
    let i = words.iter().position(|w| *w == "SNR")?;
    let n = words.get(i + 1)?.trim_start_matches('+');
    n.parse().ok()
}

fn int_text(s: &str) -> Option<i32> {
    let s = s.trim();
    if s.is_empty() { None } else { s.trim_start_matches('+').parse().ok() }
}

impl Model {
    /// A model with no file behind it (for tests and the fake server).
    pub fn in_memory() -> Model {
        Model::default()
    }

    /// Open (or create) the database file and load the last 7 days.
    pub fn open(path: &Path) -> rusqlite::Result<Model> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS spots(call TEXT, grid TEXT, snr REAL, dial REAL,
                 offset REAL, speed INTEGER, ts INTEGER, source INTEGER);
             CREATE INDEX IF NOT EXISTS spots_ts ON spots(ts);
             CREATE TABLE IF NOT EXISTS directed(from_call TEXT, to_call TEXT, text TEXT,
                 cmd TEXT, rsnr INTEGER, snr REAL, dial REAL, offset REAL, ts INTEGER);
             CREATE INDEX IF NOT EXISTS directed_ts ON directed(ts);
             CREATE TABLE IF NOT EXISTS band_text(call TEXT, text TEXT, snr REAL, dial REAL,
                 offset REAL, ts INTEGER);
             CREATE INDEX IF NOT EXISTS band_text_ts ON band_text(ts);
             CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT);",
        )?;
        let mut m = Model { db: Some(db), ..Model::default() };
        m.load()?;
        Ok(m)
    }

    fn load(&mut self) -> rusqlite::Result<()> {
        let since = now_ms() - KEEP_DAYS * DAY_MS;
        let db = self.db.as_ref().unwrap();
        db.execute("DELETE FROM spots WHERE ts < ?1", [since])?;
        db.execute("DELETE FROM directed WHERE ts < ?1", [since])?;
        db.execute("DELETE FROM band_text WHERE ts < ?1", [since])?;

        let mut st = db.prepare("SELECT call,grid,snr,dial,offset,speed,ts,source FROM spots ORDER BY ts")?;
        self.spots = st
            .query_map([], |r| {
                Ok(SpotRec {
                    call: r.get(0)?,
                    grid: r.get(1)?,
                    snr: r.get(2)?,
                    dial: r.get(3)?,
                    offset: r.get(4)?,
                    speed: r.get(5)?,
                    ts: r.get(6)?,
                    source: Source::from_code(r.get(7)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        let mut st = db.prepare(
            "SELECT from_call,to_call,text,cmd,rsnr,snr,dial,offset,ts FROM directed ORDER BY ts",
        )?;
        self.directed = st
            .query_map([], |r| {
                Ok(DirectedRec {
                    from: r.get(0)?,
                    to: r.get(1)?,
                    text: r.get(2)?,
                    cmd: r.get(3)?,
                    rsnr: r.get(4)?,
                    snr: r.get(5)?,
                    dial: r.get(6)?,
                    offset: r.get(7)?,
                    ts: r.get(8)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let mut st = db.prepare("SELECT call,text,snr,dial,offset,ts FROM band_text ORDER BY ts")?;
        self.band_text = st
            .query_map([], |r| {
                Ok(BandTextRec {
                    call: r.get(0)?,
                    text: r.get(1)?,
                    snr: r.get(2)?,
                    dial: r.get(3)?,
                    offset: r.get(4)?,
                    ts: r.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let setting = |k: &str| -> Option<String> {
            db.query_row("SELECT value FROM settings WHERE key=?1", [k], |r| r.get(0)).ok()
        };
        self.my_call = setting("my_call").unwrap_or_default();
        self.my_grid = setting("my_grid").unwrap_or_default();
        self.clear_ms = setting("clear_ms").and_then(|v| v.parse().ok()).unwrap_or(0);
        for s in &self.spots {
            if matches!(s.source, Source::BandActivity | Source::CallActivity) {
                self.seen.insert((s.call.clone(), s.source, s.ts));
            }
        }
        Ok(())
    }

    fn save_setting(&self, key: &str, value: &str) {
        if let Some(db) = &self.db {
            let _ = db.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [key, value],
            );
        }
    }

    /// Drop anything older than 7 days (call now and then).
    pub fn purge(&mut self, now: i64) {
        let since = now - KEEP_DAYS * DAY_MS;
        self.spots.retain(|s| s.ts >= since);
        self.directed.retain(|d| d.ts >= since);
        self.band_text.retain(|b| b.ts >= since);
        self.seen.retain(|k| k.2 >= since);
        if let Some(db) = &self.db {
            let _ = db.execute("DELETE FROM spots WHERE ts < ?1", [since]);
            let _ = db.execute("DELETE FROM directed WHERE ts < ?1", [since]);
            let _ = db.execute("DELETE FROM band_text WHERE ts < ?1", [since]);
        }
    }

    fn add_spot(&mut self, h: &Heard, ts: i64, source: Source) {
        if h.call.is_empty() || h.call.len() > 12 {
            return;
        }
        if matches!(source, Source::BandActivity | Source::CallActivity)
            && !self.seen.insert((h.call.clone(), source, ts))
        {
            return;
        }
        let rec = SpotRec {
            call: h.call.clone(),
            grid: grid::clean_grid(&h.grid),
            snr: h.snr,
            dial: h.dial,
            offset: h.offset,
            speed: h.speed,
            ts,
            source,
        };
        if let Some(db) = &self.db {
            let _ = db.execute(
                "INSERT INTO spots VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![rec.call, rec.grid, rec.snr, rec.dial, rec.offset, rec.speed, rec.ts, rec.source.code()],
            );
        }
        self.spots.push(rec);
        self.generation += 1;
    }

    fn add_directed(&mut self, rec: DirectedRec) {
        if let Some(db) = &self.db {
            let _ = db.execute(
                "INSERT INTO directed VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![rec.from, rec.to, rec.text, rec.cmd, rec.rsnr, rec.snr, rec.dial, rec.offset, rec.ts],
            );
        }
        self.directed.push(rec);
        self.generation += 1;
    }

    fn add_band_text(&mut self, rec: BandTextRec) {
        if let Some(db) = &self.db {
            let _ = db.execute(
                "INSERT INTO band_text VALUES(?1,?2,?3,?4,?5,?6)",
                params![rec.call, rec.text, rec.snr, rec.dial, rec.offset, rec.ts],
            );
        }
        self.band_text.push(rec);
        self.generation += 1;
    }

    pub fn set_connected(&mut self, up: bool, status: &str) {
        self.connected = up;
        self.status = status.to_string();
        self.generation += 1;
    }

    fn note_dial(&mut self, dial: f64) {
        if dial <= 0.0 {
            return;
        }
        // A change of band keeps older stations on record; the station list
        // only shows the band we're on.
        if self.my_dial != dial {
            self.my_dial = dial;
            self.generation += 1;
        }
    }

    /// Take in one message from JS8Call.
    pub fn apply(&mut self, ev: Event, now: i64) {
        match ev {
            Event::Spot(h) => {
                self.note_dial(h.dial);
                self.add_spot(&h, now, Source::Spot);
            }
            Event::Directed(d) => self.apply_directed(d, now),
            Event::BandActivity(list) => self.apply_band_activity(list, now),
            Event::CallActivity(list) => {
                for h in list {
                    if self.clear_ms > 0 && h.utc_ms > 0 && h.utc_ms < self.clear_ms {
                        continue;
                    }
                    let ts = if h.utc_ms > 0 { h.utc_ms } else { now };
                    self.add_spot(&h, ts, Source::CallActivity);
                }
            }
            Event::MyStation { call, grid } => {
                if !call.is_empty() && call != self.my_call {
                    self.my_call = call;
                    self.save_setting("my_call", &self.my_call.clone());
                    self.generation += 1;
                }
                // STATION.INFO can carry a 4-character grid; don't let it
                // replace the 6-character one JS8Call gave for the same square.
                let shorter = grid.len() < self.my_grid.len() && self.my_grid.starts_with(&grid);
                if !grid.is_empty() && grid != self.my_grid && !shorter {
                    self.my_grid = grid;
                    self.save_setting("my_grid", &self.my_grid.clone());
                    self.generation += 1;
                }
            }
            Event::Dial(d) => self.note_dial(d),
            Event::TxText(t) => self.apply_tx_text(&t, now),
            Event::Close => self.set_connected(false, "JS8Call closed — reconnecting…"),
            Event::Other(_) => {}
        }
    }

    fn apply_directed(&mut self, d: Directed, now: i64) {
        if d.from.is_empty() {
            return;
        }
        self.note_dial(d.dial);
        let rsnr = int_text(&d.extra);
        // The sender's grid: JS8Call's GRID field, else one in the text. A
        // HEARING reply lists callsigns, which must not be read as grids.
        let g = if !d.grid.is_empty() {
            d.grid.clone()
        } else if d.text.to_ascii_uppercase().contains("HEARING") {
            String::new()
        } else {
            grid::find_grid_in_text(&d.text).unwrap_or_default()
        };
        let h = Heard {
            call: d.from.clone(),
            grid: g,
            snr: d.snr,
            dial: d.dial,
            offset: d.offset,
            ..Heard::default()
        };
        self.add_directed(DirectedRec {
            from: d.from.clone(),
            to: d.to.clone(),
            text: d.text.clone(),
            cmd: d.cmd.clone(),
            rsnr,
            snr: d.snr,
            dial: d.dial,
            offset: d.offset,
            ts: now,
        });
        self.add_spot(&h, now, Source::Directed);
    }

    fn apply_band_activity(&mut self, list: Vec<Heard>, now: i64) {
        // JS8Call says nothing when the operator clicks "Clear All Lists"; the
        // next list just comes back empty. Treat that as a clear.
        if list.is_empty() {
            if self.last_band_count > 3 {
                self.clear_ms = now;
                self.save_setting("clear_ms", &now.to_string());
                self.status = "JS8Call's lists were cleared — map cleared to match".into();
                self.generation += 1;
            }
            self.last_band_count = 0;
            return;
        }
        self.last_band_count = list.len();
        for h in list {
            self.note_dial(h.dial);
            if h.call.is_empty() || h.call.len() > 12 {
                continue;
            }
            if self.clear_ms > 0 && h.utc_ms > 0 && h.utc_ms < self.clear_ms {
                continue;
            }
            let ts = if h.utc_ms > 0 { h.utc_ms } else { now };
            if self.seen.contains(&(h.call.clone(), Source::BandActivity, ts)) {
                continue; // already have this decode
            }
            self.add_spot(&h, ts, Source::BandActivity);
            self.add_band_text(BandTextRec {
                call: h.call.clone(),
                text: h.text.clone(),
                snr: h.snr,
                dial: h.dial,
                offset: h.offset,
                ts,
            });
            // An SNR report to us inside band activity is proof they hear us.
            let after = h.text.split_once(':').map(|(_, a)| a.trim().to_ascii_uppercase()).unwrap_or_default();
            if !self.my_call.is_empty()
                && after.split_whitespace().next() == Some(self.my_call.as_str())
                && let Some(v) = snr_in_text(&after)
            {
                let dup = self.directed.iter().rev().take(200).any(|d| {
                    d.from == h.call && d.to == self.my_call && d.rsnr == Some(v) && (d.ts - ts).abs() < 60_000
                });
                if !dup {
                    self.add_directed(DirectedRec {
                        from: h.call.clone(),
                        to: self.my_call.clone(),
                        text: h.text.clone(),
                        cmd: " SNR".into(),
                        rsnr: Some(v),
                        snr: h.snr,
                        dial: h.dial,
                        offset: h.offset,
                        ts,
                    });
                }
            }
        }
    }

    /// Our own "W6MZT: K1ABC SNR -05" reply means we heard K1ABC's call to us.
    fn apply_tx_text(&mut self, t: &str, now: i64) {
        if self.my_call.is_empty() {
            return;
        }
        let up = t.to_ascii_uppercase();
        let Some((from, rest)) = up.split_once(':') else { return };
        if from.trim() != self.my_call {
            return;
        }
        let words: Vec<&str> = rest.split_whitespace().collect();
        if words.len() >= 3 && words[1] == "SNR" && snr_in_text(rest).is_some() {
            let to = api::norm_call(words[0]);
            let dup = self.directed.iter().rev().take(50).any(|d| d.from == self.my_call && d.to == to && now - d.ts < 30_000);
            if !dup {
                self.add_directed(DirectedRec {
                    from: self.my_call.clone(),
                    to,
                    text: format!("{t} [TX]"),
                    cmd: " SNR".into(),
                    rsnr: None,
                    snr: 0.0,
                    dial: self.my_dial,
                    offset: 0.0,
                    ts: now,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snr_text() {
        assert_eq!(snr_in_text("K1ABC: W6MZT SNR -05"), Some(-5));
        assert_eq!(snr_in_text("K1ABC: W6MZT SNR +12 "), Some(12));
        assert_eq!(snr_in_text("K1ABC: W6MZT SNR?"), None);
    }

    #[test]
    fn list_entries_not_repeated() {
        let mut m = Model::in_memory();
        let h = Heard { call: "K1ABC".into(), utc_ms: 1000, ..Heard::default() };
        m.apply(Event::CallActivity(vec![h.clone()]), 5000);
        m.apply(Event::CallActivity(vec![h]), 6000);
        assert_eq!(m.spots.len(), 1);
    }

    #[test]
    fn empty_band_list_clears() {
        let mut m = Model::in_memory();
        let list: Vec<Heard> = (0..5)
            .map(|i| Heard { call: format!("K{i}ABC"), text: format!("K{i}ABC: @HB HEARTBEAT FN31"), utc_ms: 1000, ..Heard::default() })
            .collect();
        m.apply(Event::BandActivity(list), 2000);
        m.apply(Event::BandActivity(vec![]), 3000);
        assert_eq!(m.clear_ms, 3000);
    }

    #[test]
    fn band_snr_report_to_me() {
        let mut m = Model::in_memory();
        m.my_call = "W6MZT".into();
        let h = Heard { call: "N4SIMX".into(), text: "N4SIMX: W6MZT SNR +05 ".into(), utc_ms: 1000, ..Heard::default() };
        m.apply(Event::BandActivity(vec![h]), 2000);
        assert_eq!(m.directed.len(), 1);
        assert_eq!(m.directed[0].rsnr, Some(5));
    }
}
