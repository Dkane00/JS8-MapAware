//! Places stations that never sent a grid from their licence address:
//! US calls from the FCC amateur licence file (ZIP code), Canadian calls
//! from ISED's amateur list (postal code area). This is the last step of the
//! lookup: JS8Call's own grid, then the callsign cache, then this.
//!
//! The files are downloaded only when the user asks (about 200 MB), turned
//! into a small SQLite file (`licences.db`), and the downloads deleted.
//! ZIP / postal-code coordinates come from GeoNames (CC BY 4.0).

use rusqlite::{Connection, OpenFlags, params};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const FCC_URL: &str = "https://data.fcc.gov/download/pub/uls/complete/l_amat.zip";
pub const ISED_URL: &str = "https://apc-cap.ic.gc.ca/datafiles/amateur_delim.zip";
pub const US_ZIP_URL: &str = "https://download.geonames.org/export/zip/US.zip";
pub const CA_ZIP_URL: &str = "https://download.geonames.org/export/zip/CA.zip";

/// Where a licence position came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Country {
    Us,
    Ca,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LicLoc {
    pub lat: f64,
    pub lon: f64,
    /// "Dayton, OH"
    pub place: String,
    pub country: Country,
    /// How close: "ZIP code", "ZIP area", "state", "postal area", "province".
    pub precision: String,
}

/// What the licence file holds, for the status line.
#[derive(Debug, Clone, Default)]
pub struct LicInfo {
    pub fcc_count: i64,
    pub ised_count: i64,
    /// Dates of the FCC and ISED files ("2026-12-06").
    pub fcc_date: String,
    pub ised_date: String,
}

/// The licence file, opened read-only, with answers remembered.
pub struct Licences {
    db: Connection,
    memo: HashMap<String, Option<LicLoc>>,
    pub info: LicInfo,
}

pub fn default_path() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("JS8-MapAware").join("licences.db")
}

/// Callsign parts to try: "VE3/K1ABC/P" -> K1ABC first (the longest part
/// that looks like a call), then the others.
fn call_parts(call: &str) -> Vec<String> {
    let mut parts: Vec<String> = call
        .to_ascii_uppercase()
        .split('/')
        .filter(|p| p.len() >= 3 && p.chars().any(|c| c.is_ascii_digit()) && p.chars().any(|c| c.is_ascii_alphabetic()))
        .map(str::to_string)
        .collect();
    parts.sort_by_key(|p| std::cmp::Reverse(p.len()));
    parts
}

impl Licences {
    /// Open the licence file if it has been downloaded.
    pub fn open(path: &Path) -> Option<Licences> {
        if !path.exists() {
            return None;
        }
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let meta = |k: &str| -> String {
            db.query_row("SELECT value FROM meta WHERE key=?1", [k], |r| r.get::<_, String>(0)).unwrap_or_default()
        };
        let info = LicInfo {
            fcc_count: meta("fcc_count").parse().unwrap_or(0),
            ised_count: meta("ised_count").parse().unwrap_or(0),
            fcc_date: meta("fcc_date"),
            ised_date: meta("ised_date"),
        };
        Some(Licences { db, memo: HashMap::new(), info })
    }

    pub fn lookup(&mut self, call: &str) -> Option<LicLoc> {
        if let Some(v) = self.memo.get(call) {
            return v.clone();
        }
        let mut found = None;
        for part in call_parts(call) {
            let r = self.db.query_row(
                "SELECT lat,lon,place,country,precision FROM lic WHERE call=?1",
                [&part],
                |r| {
                    let country: String = r.get(3)?;
                    Ok(LicLoc {
                        lat: r.get(0)?,
                        lon: r.get(1)?,
                        place: r.get(2)?,
                        country: if country == "CA" { Country::Ca } else { Country::Us },
                        precision: r.get(4)?,
                    })
                },
            );
            if let Ok(l) = r {
                found = Some(l);
                break;
            }
        }
        self.memo.insert(call.to_string(), found.clone());
        found
    }
}

impl Licences {
    /// Place each station that has no grid from its licence address.
    pub fn fill(&mut self, list: &mut [crate::stations::StationView]) {
        use crate::stations::Loc;
        for st in list.iter_mut() {
            if let Some(sr) = &mut st.statrep
                && let Some(l) = self.lookup(&st.call)
            {
                sr.licence = Some(((l.lat, l.lon), l.place.clone()));
            }
        }
        for st in list.iter_mut().filter(|s| s.latlon.is_none()) {
            if let Some(l) = self.lookup(&st.call) {
                st.latlon = Some((l.lat, l.lon));
                st.grid = crate::grid::latlon_to_grid(l.lat, l.lon);
                st.loc = if l.country == Country::Ca { Loc::Ised } else { Loc::Fcc };
                st.place = format!("{} ({})", l.place, l.precision);
            }
        }
    }
}

// ───────────────────────────── Updating ─────────────────────────────

/// Progress of a licence update, shared with the map window.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateState {
    Idle,
    Running(String),
    Done(String),
    Failed(String),
}

pub type Shared = Arc<Mutex<UpdateState>>;

fn say(state: &Shared, text: String) {
    *state.lock().unwrap() = UpdateState::Running(text);
}

/// Start an update in the background. `done` is called at the end (to
/// redraw the window).
pub fn start_update(path: PathBuf, state: Shared, done: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let r = update(&path, &state);
        *state.lock().unwrap() = match r {
            Ok(msg) => UpdateState::Done(msg),
            Err(e) => UpdateState::Failed(e),
        };
        done();
    });
}

/// Download everything and build `path`. The old file stays in use until
/// the new one is complete.
pub fn update(path: &Path, state: &Shared) -> Result<String, String> {
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let dl = dir.join("download");
    std::fs::create_dir_all(&dl).map_err(|e| format!("can't make {}: {e}", dl.display()))?;
    // ring is lighter to build than rustls's default; it lacks only the new
    // post-quantum key exchange, which public file downloads don't need.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .user_agent(concat!("JS8-MapAware/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();

    let get = |name: &str, url: &str, file: &str| -> Result<(PathBuf, String), String> {
        let to = dl.join(file);
        let date = download(&agent, url, &to, |got, total| {
            let mb = got as f64 / 1e6;
            let text = match total {
                Some(t) if t > 0 => format!("Downloading {name}: {mb:.0} of {:.0} MB", t as f64 / 1e6),
                _ => format!("Downloading {name}: {mb:.0} MB"),
            };
            say(state, text);
        })
        .map_err(|e| format!("{name} download failed: {e}"))?;
        Ok((to, date))
    };
    let (us_zip, _) = get("US ZIP codes", US_ZIP_URL, "US.zip")?;
    let (ca_zip, _) = get("Canadian postal areas", CA_ZIP_URL, "CA.zip")?;
    let (ised, ised_date) = get("Canadian licences (ISED)", ISED_URL, "amateur_delim.zip")?;
    let (fcc, fcc_date) = get("US licences (FCC)", FCC_URL, "l_amat.zip")?;

    say(state, "Reading ZIP and postal codes…".into());
    let us = read_geonames(&us_zip, "US.txt")?;
    let ca = read_geonames(&ca_zip, "CA.txt")?;

    say(state, "Reading FCC licences (about a minute)…".into());
    let mut rows = read_fcc(&fcc, &us)?;
    let fcc_count = rows.len();
    say(state, "Reading Canadian licences…".into());
    rows.extend(read_ised(&ised, &ca)?);
    let ised_count = rows.len() - fcc_count;

    say(state, format!("Saving {} licences…", rows.len()));
    let tmp = path.with_extension("db.new");
    let _ = std::fs::remove_file(&tmp);
    write_db(&tmp, &rows, &[
        ("fcc_count", fcc_count.to_string()),
        ("ised_count", ised_count.to_string()),
        ("fcc_date", fcc_date),
        ("ised_date", ised_date),
        ("built", chrono::Utc::now().format("%Y-%m-%d %H:%MZ").to_string()),
    ])
    .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("can't replace {}: {e}", path.display()))?;
    let _ = std::fs::remove_dir_all(&dl);
    Ok(format!("Licence data updated: {fcc_count} US and {ised_count} Canadian calls"))
}

/// Download `url` to `to`. Returns the file's date ("2026-12-06", from the
/// server's Last-Modified) or today's date.
fn download(agent: &ureq::Agent, url: &str, to: &Path, mut progress: impl FnMut(u64, Option<u64>)) -> Result<String, String> {
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let header = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
    let total = header("content-length").and_then(|v| v.parse::<u64>().ok());
    let date = header("last-modified")
        .and_then(|v| chrono::DateTime::parse_from_rfc2822(&v).ok())
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let part = to.with_extension("part");
    let mut out = File::create(&part).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    let mut last = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        got += n as u64;
        if got - last >= 1_000_000 {
            progress(got, total);
            last = got;
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    if let Some(t) = total
        && got != t
    {
        return Err(format!("got {got} of {t} bytes"));
    }
    std::fs::rename(&part, to).map_err(|e| e.to_string())?;
    Ok(date)
}

/// Call `f` with every line of one file inside a zip (Latin-1 / UTF-8 both
/// read safely: bytes over 127 become the matching Latin-1 letter).
fn zip_lines(zip_path: &Path, name: &str, mut f: impl FnMut(&str)) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let entry = zip.by_name(name).map_err(|e| format!("{name} in {}: {e}", zip_path.display()))?;
    let mut r = BufReader::with_capacity(1 << 20, entry);
    let mut raw = Vec::new();
    let mut line = String::new();
    loop {
        raw.clear();
        let n = r.read_until(b'\n', &mut raw).map_err(|e| format!("{name}: {e}"))?;
        if n == 0 {
            break;
        }
        line.clear();
        match std::str::from_utf8(&raw) {
            Ok(s) => line.push_str(s),
            Err(_) => line.extend(raw.iter().map(|&b| b as char)),
        }
        f(line.trim_end_matches(['\r', '\n']));
    }
    Ok(())
}

/// Postal codes from a GeoNames file, plus averages for wider areas.
#[derive(Default)]
struct Places {
    /// Postal code (US ZIP, Canadian first 3 characters) → (lat, lon, town).
    code: HashMap<String, (f64, f64, String)>,
    /// First 3 digits of a US ZIP → average position.
    zip3: HashMap<String, (f64, f64)>,
    /// State / province code → average position.
    region: HashMap<String, (f64, f64)>,
}

fn read_geonames(zip_path: &Path, name: &str) -> Result<Places, String> {
    let mut p = Places::default();
    let mut sums3: HashMap<String, (f64, f64, f64)> = HashMap::new();
    let mut sumsr: HashMap<String, (f64, f64, f64)> = HashMap::new();
    zip_lines(zip_path, name, |line| {
        // country, postal code, place, admin1 name, admin1 code, …, lat (9), lon (10)
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 11 {
            return;
        }
        let (Ok(lat), Ok(lon)) = (f[9].parse::<f64>(), f[10].parse::<f64>()) else { return };
        let code = f[1].trim().to_ascii_uppercase();
        p.code.insert(code.clone(), (lat, lon, f[2].trim().to_string()));
        if code.len() == 5 {
            let e = sums3.entry(code[..3].to_string()).or_default();
            *e = (e.0 + lat, e.1 + lon, e.2 + 1.0);
        }
        let e = sumsr.entry(f[4].trim().to_ascii_uppercase()).or_default();
        *e = (e.0 + lat, e.1 + lon, e.2 + 1.0);
    })?;
    p.zip3 = sums3.into_iter().map(|(k, (a, b, n))| (k, (a / n, b / n))).collect();
    p.region = sumsr.into_iter().map(|(k, (a, b, n))| (k, (a / n, b / n))).collect();
    if p.code.is_empty() {
        return Err(format!("{name} had no postal codes"));
    }
    Ok(p)
}

struct Row {
    call: String,
    lat: f64,
    lon: f64,
    place: String,
    country: &'static str,
    precision: &'static str,
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn place_name(city: &str, region: &str) -> String {
    let city = title_case(city);
    match (city.is_empty(), region.is_empty()) {
        (false, false) => format!("{city}, {region}"),
        (false, true) => city,
        _ => region.to_string(),
    }
}

/// FCC: HD.dat says which licences are active (status A); EN.dat has the
/// licensee's address for each one (call in field 4, city 16, state 17, ZIP 18).
fn read_fcc(zip_path: &Path, us: &Places) -> Result<Vec<Row>, String> {
    let mut active: HashSet<u64> = HashSet::new();
    zip_lines(zip_path, "HD.dat", |line| {
        let mut f = line.split('|');
        let (Some("HD"), Some(id)) = (f.next(), f.next()) else { return };
        if f.nth(3) == Some("A")
            && let Ok(id) = id.parse()
        {
            active.insert(id);
        }
    })?;
    if active.is_empty() {
        return Err("the FCC file has no active licences (HD.dat)".into());
    }
    let mut rows = Vec::with_capacity(active.len());
    zip_lines(zip_path, "EN.dat", |line| {
        let f: Vec<&str> = line.split('|').collect();
        if f.len() < 19 || f[0] != "EN" || !f[1].parse().is_ok_and(|id: u64| active.contains(&id)) {
            return;
        }
        let call = f[4].trim().to_ascii_uppercase();
        let state = f[17].trim().to_ascii_uppercase();
        let zip: String = f[18].trim().chars().take(5).collect();
        let pos = if let Some((la, lo, _)) = us.code.get(&zip) {
            Some((*la, *lo, "ZIP code"))
        } else if let Some((la, lo)) = zip.get(..3).and_then(|z| us.zip3.get(z)) {
            Some((*la, *lo, "ZIP area"))
        } else {
            us.region.get(&state).map(|(la, lo)| (*la, *lo, "state"))
        };
        if let Some((lat, lon, precision)) = pos
            && !call.is_empty()
        {
            rows.push(Row { call, lat, lon, place: place_name(f[16], &state), country: "US", precision });
        }
    })?;
    Ok(rows)
}

/// ISED: semicolon-separated with a header row; clubs may only have the
/// club address. GeoNames' Canadian file is by postal area (first 3
/// characters of the postal code).
fn read_ised(zip_path: &Path, ca: &Places) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    let mut cols: HashMap<String, usize> = HashMap::new();
    zip_lines(zip_path, "amateur_delim.txt", |line| {
        let f: Vec<&str> = line.split(';').collect();
        if cols.is_empty() {
            cols = f.iter().enumerate().map(|(i, c)| (c.trim().to_ascii_lowercase(), i)).collect();
            return;
        }
        let get = |k: &str| cols.get(k).and_then(|&i| f.get(i)).map(|s| s.trim()).unwrap_or("");
        let call = get("callsign").to_ascii_uppercase();
        let (mut city, mut prov, mut postal) = (get("city"), get("prov_cd"), get("postal_code"));
        if postal.is_empty() && !get("club_postal_code").is_empty() {
            (city, prov, postal) = (get("club_city"), get("club_prov_cd"), get("club_postal_code"));
        }
        let prov = prov.to_ascii_uppercase();
        let fsa: String = postal.to_ascii_uppercase().chars().filter(|c| !c.is_whitespace()).take(3).collect();
        let pos = if let Some((la, lo, _)) = ca.code.get(&fsa) {
            Some((*la, *lo, "postal area"))
        } else {
            ca.region.get(&prov).map(|(la, lo)| (*la, *lo, "province"))
        };
        if let Some((lat, lon, precision)) = pos
            && !call.is_empty()
        {
            rows.push(Row { call, lat, lon, place: place_name(city, &prov), country: "CA", precision });
        }
    })?;
    if cols.is_empty() {
        return Err("the ISED file was empty".into());
    }
    Ok(rows)
}

fn write_db(path: &Path, rows: &[Row], meta: &[(&str, String)]) -> rusqlite::Result<()> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut db = Connection::open(path)?;
    db.execute_batch(
        "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;
         CREATE TABLE lic(call TEXT PRIMARY KEY, lat REAL, lon REAL, place TEXT,
             country TEXT, precision TEXT) WITHOUT ROWID;
         CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);",
    )?;
    let tx = db.transaction()?;
    {
        let mut ins = tx.prepare("INSERT OR REPLACE INTO lic VALUES(?1,?2,?3,?4,?5,?6)")?;
        for r in rows {
            // 4 decimal places (~10 m) is far finer than a ZIP code.
            let round = |v: f64| (v * 1e4).round() / 1e4;
            ins.execute(params![r.call, round(r.lat), round(r.lon), r.place, r.country, r.precision])?;
        }
        let mut ins = tx.prepare("INSERT INTO meta VALUES(?1,?2)")?;
        for (k, v) in meta {
            ins.execute(params![k, v])?;
        }
    }
    tx.commit()?;
    db.execute_batch("VACUUM;")?;
    Ok(())
}

/// Build from files already on disk (tests, and `--licences-from DIR`).
pub fn build_from_dir(dir: &Path, path: &Path) -> Result<String, String> {
    let us = read_geonames(&dir.join("US.zip"), "US.txt")?;
    let ca = read_geonames(&dir.join("CA.zip"), "CA.txt")?;
    let mut rows = read_fcc(&dir.join("l_amat.zip"), &us)?;
    let fcc_count = rows.len();
    rows.extend(read_ised(&dir.join("amateur_delim.zip"), &ca)?);
    let ised_count = rows.len() - fcc_count;
    let tmp = path.with_extension("db.new");
    let _ = std::fs::remove_file(&tmp);
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    write_db(&tmp, &rows, &[
        ("fcc_count", fcc_count.to_string()),
        ("ised_count", ised_count.to_string()),
        ("fcc_date", today.clone()),
        ("ised_date", today),
    ])
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(format!("{fcc_count} US and {ised_count} Canadian calls"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_with(path: &Path, files: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, body) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn parts() {
        assert_eq!(call_parts("VE3/K1ABC/P"), vec!["K1ABC", "VE3"]);
        assert_eq!(call_parts("w6mzt"), vec!["W6MZT"]);
    }

    #[test]
    fn build_and_lookup() {
        let dir = std::env::temp_dir().join(format!("js8ma-lic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        zip_with(&dir.join("US.zip"), &[("US.txt", "US\t45402\tDayton\tOhio\tOH\t\t\t\t\t39.7589\t-84.1916\t4\nUS\t45403\tDayton\tOhio\tOH\t\t\t\t\t39.7617\t-84.1497\t4\n")]);
        zip_with(&dir.join("CA.zip"), &[("CA.txt", "CA\tB4E\tMiddle Sackville\tNova Scotia\tNS\t\t\t\t\t44.7833\t-63.6833\t6\n")]);
        zip_with(&dir.join("l_amat.zip"), &[
            ("HD.dat", "HD|1|x||K1ABC|A|HA|\nHD|2|x||K1OLD|E|HA|\nHD|3|x||N2ZIP|A|HA|\n"),
            ("EN.dat", "EN|1|||K1ABC|L|L1|DOE, J|J||DOE|||||1 Main St|DAYTON|OH|454021234|\nEN|2|||K1OLD|L|L2|X|||||||||NOWHERE|OH|45402|\nEN|3|||N2ZIP|L|L3|X|||||||||SOMEWHERE|OH|45499|\n"),
        ]);
        zip_with(&dir.join("amateur_delim.zip"), &[("amateur_delim.txt",
            "callsign;first_name;surname;address_line;city;prov_cd;postal_code;qual_a;club_name;club_name_2;club_address;club_city;club_prov_cd;club_postal_code\nVA1AA;Bill;M;1 St;MIDDLE SACKVILLE;NS;B4E2X8;A;;;;;;\nVA1AAB;D;L;;;NS;;;;;;;;\n")]);
        let path = dir.join("licences.db");
        assert_eq!(build_from_dir(&dir, &path).unwrap(), "2 US and 2 Canadian calls");
        let mut l = Licences::open(&path).unwrap();
        let k = l.lookup("K1ABC/P").unwrap();
        assert_eq!((k.place.as_str(), k.precision.as_str(), k.country), ("Dayton, OH", "ZIP code", Country::Us));
        assert!((k.lat - 39.7589).abs() < 1e-3);
        assert!(l.lookup("K1OLD").is_none(), "expired licence");
        assert_eq!(l.lookup("N2ZIP").unwrap().precision, "ZIP area");
        assert_eq!(l.lookup("VA1AA").unwrap().precision, "postal area");
        assert_eq!(l.lookup("VA1AAB").unwrap().precision, "province");
        assert!(l.lookup("ZZ9ZZZ").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
