//! Map tiles from a folder the user chooses, read the way SitRepMapper
//! reads them:
//! - a folder of `.mbtiles` files: all of them, tried in name order, so an
//!   overview file (e.g. z4–11) and detail files (z12–16) work together;
//! - otherwise a plain tile folder laid out `z/x/y.png` (or .jpg).
//!
//! Tiles are read and decoded on a background thread and handed to the
//! map as textures. Only the tiles on screen (and their parents, used
//! while zooming) are kept, so memory stays small.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// (zoom, x, y) in the usual web map numbering (y counts down from the top).
pub type TileId = (u8, u32, u32);

/// Ready textures kept at once (each 256×256 tile is 256 KB).
const KEEP: usize = 160;

struct MbFile {
    db: Connection,
    /// MBTiles numbers rows from the bottom (TMS) unless it says "xyz".
    tms: bool,
    min_z: u8,
    max_z: u8,
    /// Covered area in web-map world units [x0, y0, x1, y1], if known.
    bounds: Option<[f64; 4]>,
}

enum Store {
    Files(Vec<MbFile>),
    Folder(PathBuf),
}

/// What the chosen folder holds, for the menu.
#[derive(Debug, Clone, Default)]
pub struct SourceInfo {
    /// Folder name.
    pub name: String,
    /// "4 MBTiles files" or "tile folder".
    pub what: String,
    pub min_z: u8,
    pub max_z: u8,
    /// Credits from the files (MBTiles "attribution" / "description").
    pub credit: String,
}

pub struct TileSource {
    store: Store,
    pub info: SourceInfo,
}

fn bounds_to_world(text: &str) -> Option<[f64; 4]> {
    let v: Vec<f64> = text.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    if v.len() != 4 {
        return None;
    }
    let (x0, y1) = crate::geo::to_world(v[1], v[0]);
    let (x1, y0) = crate::geo::to_world(v[3], v[2]);
    Some([x0, y0, x1, y1])
}

fn open_mbtiles(path: &Path) -> Result<(MbFile, String), String> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let meta = |k: &str| -> String {
        db.query_row("SELECT value FROM metadata WHERE name=?1", [k], |r| r.get::<_, String>(0)).unwrap_or_default()
    };
    let tms = !meta("scheme").eq_ignore_ascii_case("xyz");
    let bounds = bounds_to_world(&meta("bounds"));
    let mut credit = meta("attribution");
    if credit.is_empty() {
        credit = meta("description");
    }
    // The tiles table's own index makes these quick even on a large file.
    let (min_z, max_z): (Option<i64>, Option<i64>) = db
        .query_row("SELECT min(zoom_level), max(zoom_level) FROM tiles", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| format!("{} is not an MBTiles map: {e}", path.display()))?;
    let (Some(min_z), Some(max_z)) = (min_z, max_z) else {
        return Err(format!("{} has no tiles", path.display()));
    };
    Ok((MbFile { db, tms, min_z: min_z.clamp(0, 30) as u8, max_z: max_z.clamp(0, 30) as u8, bounds }, credit))
}

impl TileSource {
    pub fn open(folder: &Path) -> Result<TileSource, String> {
        if !folder.is_dir() {
            return Err(format!("{} is not a folder", folder.display()));
        }
        let name = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| folder.display().to_string());
        let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
            .map_err(|e| format!("{}: {e}", folder.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mbtiles")) && p.is_file())
            .collect();
        files.sort();
        if !files.is_empty() {
            let mut opened = Vec::new();
            let mut credits: Vec<String> = Vec::new();
            let mut errors = Vec::new();
            for f in &files {
                match open_mbtiles(f) {
                    Ok((m, c)) => {
                        if !c.is_empty() && !credits.contains(&c) {
                            credits.push(c);
                        }
                        opened.push(m);
                    }
                    Err(e) => errors.push(e),
                }
            }
            if opened.is_empty() {
                return Err(errors.join("; "));
            }
            let info = SourceInfo {
                name,
                what: format!("{} MBTiles file{}", opened.len(), if opened.len() == 1 { "" } else { "s" }),
                min_z: opened.iter().map(|m| m.min_z).min().unwrap_or(0),
                max_z: opened.iter().map(|m| m.max_z).max().unwrap_or(0),
                credit: credits.join("\n"),
            };
            return Ok(TileSource { store: Store::Files(opened), info });
        }
        // A z/x/y folder: zoom levels are the numbered sub-folders.
        let zooms: Vec<u8> = std::fs::read_dir(folder)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<u8>().ok()))
            .filter(|z| *z <= 30)
            .collect();
        if zooms.is_empty() {
            return Err(format!(
                "No map tiles in {}: it needs .mbtiles files, or numbered zoom folders (z/x/y.png)",
                folder.display()
            ));
        }
        let info = SourceInfo {
            name,
            what: "tile folder".into(),
            min_z: *zooms.iter().min().unwrap(),
            max_z: *zooms.iter().max().unwrap(),
            credit: String::new(),
        };
        Ok(TileSource { store: Store::Folder(folder.to_path_buf()), info })
    }

    /// The image bytes (JPEG / PNG) of one tile, if any file has it.
    pub fn get(&self, (z, x, y): TileId) -> Option<Vec<u8>> {
        match &self.store {
            Store::Files(files) => {
                let n = 2f64.powi(z as i32);
                let (wx0, wy0, wx1, wy1) = (x as f64 / n, y as f64 / n, (x + 1) as f64 / n, (y + 1) as f64 / n);
                for f in files {
                    if z < f.min_z || z > f.max_z {
                        continue;
                    }
                    if let Some(b) = f.bounds
                        && (wx1 < b[0] || wx0 > b[2] || wy1 < b[1] || wy0 > b[3])
                    {
                        continue;
                    }
                    let row = if f.tms { (1u32 << z) - 1 - y } else { y };
                    let r = f.db.query_row(
                        "SELECT tile_data FROM tiles WHERE zoom_level=?1 AND tile_column=?2 AND tile_row=?3",
                        [z as i64, x as i64, row as i64],
                        |r| r.get::<_, Vec<u8>>(0),
                    );
                    if let Ok(data) = r {
                        return Some(data);
                    }
                }
                None
            }
            Store::Folder(dir) => {
                for ext in ["png", "jpg", "jpeg"] {
                    let p = dir.join(z.to_string()).join(x.to_string()).join(format!("{y}.{ext}"));
                    if let Ok(data) = std::fs::read(&p) {
                        return Some(data);
                    }
                }
                None
            }
        }
    }
}

pub enum TileState {
    /// Asked for, not read yet.
    Pending,
    /// No file has this tile.
    Missing,
    Ready(TextureHandle),
}

struct Entry {
    state: TileState,
    /// Frame it was last wanted in (to drop old ones).
    used: u64,
}

#[derive(Default)]
struct Shared {
    tiles: HashMap<TileId, Entry>,
    /// Tiles to read, newest last (read newest first).
    queue: Vec<TileId>,
    stop: bool,
}

/// The tile layer the map draws: a source plus its reader thread.
pub struct TileLayer {
    shared: Arc<Mutex<Shared>>,
    wake: Sender<()>,
    pub info: SourceInfo,
    pub folder: PathBuf,
    frame: u64,
}

impl TileLayer {
    pub fn open(folder: &Path, ctx: &egui::Context) -> Result<TileLayer, String> {
        let src = TileSource::open(folder)?;
        let info = src.info.clone();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (wake, rx) = channel();
        let sh = shared.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("tiles".into())
            .spawn(move || reader(src, sh, rx, ctx))
            .map_err(|e| e.to_string())?;
        Ok(TileLayer { shared, wake, info, folder: folder.to_path_buf(), frame: 0 })
    }

    /// Call once per drawn frame before `get`.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let mut sh = self.shared.lock().unwrap();
        // Tiles not wanted this frame stay queued only if still on screen.
        let frame = self.frame;
        let tiles = &sh.tiles;
        let keep: Vec<TileId> = sh.queue.iter().copied().filter(|id| tiles.get(id).is_some_and(|e| e.used + 2 >= frame)).collect();
        sh.queue = keep;
        // Forget the least recently used textures beyond KEEP.
        let ready = sh.tiles.values().filter(|e| matches!(e.state, TileState::Ready(_))).count();
        if ready > KEEP || sh.tiles.len() > KEEP * 8 {
            let mut by_age: Vec<(u64, TileId)> = sh.tiles.iter().map(|(k, e)| (e.used, *k)).collect();
            by_age.sort();
            let drop_n = sh.tiles.len().saturating_sub(KEEP);
            for (used, id) in by_age.into_iter().take(drop_n) {
                if used + 2 < frame {
                    sh.tiles.remove(&id);
                }
            }
        }
    }

    /// The tile's texture if it's loaded; asks for it if it isn't known yet.
    /// `Some(None)` means it is being read; `None` means no such tile.
    pub fn get(&mut self, id: TileId, request: bool) -> Option<Option<TextureHandle>> {
        let mut sh = self.shared.lock().unwrap();
        let frame = self.frame;
        match sh.tiles.get_mut(&id) {
            Some(e) => {
                e.used = frame;
                match &e.state {
                    TileState::Ready(t) => Some(Some(t.clone())),
                    TileState::Pending => {
                        if !sh.queue.contains(&id) {
                            sh.queue.push(id);
                            drop(sh);
                            let _ = self.wake.send(());
                        }
                        Some(None)
                    }
                    TileState::Missing => None,
                }
            }
            None if request => {
                sh.tiles.insert(id, Entry { state: TileState::Pending, used: frame });
                sh.queue.push(id);
                drop(sh);
                let _ = self.wake.send(());
                Some(None)
            }
            None => Some(None),
        }
    }
}

impl Drop for TileLayer {
    fn drop(&mut self) {
        self.shared.lock().unwrap().stop = true;
        let _ = self.wake.send(());
    }
}

fn reader(src: TileSource, shared: Arc<Mutex<Shared>>, wake: Receiver<()>, ctx: egui::Context) {
    loop {
        let next = {
            let mut sh = shared.lock().unwrap();
            if sh.stop {
                return;
            }
            sh.queue.pop()
        };
        let Some(id) = next else {
            // Nothing to do: wait to be woken (or the layer to be dropped).
            if wake.recv().is_err() {
                return;
            }
            continue;
        };
        let state = match src.get(id).and_then(|bytes| decode(&bytes)) {
            Some(img) => TileState::Ready(ctx.load_texture(format!("tile{}/{}/{}", id.0, id.1, id.2), img, TextureOptions::LINEAR)),
            None => TileState::Missing,
        };
        let mut sh = shared.lock().unwrap();
        if let Some(e) = sh.tiles.get_mut(&id) {
            e.state = state;
        }
        drop(sh);
        ctx.request_repaint();
    }
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tms_and_xyz_mbtiles() {
        let dir = std::env::temp_dir().join(format!("js8ma-tiles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, scheme) in [("a.mbtiles", "tms"), ("b.mbtiles", "xyz")] {
            let db = Connection::open(dir.join(name)).unwrap();
            db.execute_batch(&format!(
                "CREATE TABLE metadata(name TEXT, value TEXT);
                 INSERT INTO metadata VALUES('scheme','{scheme}');
                 CREATE TABLE tiles(zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, tile_data BLOB);"
            ))
            .unwrap();
        }
        // z=2, x=1, y=0 (top row): TMS row 3 in a.mbtiles; xyz row 0 at z=3 in b.mbtiles.
        Connection::open(dir.join("a.mbtiles")).unwrap().execute("INSERT INTO tiles VALUES(2,1,3,x'AA')", []).unwrap();
        Connection::open(dir.join("b.mbtiles")).unwrap().execute("INSERT INTO tiles VALUES(3,5,0,x'BB')", []).unwrap();
        let s = TileSource::open(&dir).unwrap();
        assert_eq!((s.info.min_z, s.info.max_z), (2, 3));
        assert_eq!(s.info.what, "2 MBTiles files");
        assert_eq!(s.get((2, 1, 0)), Some(vec![0xAA]));
        assert_eq!(s.get((3, 5, 0)), Some(vec![0xBB]));
        assert_eq!(s.get((2, 1, 1)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_zxy_folder_and_rejects_empty() {
        let dir = std::env::temp_dir().join(format!("js8ma-zxy-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("5/9")).unwrap();
        std::fs::write(dir.join("5/9/12.png"), [1u8, 2, 3]).unwrap();
        let s = TileSource::open(&dir).unwrap();
        assert_eq!(s.info.what, "tile folder");
        assert_eq!(s.get((5, 9, 12)), Some(vec![1, 2, 3]));
        let empty = std::env::temp_dir().join(format!("js8ma-empty-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert!(TileSource::open(&empty).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }
}
