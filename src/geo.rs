//! Map maths: Web Mercator "world" coordinates (0..1 across and down, the
//! same layout map tiles use), distances and bearings.

use std::f64::consts::PI;

pub const MAX_LAT: f64 = 85.051_128_78;

/// (lat, lon) in degrees -> world (x, y), each 0..1.
pub fn to_world(lat: f64, lon: f64) -> (f64, f64) {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    let x = (lon + 180.0) / 360.0;
    let y = 0.5 - (PI / 4.0 + lat / 2.0).tan().ln() / (2.0 * PI);
    (x, y)
}

/// World (x, y) -> (lat, lon) in degrees.
pub fn from_world(x: f64, y: f64) -> (f64, f64) {
    let lon = x * 360.0 - 180.0;
    let lat = (2.0 * ((0.5 - y) * 2.0 * PI).exp().atan() - PI / 2.0).to_degrees();
    (lat, lon)
}

/// Great-circle distance in km and initial bearing in degrees from a to b.
pub fn distance_bearing(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let (la1, lo1) = (a.0.to_radians(), a.1.to_radians());
    let (la2, lo2) = (b.0.to_radians(), b.1.to_radians());
    let dlat = la2 - la1;
    let dlon = lo2 - lo1;
    let h = (dlat / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlon / 2.0).sin().powi(2);
    let km = 2.0 * 6371.0 * h.sqrt().asin();
    let y = dlon.sin() * la2.cos();
    let x = la1.cos() * la2.sin() - la1.sin() * la2.cos() * dlon.cos();
    let brg = (y.atan2(x).to_degrees() + 360.0) % 360.0;
    (km, brg)
}

/// "N", "NE", ... for a bearing.
pub fn compass(brg: f64) -> &'static str {
    const P: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    P[(((brg + 22.5) % 360.0) / 45.0) as usize % 8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let (x, y) = to_world(38.5, -85.7);
        let (lat, lon) = from_world(x, y);
        assert!((lat - 38.5).abs() < 1e-9 && (lon + 85.7).abs() < 1e-9);
        assert_eq!(to_world(0.0, 0.0), (0.5, 0.5));
    }

    #[test]
    fn distance() {
        // New York to London, about 5570 km, bearing about 51°.
        let (km, brg) = distance_bearing((40.7128, -74.0060), (51.5074, -0.1278));
        assert!((km - 5570.0).abs() < 20.0, "{km}");
        assert!((brg - 51.0).abs() < 2.0, "{brg}");
        assert_eq!(compass(brg), "NE");
    }
}
