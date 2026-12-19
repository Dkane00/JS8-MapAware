//! Download map tiles for an area into an MBTiles file, which the map
//! then reads like any other tile file (see tiles.rs).
//!
//! Tiles come from the USGS National Map (public domain, US only) or from
//! a tile server address the user types in. Tiles already in the file are
//! skipped, so a stopped download carries on where it left off.

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One of the USGS National Map's tile maps.
pub struct UsgsMap {
    pub label: &'static str,
    /// Short name for file names.
    pub short: &'static str,
    pub url: &'static str,
    pub credit: &'static str,
}

/// The USGS maps worth downloading. They have tiles up to zoom 16.
pub const USGS_MAPS: &[UsgsMap] = &[
    UsgsMap {
        label: "Topo (roads, towns, terrain)",
        short: "usgs-topo",
        url: "https://basemap.nationalmap.gov/arcgis/rest/services/USGSTopo/MapServer/tile/{z}/{y}/{x}",
        credit: "USGS The National Map (public domain)",
    },
    UsgsMap {
        label: "Imagery (aerial photos)",
        short: "usgs-imagery",
        url: "https://basemap.nationalmap.gov/arcgis/rest/services/USGSImageryOnly/MapServer/tile/{z}/{y}/{x}",
        credit: "USDA, USGS The National Map: Orthoimagery (public domain)",
    },
    UsgsMap {
        label: "Shaded relief (terrain only)",
        short: "usgs-relief",
        url: "https://basemap.nationalmap.gov/arcgis/rest/services/USGSShadedReliefOnly/MapServer/tile/{z}/{y}/{x}",
        credit: "USGS The National Map: 3D Elevation Program (public domain)",
    },
];

/// Highest zoom the USGS maps have tiles for.
pub const USGS_MAX_ZOOM: u8 = 16;
/// Highest zoom offered for other servers.
pub const OTHER_MAX_ZOOM: u8 = 20;
/// Over this many tiles, the window warns first.
pub const WARN_TILES: u64 = 100_000;
/// Over this many tiles, a download is refused (pick a smaller area).
pub const MAX_TILES: u64 = 1_000_000;
/// Rough average size of one tile, for the estimate shown before starting.
pub const AVG_TILE_BYTES: u64 = 25_000;
/// Tiles fetched at the same time. Kept low to be kind to the servers.
const FETCHERS: usize = 4;

/// Check a tile address typed by the user. It needs {z}, {x} and {y}
/// (or {-y} for servers that count rows from the bottom).
pub fn check_template(url: &str) -> Result<(), String> {
    let u = url.trim();
    if !(u.starts_with("https://") || u.starts_with("http://")) {
        return Err("The address must start with https:// or http://".into());
    }
    if !u.contains("{z}") || !u.contains("{x}") || !(u.contains("{y}") || u.contains("{-y}")) {
        return Err("The address needs {z}, {x} and {y} where the zoom, column and row go".into());
    }
    Ok(())
}

/// The address of one tile.
pub fn tile_url(template: &str, z: u8, x: u32, y: u32) -> String {
    let flipped = (1u32 << z) - 1 - y;
    template.trim().replace("{z}", &z.to_string()).replace("{x}", &x.to_string()).replace("{-y}", &flipped.to_string()).replace("{y}", &y.to_string())
}

/// The tile columns and rows covering `area` ([x0, y0, x1, y1] in world
/// units, 0..1) at zoom `z`: (x0, x1, y0, y1), inclusive.
pub fn tile_range(area: [f64; 4], z: u8) -> (u32, u32, u32, u32) {
    let n = (1u64 << z) as f64;
    let last = (1u64 << z) - 1;
    let cell = |v: f64| ((v.clamp(0.0, 1.0) * n).floor() as u64).min(last) as u32;
    // A right / bottom edge exactly on a tile border doesn't take in the next tile.
    let cell_end = |v: f64| {
        let f = v.clamp(0.0, 1.0) * n;
        let c = if f > 0.0 && f.fract() == 0.0 { f - 1.0 } else { f.floor() };
        (c.max(0.0) as u64).min(last) as u32
    };
    (cell(area[0]), cell_end(area[2]).max(cell(area[0])), cell(area[1]), cell_end(area[3]).max(cell(area[1])))
}

/// How many tiles cover `area` from zoom `min_z` to `max_z`.
pub fn count_tiles(area: [f64; 4], min_z: u8, max_z: u8) -> u64 {
    (min_z..=max_z)
        .map(|z| {
            let (x0, x1, y0, y1) = tile_range(area, z);
            (x1 - x0 + 1) as u64 * (y1 - y0 + 1) as u64
        })
        .sum()
}

/// What to download.
#[derive(Clone, Debug)]
pub struct Job {
    pub template: String,
    /// [x0, y0, x1, y1] in world units.
    pub area: [f64; 4],
    pub min_z: u8,
    pub max_z: u8,
    /// The .mbtiles file to write (made if missing, added to if not).
    pub file: PathBuf,
    /// Map name and credit stored in the file.
    pub name: String,
    pub credit: String,
}

/// Progress, shared with the window.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub total: u64,
    /// Tiles dealt with so far (saved + already had + none + failed).
    pub done: u64,
    pub saved: u64,
    pub had: u64,
    /// The server has no tile there (e.g. outside the US for USGS).
    pub none: u64,
    pub failed: u64,
    pub bytes: u64,
    pub last_error: String,
    pub started: Option<Instant>,
    /// Set at the end: Ok(summary) or Err(why it stopped).
    pub finished: Option<Result<String, String>>,
}

/// A running download.
pub struct Download {
    pub progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    pub job: Job,
}

impl Download {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.progress.lock().unwrap().finished.is_some()
    }
}

/// Make the MBTiles tables (if new) and note the map's details.
fn prepare(file: &Path, job: &Job) -> Result<Connection, String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    }
    let db = Connection::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    // The map may be reading this file at the same time: wait for it.
    let _ = db.busy_timeout(Duration::from_secs(10));
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE IF NOT EXISTS metadata (name TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE IF NOT EXISTS tiles (zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, tile_data BLOB);
         CREATE UNIQUE INDEX IF NOT EXISTS tile_index ON tiles (zoom_level, tile_column, tile_row);",
    )
    .map_err(|e| format!("{} is not a tile file this program can add to: {e}", file.display()))?;
    let meta = |k: &str| -> String {
        db.query_row("SELECT value FROM metadata WHERE name=?1", [k], |r| r.get::<_, String>(0)).unwrap_or_default()
    };
    // An existing file must count rows the same way (from the bottom).
    if meta("scheme").eq_ignore_ascii_case("xyz") {
        return Err(format!("{} counts rows top-down (xyz); choose a new file name", file.display()));
    }
    // Bounds: the new area joined with what the file already covers.
    let (lat_n, lon_w) = crate::geo::from_world(job.area[0], job.area[1]);
    let (lat_s, lon_e) = crate::geo::from_world(job.area[2], job.area[3]);
    let mut b = [lon_w, lat_s, lon_e, lat_n];
    let old: Vec<f64> = meta("bounds").split(',').filter_map(|s| s.trim().parse().ok()).collect();
    if old.len() == 4 {
        b = [b[0].min(old[0]), b[1].min(old[1]), b[2].max(old[2]), b[3].max(old[3])];
    }
    let num = |k: &str| meta(k).parse::<u8>().ok();
    let min_z = num("minzoom").map_or(job.min_z, |m| m.min(job.min_z));
    let max_z = num("maxzoom").map_or(job.max_z, |m| m.max(job.max_z));
    let set = |k: &str, v: String| db.execute("INSERT OR REPLACE INTO metadata (name, value) VALUES (?1, ?2)", [k, &v]).map(|_| ());
    let r = (|| {
        if meta("name").is_empty() {
            set("name", job.name.clone())?;
        }
        if meta("format").is_empty() {
            set("format", "jpg".into())?;
        }
        set("type", "baselayer".into())?;
        set("scheme", "tms".into())?;
        set("bounds", format!("{:.6},{:.6},{:.6},{:.6}", b[0], b[1], b[2], b[3]))?;
        set("minzoom", min_z.to_string())?;
        set("maxzoom", max_z.to_string())?;
        if !job.credit.is_empty() {
            set("attribution", job.credit.clone())?;
        }
        set("description", format!("Downloaded by JS8-MapAware from {}", job.template.trim()))
    })();
    r.map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(db)
}

/// Is this a JPEG, PNG or WebP picture (not an error page)?
fn is_image(b: &[u8]) -> bool {
    b.starts_with(&[0xFF, 0xD8, 0xFF]) || b.starts_with(&[0x89, b'P', b'N', b'G']) || (b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP")
}

enum Fetched {
    Tile(Vec<u8>),
    /// The server has no tile here.
    None,
    Failed(String),
}

fn fetch(agent: &ureq::Agent, url: &str, cancel: &AtomicBool) -> Fetched {
    let mut wait = Duration::from_secs(1);
    let mut last = String::new();
    for _ in 0..4 {
        if cancel.load(Ordering::Relaxed) {
            return Fetched::Failed("stopped".into());
        }
        match agent.get(url).call() {
            Ok(mut resp) => match resp.body_mut().with_config().limit(8 << 20).read_to_vec() {
                Ok(b) if is_image(&b) => return Fetched::Tile(b),
                // Some servers send an empty answer where they have no map.
                Ok(b) if b.is_empty() => return Fetched::None,
                Ok(_) => return Fetched::Failed("the server sent something that isn't a map picture".into()),
                Err(e) => last = e.to_string(),
            },
            Err(ureq::Error::StatusCode(404 | 204)) => return Fetched::None,
            // Too many requests / busy: wait longer before trying again.
            Err(ureq::Error::StatusCode(c @ (429 | 503))) => {
                last = format!("server busy ({c})");
                wait = wait.max(Duration::from_secs(5));
            }
            Err(ureq::Error::StatusCode(c)) if (400..500).contains(&c) => return Fetched::Failed(format!("server answered {c}")),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(wait);
        wait *= 2;
    }
    Fetched::Failed(last)
}

/// Start downloading in the background. `repaint` is called as tiles
/// come in, so the window can show the progress.
pub fn start(job: Job, repaint: impl Fn() + Send + Sync + 'static) -> Download {
    let progress = Arc::new(Mutex::new(Progress {
        total: count_tiles(job.area, job.min_z, job.max_z),
        started: Some(Instant::now()),
        ..Default::default()
    }));
    let cancel = Arc::new(AtomicBool::new(false));
    let d = Download { progress: progress.clone(), cancel: cancel.clone(), job: job.clone() };
    let repaint = Arc::new(repaint);
    std::thread::spawn(move || {
        let r = run(&job, &progress, &cancel, repaint.clone());
        let mut p = progress.lock().unwrap();
        p.finished = Some(r.map(|()| {
            let mut t = format!("{} tiles saved", p.saved);
            if p.had > 0 {
                t += &format!(", {} already there", p.had);
            }
            if p.none > 0 {
                t += &format!(", {} with no map from the server", p.none);
            }
            if p.failed > 0 {
                t += &format!(", {} failed (download again to retry them)", p.failed);
            }
            t
        }));
        drop(p);
        repaint();
    });
    d
}

fn run(job: &Job, progress: &Arc<Mutex<Progress>>, cancel: &Arc<AtomicBool>, repaint: Arc<impl Fn() + Send + Sync + 'static>) -> Result<(), String> {
    check_template(&job.template)?;
    let writer_db = prepare(&job.file, job)?;
    let reader_db = Connection::open(&job.file).map_err(|e| e.to_string())?;
    let _ = reader_db.busy_timeout(Duration::from_secs(10));

    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent(concat!("JS8-MapAware/", env!("CARGO_PKG_VERSION"), " (offline map tile download)"))
        .build()
        .into();

    // Tiles to fetch → fetchers → results → the writer.
    let (work_tx, work_rx) = sync_channel::<(u8, u32, u32)>(256);
    let work_rx = Arc::new(Mutex::new(work_rx));
    let (res_tx, res_rx) = channel::<((u8, u32, u32), Fetched)>();
    let mut fetchers = Vec::new();
    for _ in 0..FETCHERS {
        let (work_rx, res_tx, agent, cancel, template) = (work_rx.clone(), res_tx.clone(), agent.clone(), cancel.clone(), job.template.clone());
        fetchers.push(std::thread::spawn(move || {
            loop {
                let next = work_rx.lock().unwrap().recv();
                let Ok((z, x, y)) = next else { break };
                let f = fetch(&agent, &tile_url(&template, z, x, y), &cancel);
                if res_tx.send(((z, x, y), f)).is_err() {
                    break;
                }
            }
        }));
    }
    drop(res_tx);

    // The writer saves tiles in batches.
    let (wp, wc, wr) = (progress.clone(), cancel.clone(), repaint.clone());
    let writer = std::thread::spawn(move || -> Result<(), String> {
        let mut db = writer_db;
        let mut batch: Vec<((u8, u32, u32), Vec<u8>)> = Vec::new();
        let mut last_draw = Instant::now();
        let flush = |db: &mut Connection, batch: &mut Vec<((u8, u32, u32), Vec<u8>)>| -> Result<(), String> {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            {
                let mut st = tx
                    .prepare_cached("INSERT OR REPLACE INTO tiles (zoom_level, tile_column, tile_row, tile_data) VALUES (?1, ?2, ?3, ?4)")
                    .map_err(|e| e.to_string())?;
                for ((z, x, y), data) in batch.drain(..) {
                    let row = (1u32 << z) - 1 - y; // MBTiles counts rows from the bottom
                    st.execute(rusqlite::params![z as i64, x as i64, row as i64, data]).map_err(|e| e.to_string())?;
                }
            }
            tx.commit().map_err(|e| e.to_string())
        };
        for (id, f) in res_rx {
            {
                let mut p = wp.lock().unwrap();
                p.done += 1;
                match &f {
                    Fetched::Tile(b) => {
                        p.saved += 1;
                        p.bytes += b.len() as u64;
                    }
                    Fetched::None => p.none += 1,
                    Fetched::Failed(e) => {
                        if !wc.load(Ordering::Relaxed) {
                            p.failed += 1;
                            p.last_error = e.clone();
                        } else {
                            p.done -= 1;
                        }
                    }
                }
            }
            if let Fetched::Tile(b) = f {
                batch.push((id, b));
            }
            if batch.len() >= 200 {
                flush(&mut db, &mut batch)?;
            }
            if last_draw.elapsed() > Duration::from_millis(250) {
                wr();
                last_draw = Instant::now();
            }
        }
        if !batch.is_empty() {
            flush(&mut db, &mut batch)?;
        }
        // Move everything from the -wal side file into the .mbtiles file, so
        // the .mbtiles file alone is complete (to copy elsewhere). Switching
        // back to a plain journal only works if the map isn't reading it.
        let _ = db.busy_timeout(Duration::from_secs(30));
        let _ = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        let _ = db.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()));
        Ok(())
    });

    // Hand out every tile not already in the file, lowest zoom first.
    let mut have = reader_db
        .prepare("SELECT 1 FROM tiles WHERE zoom_level=?1 AND tile_column=?2 AND tile_row=?3")
        .map_err(|e| e.to_string())?;
    let mut last_draw = Instant::now();
    'all: for z in job.min_z..=job.max_z {
        let (x0, x1, y0, y1) = tile_range(job.area, z);
        for x in x0..=x1 {
            for y in y0..=y1 {
                if cancel.load(Ordering::Relaxed) {
                    break 'all;
                }
                let row = (1u32 << z) - 1 - y;
                if have.exists(rusqlite::params![z as i64, x as i64, row as i64]).unwrap_or(false) {
                    let mut p = progress.lock().unwrap();
                    p.had += 1;
                    p.done += 1;
                    drop(p);
                    if last_draw.elapsed() > Duration::from_millis(250) {
                        repaint();
                        last_draw = Instant::now();
                    }
                    continue;
                }
                if work_tx.send((z, x, y)).is_err() {
                    break 'all;
                }
            }
        }
    }
    drop(have);
    drop(reader_db);
    drop(work_tx);
    for f in fetchers {
        let _ = f.join();
    }
    writer.join().map_err(|_| "the tile writer stopped unexpectedly".to_string())??;
    if cancel.load(Ordering::Relaxed) {
        return Err("Stopped. Tiles saved so far are kept; download again to finish.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_ranges() {
        assert_eq!(tile_url("https://a/{z}/{y}/{x}", 3, 1, 2), "https://a/3/2/1");
        assert_eq!(tile_url("https://a/{z}/{x}/{-y}.png", 3, 1, 2), "https://a/3/1/5.png");
        assert!(check_template("https://a/{z}/{x}/{y}.png").is_ok());
        assert!(check_template("https://a/{z}/{x}.png").is_err());
        assert!(check_template("ftp://a/{z}/{x}/{y}").is_err());
        // The whole world is 1 tile at zoom 0 and 4 at zoom 1.
        assert_eq!(count_tiles([0.0, 0.0, 1.0, 1.0], 0, 1), 5);
        // An edge on a tile border doesn't take in the next tile.
        assert_eq!(tile_range([0.0, 0.0, 0.5, 0.5], 1), (0, 0, 0, 0));
        assert_eq!(tile_range([0.25, 0.25, 0.75, 0.75], 2), (1, 2, 1, 2));
    }

    #[test]
    fn writes_a_file_the_map_can_read() {
        let dir = std::env::temp_dir().join(format!("mapaware-dl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let job = Job {
            template: "https://example.invalid/{z}/{x}/{y}".into(),
            area: [0.0, 0.0, 0.5, 0.5],
            min_z: 0,
            max_z: 1,
            file: dir.join("t.mbtiles"),
            name: "test".into(),
            credit: "test credit".into(),
        };
        let db = prepare(&job.file, &job).unwrap();
        // A tiny valid PNG header is enough for the reader to return it.
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        db.execute("INSERT INTO tiles VALUES (1, 0, 1, ?1)", [&png]).unwrap(); // z1 x0 y0 (TMS row 1)
        drop(db);
        let src = crate::tiles::TileSource::open(&dir).unwrap();
        assert_eq!(src.get((1, 0, 0)), Some(png));
        assert_eq!(src.info.credit, "test credit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real download from the USGS server (needs the internet):
    /// cargo test --release --lib tiledl -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_usgs_download() {
        let dir = std::env::temp_dir().join(format!("mapaware-usgs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (x0, y0) = crate::geo::to_world(38.0, -78.0);
        let (x1, y1) = crate::geo::to_world(37.5, -77.5);
        let job = Job {
            template: USGS_MAPS[0].url.into(),
            area: [x0, y0, x1, y1],
            min_z: 4,
            max_z: 10,
            file: dir.join("usgs.mbtiles"),
            name: "USGS Topo".into(),
            credit: USGS_MAPS[0].credit.into(),
        };
        let mut map_reading = None;
        for round in 0..2 {
            let mut job = job.clone();
            if round == 1 {
                // The map has the file open while more zoom levels come in.
                map_reading = Some(crate::tiles::TileSource::open(&dir).unwrap());
                job.max_z = 11;
            }
            let d = start(job, || {});
            while !d.finished() {
                std::thread::sleep(Duration::from_millis(100));
            }
            let p = d.progress.lock().unwrap().clone();
            println!("round {round}: {p:?}");
            assert!(p.finished.as_ref().unwrap().is_ok());
            assert_eq!(p.done, p.total);
            if round == 0 {
                assert!(p.saved > 0);
            } else {
                assert!(p.had >= 14 && p.saved > 0); // the first 14 aren't fetched again
            }
            let wal = dir.join("usgs.mbtiles-wal");
            assert!(!wal.exists() || std::fs::metadata(&wal).unwrap().len() == 0, "the -wal file still holds tiles");
        }
        drop(map_reading);
        let src = crate::tiles::TileSource::open(&dir).unwrap();
        assert_eq!((src.info.min_z, src.info.max_z), (4, 11));
        let (z, x, y) = (10, (x0 * 1024.0) as u32, (y0 * 1024.0) as u32);
        assert!(src.get((z, x, y)).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
