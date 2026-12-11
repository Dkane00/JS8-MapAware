//! Maidenhead grid squares: checking them, finding them in text and turning
//! them into a latitude/longitude for the map.

/// True for a 4-character (EM73) or 6-character (EM73ab) Maidenhead grid.
pub fn is_valid_grid(g: &str) -> bool {
    let b = g.trim().as_bytes();
    if b.len() != 4 && b.len() != 6 {
        return false;
    }
    let field = |c: u8| matches!(c.to_ascii_uppercase(), b'A'..=b'R');
    let sub = |c: u8| matches!(c.to_ascii_uppercase(), b'A'..=b'X');
    field(b[0])
        && field(b[1])
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && (b.len() == 4 || (sub(b[4]) && sub(b[5])))
}

/// Upper-case, trimmed and cut to 6 characters, or empty if it is not a grid.
pub fn clean_grid(g: &str) -> String {
    let g = g.trim().to_ascii_uppercase();
    let g: String = g.chars().take(6).collect();
    if is_valid_grid(&g) { g } else { String::new() }
}

/// Centre of a 4- or 6-character grid as (latitude, longitude).
pub fn grid_to_latlon(grid: &str) -> Option<(f64, f64)> {
    let g = grid.trim().to_ascii_uppercase();
    if !is_valid_grid(&g) {
        return None;
    }
    let b = g.as_bytes();
    let mut lon = (b[0] - b'A') as f64 * 20.0 - 180.0 + (b[2] - b'0') as f64 * 2.0;
    let mut lat = (b[1] - b'A') as f64 * 10.0 - 90.0 + (b[3] - b'0') as f64;
    if b.len() == 6 {
        lon += (b[4] - b'A') as f64 * (2.0 / 24.0) + 1.0 / 24.0;
        lat += (b[5] - b'A') as f64 * (1.0 / 24.0) + 1.0 / 48.0;
    } else {
        lon += 1.0;
        lat += 0.5;
    }
    Some((lat, lon))
}

/// The 6-character grid square holding a latitude/longitude.
pub fn latlon_to_grid(lat: f64, lon: f64) -> String {
    let lon = (lon + 180.0).clamp(0.0, 359.9999);
    let lat = (lat + 90.0).clamp(0.0, 179.9999);
    let c = |base: u8, v: f64| (base + v as u8) as char;
    let mut s = String::new();
    s.push(c(b'A', lon / 20.0));
    s.push(c(b'A', lat / 10.0));
    s.push(c(b'0', (lon % 20.0) / 2.0));
    s.push(c(b'0', lat % 10.0));
    s.push(c(b'A', (lon % 2.0) * 12.0));
    s.push(c(b'A', (lat % 1.0) * 24.0));
    s
}

/// First word in `text` that is a grid square ("GRID EM73" or a bare "EM73").
/// A grid after the word GRID wins over any other grid in the text.
pub fn find_grid_in_text(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_uppercase())
        .collect();
    for pair in words.windows(2) {
        if pair[0] == "GRID" && is_valid_grid(&pair[1]) {
            return Some(pair[1].clone());
        }
    }
    words.into_iter().find(|w| is_valid_grid(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids() {
        assert!(is_valid_grid("EM73"));
        assert!(is_valid_grid("em73xx"));
        assert!(!is_valid_grid("EM7"));
        assert!(!is_valid_grid("ZZ99"));
        assert!(!is_valid_grid("W6MZT"));
        assert_eq!(clean_grid(" fn31pr "), "FN31PR");
    }

    #[test]
    fn to_grid() {
        assert_eq!(latlon_to_grid(39.7589, -84.1916), "EM79VS");
        let (la, lo) = grid_to_latlon("FN31PR").unwrap();
        assert_eq!(latlon_to_grid(la, lo), "FN31PR");
    }

    #[test]
    fn latlon() {
        let (lat, lon) = grid_to_latlon("FN31").unwrap();
        assert!((lat - 41.5).abs() < 1e-9 && (lon - -73.0).abs() < 1e-9);
    }

    #[test]
    fn text() {
        assert_eq!(find_grid_in_text("K1ABC: @HB HEARTBEAT FN31").as_deref(), Some("FN31"));
        assert_eq!(find_grid_in_text("K1ABC: W6MZT GRID EM73XX").as_deref(), Some("EM73XX"));
        assert_eq!(find_grid_in_text("K1ABC: W6MZT SNR -05"), None);
    }
}
