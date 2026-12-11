//! The built-in offline world map (Natural Earth, public domain): land,
//! lakes, state/province borders and place names. Built once at start-up
//! into ready-to-draw triangles in world coordinates.
//!
//! The data file is made by `tools/make_basemap.py`.

use crate::geo::to_world;
use serde::Deserialize;

static BASEMAP_JSON: &[u8] = include_bytes!("../assets/basemap.json");

/// Bounding box in world coordinates: min x, min y, max x, max y.
pub type BBox = [f32; 4];

pub struct Area {
    /// Vertices in world coordinates.
    pub verts: Vec<[f32; 2]>,
    /// Triangles, three vertex numbers each.
    pub tris: Vec<u32>,
    /// Each ring's range in `verts` (outer edge first, then holes).
    pub rings: Vec<std::ops::Range<usize>>,
    pub bbox: BBox,
}

pub struct Line {
    pub pts: Vec<[f32; 2]>,
    pub bbox: BBox,
}

pub struct Label {
    pub name: String,
    /// World position.
    pub pos: [f32; 2],
    /// First zoom level to show it at.
    pub min_zoom: f32,
    pub pop: u64,
    pub capital: bool,
}

pub struct BaseMap {
    pub land: Vec<Area>,
    pub lakes: Vec<Area>,
    pub states: Vec<Line>,
    pub countries: Vec<Label>,
    /// Biggest first.
    pub places: Vec<Label>,
}

#[derive(Deserialize)]
struct RawLabel {
    n: String,
    x: f64,
    y: f64,
    z: f64,
    #[serde(default)]
    p: u64,
    #[serde(default)]
    c: u8,
}

#[derive(Deserialize)]
struct Raw {
    land: Vec<Vec<Vec<f64>>>,
    lakes: Vec<Vec<Vec<f64>>>,
    states: Vec<Vec<f64>>,
    countries: Vec<RawLabel>,
    places: Vec<RawLabel>,
}

fn grow(b: &mut BBox, p: [f32; 2]) {
    b[0] = b[0].min(p[0]);
    b[1] = b[1].min(p[1]);
    b[2] = b[2].max(p[0]);
    b[3] = b[3].max(p[1]);
}

const EMPTY: BBox = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];

fn world_pts(flat: &[f64]) -> Vec<[f32; 2]> {
    flat.chunks_exact(2)
        .map(|c| {
            let (x, y) = to_world(c[1], c[0]);
            [x as f32, y as f32]
        })
        .collect()
}

fn area(rings: &[Vec<f64>]) -> Option<Area> {
    let mut verts: Vec<[f32; 2]> = Vec::new();
    let mut ranges = Vec::new();
    let mut holes = Vec::new();
    for (i, r) in rings.iter().enumerate() {
        let mut pts = world_pts(r);
        // Rings repeat their first point at the end; the triangulator doesn't want that.
        if pts.len() > 1 && pts.first() == pts.last() {
            pts.pop();
        }
        if pts.len() < 3 {
            if i == 0 {
                return None;
            }
            continue;
        }
        if i > 0 {
            holes.push(verts.len());
        }
        let start = verts.len();
        verts.extend(pts);
        ranges.push(start..verts.len());
    }
    let flat: Vec<f64> = verts.iter().flat_map(|p| [p[0] as f64, p[1] as f64]).collect();
    let tris = earcutr::earcut(&flat, &holes, 2).ok()?;
    let mut bbox = EMPTY;
    for p in &verts {
        grow(&mut bbox, *p);
    }
    Some(Area { verts, tris: tris.into_iter().map(|i| i as u32).collect(), rings: ranges, bbox })
}

fn label(l: &RawLabel) -> Label {
    let (x, y) = to_world(l.y, l.x);
    Label { name: l.n.clone(), pos: [x as f32, y as f32], min_zoom: l.z as f32, pop: l.p, capital: l.c == 1 }
}

impl BaseMap {
    pub fn load() -> BaseMap {
        let raw: Raw = serde_json::from_slice(BASEMAP_JSON).expect("built-in map data");
        BaseMap {
            land: raw.land.iter().filter_map(|p| area(p)).collect(),
            lakes: raw.lakes.iter().filter_map(|p| area(p)).collect(),
            states: raw
                .states
                .iter()
                .map(|l| {
                    let pts = world_pts(l);
                    let mut bbox = EMPTY;
                    for p in &pts {
                        grow(&mut bbox, *p);
                    }
                    Line { pts, bbox }
                })
                .collect(),
            countries: raw.countries.iter().map(label).collect(),
            places: raw.places.iter().map(label).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn loads() {
        let m = super::BaseMap::load();
        assert!(m.land.len() > 1000);
        assert!(m.land.iter().all(|a| !a.tris.is_empty()));
        assert!(m.places.len() > 5000);
    }
}
