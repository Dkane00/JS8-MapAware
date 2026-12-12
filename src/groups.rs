//! JS8Call groups (@MAGNET, @AMRRON …): which ones the user watches, their
//! colors, and which stations are members — a station counts as a member of
//! a group once it is heard sending a message to it (like Spotter's group
//! monitor).

use crate::model::Model;
use crate::msglog;
use std::collections::HashMap;
use std::path::PathBuf;

/// Colors given to groups in turn; the user can change them.
pub const PALETTE: [[u8; 3]; 8] = [
    [0x42, 0xa5, 0xf5], // blue
    [0x66, 0xbb, 0x6a], // green
    [0xff, 0xca, 0x28], // amber
    [0xab, 0x47, 0xbc], // purple
    [0x26, 0xa6, 0x9a], // teal
    [0xef, 0x53, 0x50], // red
    [0x8d, 0x6e, 0x63], // brown
    [0xec, 0xef, 0xf1], // white
];

/// A group name as JS8Call writes it: "@MAGNET".
pub fn clean_name(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches('@').to_ascii_uppercase();
    (!s.is_empty() && s.len() <= 12 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')).then(|| format!("@{s}"))
}

/// JS8Call's settings files (JS8Call.ini, "JS8Call - subspace.ini" …),
/// newest first. Linux keeps them in ~/.config; Windows in a JS8Call
/// folder under AppData\Local, so folders named JS8Call* are looked in too.
fn ini_files() -> Vec<PathBuf> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let mut dirs_to_read: Vec<PathBuf> = [dirs::config_dir(), dirs::data_local_dir()].into_iter().flatten().collect();
    let mut i = 0;
    while i < dirs_to_read.len() {
        let top = i < 2;
        let Ok(rd) = std::fs::read_dir(&dirs_to_read[i]) else {
            i += 1;
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("JS8Call") {
                continue;
            }
            if name.ends_with(".ini") {
                let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                files.push((t, e.path()));
            } else if top && e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs_to_read.push(e.path());
            }
        }
        i += 1;
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.dedup_by(|a, b| a.1 == b.1);
    files.into_iter().map(|(_, p)| p).collect()
}

/// The "Callsign Groups" from a JS8Call settings file's [Configuration]
/// section (Qt writes "@" as "@@").
pub fn groups_in_ini(text: &str) -> Vec<String> {
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line.to_string();
        } else if section == "[Configuration]"
            && let Some(v) = line.strip_prefix("MyGroups=")
        {
            return v.replace("@@", "@").split(',').filter_map(clean_name).collect();
        }
    }
    Vec::new()
}

/// The groups in all of JS8Call's settings files (each JS8Call copy, such
/// as Subspace Edition's "--rig-name" one, keeps its own), newest file
/// first, and the files they came from.
pub fn from_js8call() -> Option<(Vec<PathBuf>, Vec<String>)> {
    let mut files = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for p in ini_files() {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let g = groups_in_ini(&text);
        if g.is_empty() {
            continue;
        }
        for n in g {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        files.push(p);
    }
    (!names.is_empty()).then_some((files, names))
}

/// Callsign → the watched groups it sent to since `since`, most recent first.
pub fn members(m: &Model, since: i64, watched: &[String]) -> HashMap<String, Vec<String>> {
    let mut last: HashMap<(String, String), i64> = HashMap::new();
    for l in msglog::build(m, since) {
        if watched.contains(&l.to) {
            let e = last.entry((l.from.clone(), l.to.clone())).or_insert(l.ts);
            *e = (*e).max(l.ts);
        }
    }
    let mut by_call: HashMap<String, Vec<(i64, String)>> = HashMap::new();
    for ((call, group), ts) in last {
        by_call.entry(call).or_default().push((ts, group));
    }
    by_call
        .into_iter()
        .map(|(call, mut v)| {
            v.sort_by(|a, b| b.0.cmp(&a.0));
            (call, v.into_iter().map(|(_, g)| g).collect())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BandTextRec;

    #[test]
    fn reads_js8call_groups() {
        let ini = "[General]\nMyGroups=@@WRONG\n[Configuration]\nConfiguration\\MyGroups=@@OLD\nMyGroups=@@AMRRON, @@MAGNET, @@GHOSTNET\nMyGroupsSeeded=true\n";
        assert_eq!(groups_in_ini(ini), vec!["@AMRRON", "@MAGNET", "@GHOSTNET"]);
        assert_eq!(clean_name(" magnet "), Some("@MAGNET".into()));
        assert_eq!(clean_name("@"), None);
    }

    #[test]
    fn members_from_group_messages() {
        let mut m = Model::in_memory();
        let band = |call: &str, text: &str, ts: i64| BandTextRec { call: call.into(), text: text.into(), snr: -10.0, dial: 7_078_000.0, offset: 1500.0, ts };
        m.band_text.push(band("W1AW", "W1AW: @MAGNET NET TONIGHT", 1_000));
        m.band_text.push(band("W1AW", "W1AW: @AMRRON SNR?", 5_000));
        m.band_text.push(band("K1ABC", "K1ABC: @OTHER HELLO", 2_000));
        m.band_text.push(band("N0XYZ", "N0XYZ: W1AW HELLO", 3_000));
        let g = members(&m, 0, &["@MAGNET".into(), "@AMRRON".into()]);
        assert_eq!(g.get("W1AW"), Some(&vec!["@AMRRON".to_string(), "@MAGNET".to_string()]));
        assert!(!g.contains_key("K1ABC") && !g.contains_key("N0XYZ"));
    }
}
