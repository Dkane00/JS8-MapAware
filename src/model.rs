//! Everything JS8-MapAware has heard, kept in memory for speed and saved to a
//! small SQLite file so it survives a restart (7 days, like Spotter).
//!
//! The rules for turning JS8Call's messages into records follow JS8Map
//! Spotter by KW3KW (GPL-3.0); see NOTICE.md.

use crate::api::{self, Directed, Event, Heard};
use crate::grid;
use rusqlite::{Connection, params};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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

/// Where a remembered grid came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridHow {
    /// JS8Call's own GRID field (it decodes the grid from heartbeats, CQs
    /// and GRID messages).
    Js8Call,
    /// The grid of a CommStat StatRep with scope 1–3 (My QTH, Community,
    /// County): the operator saying where they are. Ranks with JS8Call's
    /// grid — the newer of the two wins.
    StatRep,
    /// A grid found in the text of a message. Never beats the two above.
    Text,
}

impl GridHow {
    fn code(self) -> &'static str {
        match self {
            GridHow::Js8Call => "js8call",
            GridHow::StatRep => "statrep",
            GridHow::Text => "text",
        }
    }
    fn from_code(c: &str) -> GridHow {
        match c {
            "text" => GridHow::Text,
            "statrep" => GridHow::StatRep,
            _ => GridHow::Js8Call,
        }
    }
    /// The station saying where it is: JS8Call's grid or a StatRep grid.
    pub fn strong(self) -> bool {
        matches!(self, GridHow::Js8Call | GridHow::StatRep)
    }
}

/// A place a station has been heard from (its JS8Call grid or a StatRep
/// grid). Kept forever, like the cache, so people with two homes (or a
/// portable spot) show their other places.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceRec {
    pub grid: String,
    /// Heard there in JS8Call's grid field / in a StatRep.
    pub js8: bool,
    pub statrep: bool,
    /// First and last time heard there.
    pub first: i64,
    pub last: i64,
}

/// At most this many places are kept per station (the oldest go first).
pub const MAX_PLACES: usize = 8;

/// One entry of the callsign → grid cache. The cache never expires: an entry
/// only changes when the station is heard with a different grid.
#[derive(Debug, Clone, PartialEq)]
pub struct CacheRec {
    pub grid: String,
    pub how: GridHow,
    /// When the station was last heard with this grid.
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

/// What's in the database, for the Settings window.
pub struct DbStats {
    pub path: Option<PathBuf>,
    pub bytes: u64,
    /// Heard / message / band-text records (last 7 days).
    pub records: usize,
    /// Different callsigns heard in the last 7 days.
    pub calls: usize,
    /// Callsigns with a remembered grid (kept forever).
    pub remembered: usize,
    pub oldest: Option<i64>,
}

#[derive(Default)]
pub struct Model {
    pub my_call: String,
    pub my_grid: String,
    pub my_dial: f64,
    /// The user typed their callsign and grid in Settings: JS8Call's
    /// station details no longer change them.
    pub station_fixed: bool,
    pub connected: bool,
    pub status: String,
    pub spots: Vec<SpotRec>,
    pub directed: Vec<DirectedRec>,
    pub band_text: Vec<BandTextRec>,
    /// Messages between other stations, from the first frame of each
    /// (RX.ACTIVITY): (from, to, time).
    pub qso_msgs: Vec<(String, String, i64)>,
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
    /// Callsign → last grid heard from JS8Call. Kept forever (not purged).
    pub cache: HashMap<String, CacheRec>,
    /// Callsign → every place it has been heard from, newest first.
    pub places: HashMap<String, Vec<PlaceRec>>,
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

/// A grid square in the text of a message from a station about itself.
/// HEARING replies list other callsigns and our own lines ([TX]) are not
/// about the sender, so neither counts.
pub fn text_grid(text: &str) -> Option<String> {
    let up = text.to_ascii_uppercase();
    if up.contains("HEARING") || up.ends_with("[TX]") {
        return None;
    }
    // CommStat StatReps are handled by grid_claim (scope, forwarding).
    if statrep_in(text).is_some() {
        return None;
    }
    // An MCForm: only its grid field counts (answer codes can look like grids).
    if let Some(f) = crate::mcforms::parse_message(text) {
        let g = f.fields.iter().find(|(c, _)| c == "GR").map(|(_, v)| grid::clean_grid(v)).unwrap_or_default();
        return (!g.is_empty()).then_some(g);
    }
    grid::find_grid_in_text(text)
}

/// A plain callsign (letters and digits, maybe "/P"), not a group or command.
pub fn looks_like_call(s: &str) -> bool {
    let base = crate::stations::base_call(s);
    (3..=10).contains(&base.len())
        && base.chars().all(|c| c.is_ascii_alphanumeric())
        && base.chars().any(|c| c.is_ascii_digit())
        && base.chars().any(|c| c.is_ascii_alphabetic())
        && !base.chars().next().is_some_and(|c| c.is_ascii_digit() && base.len() < 4)
}

/// "K1ABC: W1AW SNR -05" -> Some(("K1ABC", "W1AW")): who a message is to,
/// when it is to a single station.
pub fn message_pair(text: &str) -> Option<(String, String)> {
    let (from, rest) = text.trim().split_once(':')?;
    let from = from.trim().to_ascii_uppercase();
    let to = rest.split_whitespace().next()?.trim_end_matches(['♢', ',']).to_ascii_uppercase();
    (looks_like_call(&from) && looks_like_call(&to) && from != to).then_some((from, to))
}

/// A CommStat StatRep found in a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatRepIn {
    /// The sender's own StatRep.
    Own,
    /// A StatRep forwarded for another station (its callsign).
    Forwarded(String),
}

/// Is this message a CommStat StatRep? Recognises CommStat's markers:
/// `{&%}` (own), `{F%}` (forwarded; the original callsign is the field
/// before the marker), the internet variant `{&%3}`, and the F!304 / F!301
/// form StatReps. Only that a StatRep was sent is used — the report itself
/// is CommStat's job.
pub fn statrep_in(text: &str) -> Option<StatRepIn> {
    let t = text.replace("{&%3}", "{&%}").replace("{F%3}", "{F%}");
    if let Some(i) = t.find("{F%}") {
        let is_call = |c: &str| {
            (3..=12).contains(&c.len())
                && c.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
                && c.chars().any(|c| c.is_ascii_digit())
                && c.chars().any(|c| c.is_ascii_alphabetic())
        };
        // Callsigns written "CALL:" at the start, before the group/StatRep.
        let head = t.split(',').next().unwrap_or("");
        let prefix: Vec<String> = head
            .split_whitespace()
            .map_while(|w| w.strip_suffix(':'))
            .map(|w| w.to_ascii_uppercase())
            .filter(|w| is_call(w))
            .collect();
        // Newer CommStat: "N0ORIG: @GROUP ,…" sent by the relay, heard as
        // "K4RELY: N0ORIG: @GROUP ,…".
        if prefix.len() >= 2 && prefix[1] != prefix[0] {
            return Some(StatRepIn::Forwarded(prefix[1].clone()));
        }
        // Older CommStat: the original callsign is the field before {F%}.
        let orig = t[..i].trim_end().trim_end_matches(',').rsplit(',').next().unwrap_or("").trim().to_ascii_uppercase();
        if is_call(&orig) {
            return Some(StatRepIn::Forwarded(orig));
        }
        // Newer CommStat without the relay's prefix (e.g. through the
        // internet server): the leading callsign is the original station.
        if t.to_ascii_uppercase().contains("FORWARDED BY")
            && let Some(c) = prefix.first()
        {
            return Some(StatRepIn::Forwarded(c.clone()));
        }
        return Some(StatRepIn::Own);
    }
    if t.contains("{&%}") || t.contains("F!304") || t.contains("F!301") {
        return Some(StatRepIn::Own);
    }
    None
}

/// The grid field of a CommStat StatRep ("@MAGNET ,EM83CV,3,…,{&%}" ->
/// "EM83CV"; the F!304 / F!301 forms use their GR[…] field). CommStat fills
/// it from the sender's JS8Call grid, but the operator can type over it.
pub fn statrep_grid(text: &str) -> Option<String> {
    statrep_in(text)?;
    let g = grid::clean_grid(&statrep_field(text, 0)?);
    if !g.is_empty() {
        return Some(g);
    }
    if let Some(f) = crate::mcforms::parse_message(text) {
        let g = f.fields.iter().find(|(c, _)| c == "GR").map(|(_, v)| grid::clean_grid(v)).unwrap_or_default();
        return (!g.is_empty()).then_some(g);
    }
    None
}

/// Field `n` of a comma-separated StatRep (0 = grid, 1 = scope …), or None
/// for the form StatReps.
fn statrep_field(text: &str, n: usize) -> Option<String> {
    if crate::mcforms::parse_message(text).is_some() {
        return None;
    }
    text.split(',').nth(n + 1).map(|f| f.trim().to_string())
}

/// A StatRep's scope code: 1 My QTH, 2 Community, 3 County, 4 Region,
/// 5 Other Location (retired in CommStat, still sent by older copies).
/// None when it has none (the form StatReps) or it isn't a digit.
pub fn statrep_scope(text: &str) -> Option<u8> {
    statrep_in(text)?;
    statrep_field(text, 1)?.parse().ok().filter(|n| (1..=9).contains(n))
}

/// Does this StatRep's grid say where the operator is? Scopes 1–3 (and
/// StatReps without a scope) do; Region (4) is too wide and Other
/// Location (5) is somewhere else.
pub fn statrep_locates(text: &str) -> bool {
    statrep_scope(text).is_none_or(|s| s <= 3)
}

/// Who a grid in this message belongs to, and the grid: the sender for
/// ordinary messages and their own StatReps, the original station for a
/// forwarded StatRep (the relay is somewhere else).
/// A StatRep grid counts only when its scope says it is where the operator
/// is (see `statrep_locates`).
pub fn grid_claim(from: &str, text: &str) -> Option<(String, String, GridHow)> {
    match statrep_in(text) {
        Some(sr) => {
            if !statrep_locates(text) {
                return None;
            }
            let call = match sr {
                StatRepIn::Forwarded(orig) => orig,
                StatRepIn::Own => from.to_string(),
            };
            statrep_grid(text).map(|g| (call, g, GridHow::StatRep))
        }
        None => text_grid(text).map(|g| (from.to_string(), g, GridHow::Text)),
    }
}

/// Band activity lines that carry the sender's own grid: heartbeats, CQs,
/// GRID messages and MCForms with a grid field.
pub fn band_text_has_grid(text: &str) -> bool {
    let up = text.to_ascii_uppercase();
    up.contains("HEARTBEAT") || up.contains(" CQ") || up.contains(" GRID ") || up.contains("GR[") || statrep_in(text).is_some()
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
             CREATE TABLE IF NOT EXISTS qso_msgs(from_call TEXT, to_call TEXT, ts INTEGER);
             CREATE INDEX IF NOT EXISTS qso_msgs_ts ON qso_msgs(ts);
             CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE IF NOT EXISTS grid_cache(call TEXT PRIMARY KEY, grid TEXT,
                 how TEXT, ts INTEGER);
             CREATE TABLE IF NOT EXISTS places(call TEXT, grid TEXT, js8 INTEGER,
                 statrep INTEGER, first INTEGER, last INTEGER);
             CREATE INDEX IF NOT EXISTS places_call ON places(call);",
        )?;
        let mut m = Model { db: Some(db), ..Model::default() };
        m.load()?;
        // Fill the cache from records saved before it existed.
        let old: Vec<(String, String, i64)> =
            m.spots.iter().filter(|s| !s.grid.is_empty()).map(|s| (s.call.clone(), s.grid.clone(), s.ts)).collect();
        for (call, g, ts) in old {
            m.learn_grid(&call, &g, GridHow::Js8Call, ts);
        }
        // Remembered JS8Call grids from before places were kept.
        let known: Vec<(String, CacheRec)> =
            m.cache.iter().filter(|(c, r)| r.how.strong() && !m.places.contains_key(*c)).map(|(c, r)| (c.clone(), r.clone())).collect();
        for (call, r) in known {
            m.note_place(&call, &r.grid, r.how, r.ts);
        }
        // StatReps in the stored days (also those from before StatRep grids
        // counted), oldest first.
        let mut srs: Vec<(String, String, GridHow, i64)> = m
            .directed
            .iter()
            .map(|d| (&d.from, &d.text, d.ts))
            .chain(m.band_text.iter().map(|b| (&b.call, &b.text, b.ts)))
            .filter_map(|(f, t, ts)| grid_claim(f, t).filter(|c| c.2 == GridHow::StatRep).map(|(c, g, h)| (c, g, h, ts)))
            .collect();
        srs.sort_by_key(|x| x.3);
        for (call, g, how, ts) in srs {
            m.learn_grid(&call, &g, how, ts);
        }
        Ok(m)
    }

    fn load(&mut self) -> rusqlite::Result<()> {
        let since = now_ms() - KEEP_DAYS * DAY_MS;
        let db = self.db.as_ref().unwrap();
        db.execute("DELETE FROM spots WHERE ts < ?1", [since])?;
        db.execute("DELETE FROM directed WHERE ts < ?1", [since])?;
        db.execute("DELETE FROM band_text WHERE ts < ?1", [since])?;
        db.execute("DELETE FROM qso_msgs WHERE ts < ?1", [since])?;

        let mut st = db.prepare("SELECT from_call,to_call,ts FROM qso_msgs ORDER BY ts")?;
        self.qso_msgs = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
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
        self.station_fixed = setting("station_fixed").as_deref() == Some("1");
        self.clear_ms = setting("clear_ms").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut st = db.prepare("SELECT call,grid,how,ts FROM grid_cache")?;
        let rows: Vec<(String, CacheRec)> = st
            .query_map([], |r| {
                let how: String = r.get(2)?;
                Ok((r.get(0)?, CacheRec { grid: r.get(1)?, how: GridHow::from_code(&how), ts: r.get(3)? }))
            })?
            .collect::<Result<_, _>>()?;
        drop(st);
        self.cache = rows.into_iter().collect();
        let mut st = db.prepare("SELECT call,grid,js8,statrep,first,last FROM places ORDER BY last DESC")?;
        let rows: Vec<(String, PlaceRec)> = st
            .query_map([], |r| {
                Ok((r.get(0)?, PlaceRec { grid: r.get(1)?, js8: r.get::<_, i64>(2)? != 0, statrep: r.get::<_, i64>(3)? != 0, first: r.get(4)?, last: r.get(5)? }))
            })?
            .collect::<Result<_, _>>()?;
        drop(st);
        for (call, p) in rows {
            self.places.entry(call).or_default().push(p);
        }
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

    /// Set our own callsign and grid by hand (`fixed` = keep them even when
    /// JS8Call reports others), or go back to following JS8Call.
    pub fn set_station(&mut self, call: &str, grid: &str, fixed: bool) {
        self.station_fixed = fixed;
        self.save_setting("station_fixed", if fixed { "1" } else { "0" });
        if fixed {
            self.my_call = call.trim().to_ascii_uppercase();
            self.my_grid = grid::clean_grid(grid);
            self.save_setting("my_call", &self.my_call.clone());
            self.save_setting("my_grid", &self.my_grid.clone());
        }
        self.generation += 1;
    }

    /// Forget every station heard (the last 7 days of activity). The
    /// remembered grids are kept. Stations JS8Call still lists from before
    /// now are ignored, the same as when JS8Call's own lists are cleared.
    pub fn clear_activity(&mut self, now: i64) {
        self.spots.clear();
        self.directed.clear();
        self.band_text.clear();
        self.qso_msgs.clear();
        self.seen.clear();
        self.clear_ms = now;
        self.save_setting("clear_ms", &now.to_string());
        if let Some(db) = &self.db {
            let _ = db.execute_batch("DELETE FROM spots; DELETE FROM directed; DELETE FROM band_text; DELETE FROM qso_msgs; VACUUM;");
        }
        self.generation += 1;
    }

    /// Forget every remembered callsign -> grid.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.places.clear();
        if let Some(db) = &self.db {
            let _ = db.execute_batch("DELETE FROM grid_cache; DELETE FROM places; VACUUM;");
        }
        self.generation += 1;
    }

    /// How many remembered grids were last heard before `cutoff` (ms).
    pub fn cache_older_than(&self, cutoff: i64) -> usize {
        self.cache.values().filter(|r| r.ts < cutoff).count()
    }

    /// Forget remembered grids last heard before `cutoff` (ms). Returns how
    /// many were removed.
    pub fn clear_cache_older_than(&mut self, cutoff: i64) -> usize {
        let before = self.cache.len();
        self.cache.retain(|_, r| r.ts >= cutoff);
        for list in self.places.values_mut() {
            list.retain(|p| p.last >= cutoff);
        }
        self.places.retain(|_, l| !l.is_empty());
        if let Some(db) = &self.db {
            let _ = db.execute("DELETE FROM grid_cache WHERE ts < ?1", [cutoff]);
            let _ = db.execute("DELETE FROM places WHERE last < ?1", [cutoff]);
            let _ = db.execute_batch("VACUUM;");
        }
        self.generation += 1;
        before - self.cache.len()
    }

    /// The database file and how much is in it.
    pub fn db_stats(&self) -> DbStats {
        let path = self.db.as_ref().and_then(|d| d.path()).filter(|p| !p.is_empty()).map(PathBuf::from);
        let bytes = path
            .as_ref()
            .map(|p| ["", "-wal"].iter().filter_map(|x| std::fs::metadata(format!("{}{x}", p.display())).ok()).map(|m| m.len()).sum())
            .unwrap_or(0);
        let calls: HashSet<&str> = self.spots.iter().map(|s| s.call.as_str()).collect();
        DbStats {
            path,
            bytes,
            records: self.spots.len() + self.directed.len() + self.band_text.len() + self.qso_msgs.len(),
            calls: calls.len(),
            remembered: self.cache.len(),
            oldest: self.spots.first().map(|s| s.ts),
        }
    }

    /// Drop anything older than 7 days (call now and then).
    pub fn purge(&mut self, now: i64) {
        let since = now - KEEP_DAYS * DAY_MS;
        self.spots.retain(|s| s.ts >= since);
        self.directed.retain(|d| d.ts >= since);
        self.band_text.retain(|b| b.ts >= since);
        self.qso_msgs.retain(|q| q.2 >= since);
        self.seen.retain(|k| k.2 >= since);
        if let Some(db) = &self.db {
            let _ = db.execute("DELETE FROM spots WHERE ts < ?1", [since]);
            let _ = db.execute("DELETE FROM directed WHERE ts < ?1", [since]);
            let _ = db.execute("DELETE FROM band_text WHERE ts < ?1", [since]);
            let _ = db.execute("DELETE FROM qso_msgs WHERE ts < ?1", [since]);
        }
    }

    /// Remember a grid heard for a station. The cache never expires; an
    /// entry changes only when the station is heard with a different grid:
    /// - the same grid again just updates when it was last heard;
    /// - a 4-character grid never replaces the 6-character grid inside it,
    ///   and a 6-character one replaces its own 4-character square;
    /// - a grid from message text never replaces JS8Call's own grid or a
    ///   StatRep grid; between those two the newer wins;
    /// - an older decode (from JS8Call's history lists) never replaces a newer one.
    ///
    /// JS8Call and StatRep grids are also added to the station's places.
    pub fn learn_grid(&mut self, call: &str, grid: &str, how: GridHow, ts: i64) {
        let g = grid::clean_grid(grid);
        if g.is_empty() || call.is_empty() || call.len() > 12 || call == self.my_call {
            return;
        }
        if how.strong() {
            self.note_place(call, &g, how, ts);
        }
        let new = match self.cache.get(call) {
            None => CacheRec { grid: g, how, ts },
            Some(old) => {
                let same_place = old.grid.starts_with(&g) || g.starts_with(&old.grid);
                if same_place {
                    if ts <= old.ts && !(how.strong() && old.how == GridHow::Text) {
                        return;
                    }
                    let grid = if g.len() >= old.grid.len() { g } else { old.grid.clone() };
                    let how = if how.strong() { how } else { old.how };
                    CacheRec { grid, how, ts: ts.max(old.ts) }
                } else {
                    if ts < old.ts || (how == GridHow::Text && old.how.strong()) {
                        return;
                    }
                    CacheRec { grid: g, how, ts }
                }
            }
        };
        if let Some(db) = &self.db {
            let _ = db.execute(
                "INSERT INTO grid_cache(call,grid,how,ts) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(call) DO UPDATE SET grid=excluded.grid, how=excluded.how, ts=excluded.ts",
                params![call, new.grid, new.how.code(), new.ts],
            );
        }
        let moved = self.cache.get(call).map(|o| o.grid != new.grid).unwrap_or(true);
        self.cache.insert(call.to_string(), new);
        if moved {
            self.generation += 1;
        }
    }

    /// Add a place the station was heard from. A grid in the same place as
    /// one already kept (4 characters inside 6, or the same) updates it.
    fn note_place(&mut self, call: &str, g: &str, how: GridHow, ts: i64) {
        let list = self.places.entry(call.to_string()).or_default();
        let before = list.clone();
        match list.iter_mut().find(|p| p.grid.starts_with(g) || g.starts_with(&p.grid)) {
            Some(p) => {
                if g.len() > p.grid.len() {
                    p.grid = g.to_string();
                }
                p.js8 |= how == GridHow::Js8Call;
                p.statrep |= how == GridHow::StatRep;
                p.first = p.first.min(ts);
                p.last = p.last.max(ts);
            }
            None => list.push(PlaceRec {
                grid: g.to_string(),
                js8: how == GridHow::Js8Call,
                statrep: how == GridHow::StatRep,
                first: ts,
                last: ts,
            }),
        }
        list.sort_by(|a, b| b.last.cmp(&a.last));
        list.truncate(MAX_PLACES);
        if *list == before {
            return;
        }
        let list = list.clone();
        if let Some(db) = &self.db {
            let _ = db.execute("DELETE FROM places WHERE call=?1", [call]);
            for p in &list {
                let _ = db.execute(
                    "INSERT INTO places(call,grid,js8,statrep,first,last) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![call, p.grid, p.js8 as i64, p.statrep as i64, p.first, p.last],
                );
            }
        }
        self.generation += 1;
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
        if !rec.grid.is_empty() {
            self.learn_grid(&rec.call, &rec.grid, GridHow::Js8Call, ts);
        }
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

    /// Note a message between two other stations (from its first frame).
    /// The same pair again within 20 s is the same message.
    fn add_qso_msg(&mut self, text: &str, ts: i64) {
        let Some((from, to)) = message_pair(text) else { return };
        let me = self.my_call.as_str();
        if me.is_empty() || from == me || to == me {
            return;
        }
        if self.qso_msgs.iter().rev().take(40).any(|q| q.0 == from && q.1 == to && (q.2 - ts).abs() < 20_000) {
            return;
        }
        if let Some(db) = &self.db {
            let _ = db.execute("INSERT INTO qso_msgs VALUES(?1,?2,?3)", params![from, to, ts]);
        }
        self.qso_msgs.push((from, to, ts));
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
            Event::MyStation { .. } if self.station_fixed => {}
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
            Event::Activity { text, utc_ms } => {
                let ts = if utc_ms > 0 { utc_ms } else { now };
                self.add_qso_msg(&text, ts);
            }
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
        // JS8Call's own GRID field goes with the spot; a grid in the text is
        // remembered separately and never beats JS8Call's.
        if d.from != self.my_call
            && let Some((call, g, how)) = grid_claim(&d.from, &d.text)
            && (how != GridHow::Text || d.grid.is_empty())
        {
            self.learn_grid(&call, &g, how, now);
        }
        let h = Heard {
            call: d.from.clone(),
            grid: d.grid.clone(),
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
            if band_text_has_grid(&h.text)
                && let Some((call, g, how)) = grid_claim(&h.call, &h.text)
                && (how != GridHow::Text || h.grid.is_empty())
            {
                self.learn_grid(&call, &g, how, ts);
            }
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
    fn finds_statreps() {
        assert_eq!(statrep_in("N0SRCX: @MAGNET ,EM83CV,3,T31,321311111331,GA,{&%}"), Some(StatRepIn::Own));
        assert_eq!(statrep_in("N0SRCX: @AMRRON ,EM83,3,T31,321311111331,ALL OK,{&%3}"), Some(StatRepIn::Own));
        assert_eq!(
            statrep_in("K4RELY: @MAGNET ,EM83CV,3,T31,321311111331,GA,n0srcx,{F%}"),
            Some(StatRepIn::Forwarded("N0SRCX".into()))
        );
        assert_eq!(statrep_in("W6MZT: @HB HEARTBEAT EM78"), None);
        assert_eq!(statrep_grid("N0SRCX: @MAGNET ,EM83CV,3,T31,321311111331,GA,{&%}").as_deref(), Some("EM83CV"));
        assert_eq!(statrep_grid("N0SRCX: @MAGNET ,,3,T31,321311111331,FN31 OK,{&%}"), None);
        assert_eq!(text_grid("K4RELY: @MAGNET ,EM83CV,3,T31,321311111331,GA,N0SRCX,{F%}"), None);
        // Newer CommStat forwards: original callsign first.
        let heard = "K4RELY: N0ORIG: @AMRRON ,EM68,1,Q39,+,OK - Forwarded By: K4RELY,{F%} ♢";
        assert_eq!(statrep_in(heard), Some(StatRepIn::Forwarded("N0ORIG".into())));
        assert_eq!(grid_claim("K4RELY", heard), Some(("N0ORIG".into(), "EM68".into(), GridHow::StatRep)));
        let net = "N0ORIG: @AMRRON ,EM68,1,Q39,+,OK - Forwarded By: K4RELY,{F%}";
        assert_eq!(statrep_in(net), Some(StatRepIn::Forwarded("N0ORIG".into())));
        // JS8Call's doubled callsign is not a forward.
        assert_eq!(statrep_in("K4RELY: K4RELY: @AMRRON ,EM68,1,Q39,+,OK,{&%}"), Some(StatRepIn::Own));
        // Scope.
        assert_eq!(statrep_scope("N0SRCX: @MAGNET ,EM83CV,3,T31,321311111331,GA,{&%}"), Some(3));
        assert!(statrep_locates("N0SRCX: @MAGNET ,EM83CV,3,T31,+,GA,{&%}"));
        assert!(!statrep_locates("N0SRCX: @MAGNET ,EM83CV,4,T31,+,GA,{&%}"));
        assert_eq!(grid_claim("N0SRCX", "N0SRCX: @MAGNET ,EM83CV,5,T31,+,GA,{&%}"), None);
        assert_eq!(
            grid_claim("K4RELY", "K4RELY: @MAGNET ,EM83CV,3,T31,321311111331,GA,N0SRCX,{F%}"),
            Some(("N0SRCX".into(), "EM83CV".into(), GridHow::StatRep))
        );
    }

    #[test]
    fn clears_only_old_remembered_grids() {
        let mut m = Model::in_memory();
        m.learn_grid("K1OLD", "FN31", GridHow::Js8Call, 1_000);
        m.learn_grid("K2NEW", "EM79", GridHow::Js8Call, 5_000);
        assert_eq!(m.cache_older_than(2_000), 1);
        assert_eq!(m.clear_cache_older_than(2_000), 1);
        assert!(m.cache.contains_key("K2NEW") && !m.cache.contains_key("K1OLD"));
    }

    #[test]
    fn fixed_station_ignores_js8call() {
        let mut m = Model::in_memory();
        m.set_station("w6mzt", "em78dh", true);
        m.apply(Event::MyStation { call: "N0CALL".into(), grid: "FN31".into() }, 1000);
        assert_eq!((m.my_call.as_str(), m.my_grid.as_str()), ("W6MZT", "EM78DH"));
        m.set_station("", "", false);
        m.apply(Event::MyStation { call: "N0CALL".into(), grid: "FN31".into() }, 2000);
        assert_eq!((m.my_call.as_str(), m.my_grid.as_str()), ("N0CALL", "FN31"));
    }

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

    fn cached(m: &Model, call: &str) -> String {
        m.cache.get(call).map(|c| c.grid.clone()).unwrap_or_default()
    }

    #[test]
    fn cache_learns_and_updates() {
        let mut m = Model::in_memory();
        m.my_call = "W6MZT".into();
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "FN31".into(), ..Heard::default() }), 1000);
        assert_eq!(cached(&m, "K1ABC"), "FN31");
        // More precise grid for the same square replaces it...
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "FN31PR".into(), ..Heard::default() }), 2000);
        assert_eq!(cached(&m, "K1ABC"), "FN31PR");
        // ...but the 4-character square doesn't undo it.
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "FN31".into(), ..Heard::default() }), 3000);
        assert_eq!(cached(&m, "K1ABC"), "FN31PR");
        assert_eq!(m.cache["K1ABC"].ts, 3000);
        // A different grid (the station moved) replaces it.
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "EM73".into(), ..Heard::default() }), 4000);
        assert_eq!(cached(&m, "K1ABC"), "EM73");
        // An older decode doesn't.
        m.learn_grid("K1ABC", "DM79", GridHow::Js8Call, 100);
        assert_eq!(cached(&m, "K1ABC"), "EM73");
        // Our own station isn't cached.
        m.learn_grid("W6MZT", "CM87", GridHow::Js8Call, 5000);
        assert!(!m.cache.contains_key("W6MZT"));
    }

    #[test]
    fn text_grid_never_beats_js8call_grid() {
        let mut m = Model::in_memory();
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "FN31".into(), ..Heard::default() }), 1000);
        let d = Directed { from: "K1ABC".into(), to: "N2DEF".into(), text: "K1ABC: N2DEF MEET EM73".into(), ..Directed::default() };
        m.apply(Event::Directed(d), 2000);
        assert_eq!(cached(&m, "K1ABC"), "FN31");
        // A station with no JS8Call grid gets the text grid.
        let d = Directed { from: "N3XYZ".into(), to: "@HB".into(), text: "N3XYZ: @HB HEARTBEAT EN52".into(), ..Directed::default() };
        m.apply(Event::Directed(d), 2000);
        assert_eq!(cached(&m, "N3XYZ"), "EN52");
        assert_eq!(m.cache["N3XYZ"].how, GridHow::Text);
    }

    #[test]
    fn cache_survives_restart_and_purge() {
        let dir = std::env::temp_dir().join(format!("js8ma-cache-{}", std::process::id()));
        let path = dir.join("t.db");
        {
            let mut m = Model::open(&path).unwrap();
            m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "FN31".into(), ..Heard::default() }), 1000);
            m.purge(now_ms()); // drops the 1970 spot, but not the cache
            assert!(m.spots.is_empty());
        }
        let m = Model::open(&path).unwrap();
        assert_eq!(cached(&m, "K1ABC"), "FN31");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
