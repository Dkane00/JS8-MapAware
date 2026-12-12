//! Works out what to show for each station: where it is, how we hear it,
//! whether it hears us, and whether it was heard through a heartbeat.
//!
//! Rules follow JS8Map Spotter's `build_stations_from_db` (KW3KW, GPL-3.0):
//! - "heard" = we decoded the station inside the time window, on this band;
//! - "mutual" = heard, and it also hears us (it sent us an SNR report or a
//!   message, or we replied to it with an SNR report) within the window or
//!   the last 2 hours, whichever is longer;
//! - "via heartbeat" = it sent to @HB or a HEARTBEAT in the window.

use crate::grid;
use crate::model::{Model, Source};
use std::collections::{HashMap, HashSet};

/// Spotter keeps "hears me" proof for at least this long, so a short time
/// window doesn't make mutual stations flicker back to "heard".
pub const PROOF_MIN_MS: i64 = 2 * 3600 * 1000;
/// Stations more than this far from our dial frequency belong to another band.
pub const BAND_HZ: f64 = 500_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// We hear them.
    Heard,
    /// We hear each other.
    Mutual,
}

/// Where a station's map position came from, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loc {
    /// JS8Call's own GRID field, in the last 7 days.
    Js8Call,
    /// A grid the station sent in a message, in the last 7 days.
    Text,
    /// The callsign cache: a grid heard from this station before.
    Cache,
    /// The FCC licence address (ZIP code), looked up by the map window.
    Fcc,
    /// The Canadian (ISED) licence address (postal code area).
    Ised,
    /// Not known.
    None,
}

impl Loc {
    /// True when the station sent this grid itself (not a licence address).
    pub fn from_station(self) -> bool {
        matches!(self, Loc::Js8Call | Loc::Text | Loc::Cache)
    }
}

#[derive(Debug, Clone)]
pub struct StationView {
    pub call: String,
    pub kind: Kind,
    /// Best grid known (may be 4 or 6 characters, or empty).
    pub grid: String,
    pub latlon: Option<(f64, f64)>,
    pub loc: Loc,
    /// When the grid was heard (for JS8Call, text and cache).
    pub loc_ts: i64,
    /// Licence town for FCC / ISED positions ("Dayton, OH").
    pub place: String,
    /// How well we hear them (dB), from the latest decode.
    pub snr_rx: f64,
    /// How well they hear us (dB), if they told us.
    pub snr_tx: Option<i32>,
    pub via_hb: bool,
    pub dial: f64,
    pub offset: f64,
    pub speed: i64,
    pub first_seen: i64,
    pub last_seen: i64,
    pub decodes: usize,
    /// A CommStat StatRep came in for this station (last 7 days).
    pub statrep: Option<StatRep>,
    /// MCForms this station sent (last 7 days), newest first.
    pub mcforms: Vec<McHeard>,
    /// Other stations this one worked inside the time window (not us).
    pub qso_with: Vec<String>,
}

/// Two other stations working each other (messages heard inside the window).
#[derive(Debug, Clone, PartialEq)]
pub struct Qso {
    /// The two callsigns, in alphabetical order.
    pub a: String,
    pub b: String,
    pub messages: usize,
    pub last_ts: i64,
}

/// Other stations working each other inside the window: from band activity
/// (JS8Call shows us their traffic there) and directed messages. Anything
/// to or from us is left out — our own contacts are the Mutual lines.
pub fn qsos(m: &Model, window_ms: i64, now: i64) -> Vec<Qso> {
    let me = m.my_call.as_str();
    let cutoff = (now - window_ms).max(m.clear_ms);
    // Gather (from, to, time) from every source, then count each message
    // once: the same pair within 30 s is one message heard twice.
    let mut msgs: Vec<(String, String, i64)> = Vec::new();
    for b in m.band_text.iter().filter(|b| b.ts >= cutoff) {
        if let Some((from, to)) = crate::model::message_pair(&b.text) {
            msgs.push((from, to, b.ts));
        }
    }
    msgs.extend(m.qso_msgs.iter().filter(|q| q.2 >= cutoff).cloned());
    for d in m.directed.iter().filter(|d| d.ts >= cutoff) {
        if crate::model::looks_like_call(&d.from) && crate::model::looks_like_call(&d.to) && d.from != d.to {
            msgs.push((d.from.clone(), d.to.clone(), d.ts));
        }
    }
    msgs.retain(|(f, t, _)| f != me && t != me && base_call(f) != base_call(me) && base_call(t) != base_call(me));
    msgs.sort_by(|x, y| x.2.cmp(&y.2));
    let mut last: HashMap<(String, String), i64> = HashMap::new();
    let mut seen: HashMap<(String, String), Qso> = HashMap::new();
    for (from, to, ts) in msgs {
        let prev = last.insert((from.clone(), to.clone()), ts);
        if prev.is_some_and(|p| ts - p < 30_000) {
            continue;
        }
        let (a, b) = if from < to { (from, to) } else { (to, from) };
        let e = seen.entry((a.clone(), b.clone())).or_insert(Qso { a, b, messages: 0, last_ts: ts });
        e.messages += 1;
        e.last_ts = e.last_ts.max(ts);
    }
    let mut v: Vec<Qso> = seen.into_values().collect();
    v.sort_by(|x, y| y.last_ts.cmp(&x.last_ts));
    v
}

/// An MCForm heard from a station.
#[derive(Debug, Clone, PartialEq)]
pub struct McHeard {
    pub ts: i64,
    pub msg: crate::mcforms::Message,
    /// The text as heard.
    pub text: String,
}

/// That a station sent a StatRep — not its contents (that's CommStat's job).
#[derive(Debug, Clone, PartialEq)]
pub struct StatRep {
    /// When the latest one came in.
    pub ts: i64,
    /// How many in the last 7 days.
    pub count: usize,
    /// Forwarded by this station (for the latest), if it wasn't heard direct.
    pub via: Option<String>,
}

/// Callsign -> StatRep, from messages and band text. The same StatRep seen
/// in both (or repeated within 2 minutes) counts once.
fn statreps(m: &Model) -> HashMap<String, StatRep> {
    let mut hits: Vec<(String, i64, Option<String>)> = Vec::new();
    let texts = m.directed.iter().map(|d| (&d.from, &d.text, d.ts)).chain(m.band_text.iter().map(|b| (&b.call, &b.text, b.ts)));
    for (from, text, ts) in texts {
        match crate::model::statrep_in(text) {
            Some(crate::model::StatRepIn::Own) => hits.push((from.clone(), ts, None)),
            Some(crate::model::StatRepIn::Forwarded(orig)) => hits.push((orig, ts, Some(from.clone()))),
            None => {}
        }
    }
    hits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut out: HashMap<String, StatRep> = HashMap::new();
    for (call, ts, via) in hits {
        match out.get_mut(&call) {
            Some(e) if ts - e.ts < 120_000 => {
                if via.is_none() {
                    e.via = None; // heard direct as well
                }
            }
            Some(e) => {
                e.ts = ts;
                e.count += 1;
                e.via = via;
            }
            None => {
                out.insert(call, StatRep { ts, count: 1, via });
            }
        }
    }
    out
}

/// Callsign -> MCForms heard, newest first. The same form (same number and
/// fill-in time, or within 10 minutes when it has none) counts once; the
/// longest copy is kept, in case one lost its end on the air.
fn mcforms(m: &Model) -> HashMap<String, Vec<McHeard>> {
    let mut out: HashMap<String, Vec<McHeard>> = HashMap::new();
    let texts = m.directed.iter().map(|d| (&d.from, &d.text, d.ts)).chain(m.band_text.iter().map(|b| (&b.call, &b.text, b.ts)));
    for (from, text, ts) in texts {
        let Some(msg) = crate::mcforms::parse_message(text) else { continue };
        let list = out.entry(from.clone()).or_default();
        let same = list.iter_mut().find(|h| {
            h.msg.form_id == msg.form_id
                && if msg.datecode.is_empty() || h.msg.datecode.is_empty() { (h.ts - ts).abs() < 600_000 } else { h.msg.datecode == msg.datecode }
        });
        match same {
            Some(h) => {
                if text.len() > h.text.len() {
                    h.msg = msg;
                    h.text = text.clone();
                }
                h.ts = h.ts.max(ts);
            }
            None => list.push(McHeard { ts, msg, text: text.clone() }),
        }
    }
    for list in out.values_mut() {
        list.sort_by(|a, b| b.ts.cmp(&a.ts));
    }
    out
}

/// "W3PRTX/P" -> "W3PRTX": the same operator, portable or mobile.
pub fn base_call(call: &str) -> &str {
    call.split('/').next().unwrap_or(call)
}

pub fn on_band(my_dial: f64, dial: f64) -> bool {
    my_dial <= 0.0 || dial <= 0.0 || (dial - my_dial).abs() <= BAND_HZ
}

/// Build the station list for the last `window_ms` milliseconds.
pub fn build(m: &Model, window_ms: i64, now: i64) -> Vec<StationView> {
    let me = m.my_call.as_str();
    let cutoff = (now - window_ms).max(m.clear_ms);
    let proof_cutoff = (now - window_ms.max(PROOF_MIN_MS)).max(m.clear_ms);

    // ── Grids, in order: JS8Call's own GRID field, then a grid the station
    //    sent in message text (both newest first, from the stored 7 days);
    //    the callsign cache and licence data are filled in further down. ──
    let mut field: HashMap<String, (i64, String)> = HashMap::new();
    let mut texts: HashMap<String, (i64, String)> = HashMap::new();
    let put = |map: &mut HashMap<String, (i64, String)>, call: &str, g: &str, ts: i64| {
        for c in [call, base_call(call)] {
            match map.get(c) {
                // A newer 4-character grid doesn't undo a 6-character one inside it.
                Some((t, old)) if ts < *t || (g.len() < old.len() && old.starts_with(g)) => {}
                _ => {
                    map.insert(c.to_string(), (ts, g.to_string()));
                }
            }
        }
    };
    for s in m.spots.iter().filter(|s| !s.grid.is_empty()) {
        put(&mut field, &s.call, &s.grid, s.ts);
    }
    for d in m.directed.iter().filter(|d| d.from != me) {
        if let Some(g) = crate::model::text_grid(&d.text) {
            put(&mut texts, &d.from, &g, d.ts);
        }
    }
    for b in m.band_text.iter().filter(|b| crate::model::band_text_has_grid(&b.text)) {
        if let Some(g) = crate::model::text_grid(&b.text) {
            put(&mut texts, &b.call, &g, b.ts);
        }
    }

    // ── Stations decoded in the window on this band. JS8Call's call list
    //    keeps stations for hours, so it only adds stations seen nowhere else. ──
    let mut active: HashMap<String, StationView> = HashMap::new();
    let take = |active: &mut HashMap<String, StationView>, call: &str, snr: f64, dial: f64, offset: f64, speed: i64, ts: i64| {
        let e = active.entry(call.to_string()).or_insert_with(|| StationView {
            call: call.to_string(),
            kind: Kind::Heard,
            grid: String::new(),
            latlon: None,
            loc: Loc::None,
            loc_ts: 0,
            place: String::new(),
            snr_rx: snr,
            snr_tx: None,
            via_hb: false,
            statrep: None,
            mcforms: Vec::new(),
            qso_with: Vec::new(),
            dial,
            offset,
            speed,
            first_seen: ts,
            last_seen: ts,
            decodes: 0,
        });
        e.decodes += 1;
        e.first_seen = e.first_seen.min(ts);
        if ts >= e.last_seen {
            e.last_seen = ts;
            e.snr_rx = snr;
            if dial > 0.0 {
                e.dial = dial;
            }
            if offset > 0.0 {
                e.offset = offset;
            }
            if speed > 0 {
                e.speed = speed;
            }
        }
    };
    for s in &m.spots {
        if s.ts >= cutoff && s.call != me && s.source != Source::CallActivity && on_band(m.my_dial, s.dial) {
            take(&mut active, &s.call, s.snr, s.dial, s.offset, s.speed, s.ts);
        }
    }
    let mut call_list_only: HashMap<&str, (f64, f64, f64, i64, i64)> = HashMap::new();
    for s in &m.spots {
        if s.ts >= cutoff && s.call != me && s.source == Source::CallActivity && !active.contains_key(&s.call) {
            let e = call_list_only.entry(&s.call).or_insert((s.snr, s.dial, s.offset, s.speed, s.ts));
            if s.ts >= e.4 {
                *e = (s.snr, s.dial, s.offset, s.speed, s.ts);
            }
        }
    }
    for (call, (snr, dial, offset, speed, ts)) in call_list_only {
        take(&mut active, call, snr, dial, offset, speed, ts);
    }

    // ── Heard via heartbeat ──
    let mut via_hb: HashSet<&str> = HashSet::new();
    for d in m.directed.iter().filter(|d| d.ts >= cutoff) {
        if d.to.starts_with("@HB") || d.text.to_ascii_uppercase().contains("@HB") {
            via_hb.insert(&d.from);
        }
    }
    for b in m.band_text.iter().filter(|b| b.ts >= cutoff) {
        let up = b.text.to_ascii_uppercase();
        if up.contains("@HB") || up.contains("HEARTBEAT") {
            via_hb.insert(&b.call);
        }
    }

    // ── StatReps (all kept days, not just the window) ──
    let statreps = statreps(m);
    let forms = mcforms(m);
    let mut partners: HashMap<String, Vec<String>> = HashMap::new();
    for q in qsos(m, window_ms, now) {
        partners.entry(q.a.clone()).or_default().push(q.b.clone());
        partners.entry(q.b).or_default().push(q.a);
    }

    // ── Proof they hear us ──
    let mut hears_me: HashSet<String> = HashSet::new();
    let mut snr_of_me: HashMap<String, (i64, i32)> = HashMap::new();
    if !me.is_empty() {
        for d in m.directed.iter().filter(|d| d.ts >= proof_cutoff) {
            if d.to == me && d.from != me {
                hears_me.insert(d.from.clone());
                hears_me.insert(base_call(&d.from).to_string());
                let v = d.rsnr.or_else(|| crate::model::snr_in_text(&d.text));
                if let Some(v) = v {
                    for c in [d.from.as_str(), base_call(&d.from)] {
                        let e = snr_of_me.entry(c.to_string()).or_insert((d.ts, v));
                        if d.ts >= e.0 {
                            *e = (d.ts, v);
                        }
                    }
                }
            } else if d.from == me && !d.to.is_empty() && !d.to.starts_with('@') && crate::model::snr_in_text(&d.text).is_some() {
                // We sent them an SNR report: Spotter counts this as mutual,
                // but it says nothing about how well they hear us.
                hears_me.insert(d.to.clone());
                hears_me.insert(base_call(&d.to).to_string());
            }
        }
    }

    // ── Put it together ──
    let mut out: Vec<StationView> = active
        .into_values()
        .map(|mut v| {
            let b = base_call(&v.call).to_string();
            let pick = |map: &HashMap<String, (i64, String)>| map.get(&v.call).or_else(|| map.get(&b)).cloned();
            if let Some((ts, g)) = pick(&field) {
                (v.grid, v.loc, v.loc_ts) = (g, Loc::Js8Call, ts);
            } else if let Some((ts, g)) = pick(&texts) {
                (v.grid, v.loc, v.loc_ts) = (g, Loc::Text, ts);
            } else if let Some(c) = m.cache.get(&v.call).or_else(|| m.cache.get(&b)) {
                (v.grid, v.loc, v.loc_ts) = (c.grid.clone(), Loc::Cache, c.ts);
            }
            v.latlon = grid::grid_to_latlon(&v.grid);
            v.via_hb = via_hb.contains(v.call.as_str());
            v.statrep = statreps.get(v.call.as_str()).or_else(|| statreps.get(base_call(&v.call))).cloned();
            v.mcforms = forms.get(v.call.as_str()).cloned().unwrap_or_default();
            v.qso_with = partners.get(v.call.as_str()).cloned().unwrap_or_default();
            if hears_me.contains(&v.call) || hears_me.contains(&b) {
                v.kind = Kind::Mutual;
            }
            v.snr_tx = snr_of_me.get(&v.call).or_else(|| snr_of_me.get(&b)).map(|x| x.1);
            if v.snr_tx.is_some() {
                v.kind = Kind::Mutual;
            }
            v
        })
        .collect();
    out.sort_by(|a, b| b.last_seen.cmp(&a.last_seen).then(a.call.cmp(&b.call)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Directed, Event, Heard};

    const H: i64 = 3600 * 1000;

    fn model() -> Model {
        let mut m = Model::in_memory();
        m.my_call = "W6MZT".into();
        m
    }

    #[test]
    fn qsos_between_others_only() {
        let mut m = model();
        let now = 10 * H;
        assert_eq!(crate::model::message_pair("K1ABC: W1AW SNR -05 ♢"), Some(("K1ABC".into(), "W1AW".into())));
        assert_eq!(crate::model::message_pair("K1ABC: @HB HEARTBEAT FN31"), None);
        assert_eq!(crate::model::message_pair("K1ABC: W6MZT SNR -05"), Some(("K1ABC".into(), "W6MZT".into())));
        m.apply(Event::Directed(Directed { from: "K1ABC".into(), to: "W1AW".into(), text: "K1ABC: W1AW HOW COPY?".into(), ..Directed::default() }), now - 60_000);
        m.apply(Event::Directed(Directed { from: "W1AW".into(), to: "K1ABC".into(), text: "W1AW: K1ABC FB COPY".into(), ..Directed::default() }), now - 30_000);
        m.apply(Event::Directed(Directed { from: "N2DEF".into(), to: "W6MZT".into(), text: "N2DEF: W6MZT SNR -07".into(), ..Directed::default() }), now - 20_000);
        // The same message as a live frame counts once; a new one counts.
        m.apply(Event::Activity { text: "K1ABC: W1AW HOW COPY? ".into(), utc_ms: now - 59_000 }, now);
        m.apply(Event::Activity { text: "K4XYZ: N5ABC GM ".into(), utc_ms: now - 10_000 }, now);
        m.apply(Event::Activity { text: "QTH NASHVILLE".into(), utc_ms: now - 9_000 }, now);
        let q = qsos(&m, H, now);
        assert_eq!(q.len(), 2);
        let kw = q.iter().find(|x| x.a == "K1ABC").unwrap();
        assert_eq!((kw.b.as_str(), kw.messages), ("W1AW", 2));
        let v = build(&m, H, now);
        assert_eq!(v.iter().find(|s| s.call == "K1ABC").unwrap().qso_with, vec!["W1AW".to_string()]);
    }

    #[test]
    fn mcforms_kept_once_newest_first() {
        let mut m = model();
        let now = 10 * H;
        let f = "N2TEST: @SITREP F!104 100 ST[NJ]GR[FN20] #LLBK";
        m.apply(Event::Directed(Directed { from: "N2TEST".into(), to: "@SITREP".into(), text: f.into(), ..Directed::default() }), now - 50_000);
        m.apply(Event::Directed(Directed { from: "N2TEST".into(), to: "@SITREP".into(), text: f.into(), ..Directed::default() }), now - 40_000);
        let g = "N2TEST: @SITREP F!305 12 GR[FN20] #LLBM";
        m.apply(Event::Directed(Directed { from: "N2TEST".into(), to: "@SITREP".into(), text: g.into(), ..Directed::default() }), now - 30_000);
        let v = build(&m, H, now);
        let n2 = v.iter().find(|s| s.call == "N2TEST").unwrap();
        assert_eq!(n2.mcforms.iter().map(|h| h.msg.form_id.as_str()).collect::<Vec<_>>(), vec!["F!305", "F!104"]);
    }

    #[test]
    fn statreps_marked_once_and_forwarded() {
        let mut m = model();
        let now = 10 * H;
        let sr = "N0SRCX: @MAGNET ,EM83CV,3,T31,321311111331,GA,{&%}";
        m.apply(Event::Directed(Directed { from: "N0SRCX".into(), to: "@MAGNET".into(), text: sr.into(), snr: -5.0, ..Directed::default() }), now - 60_000);
        // The same StatRep again a moment later counts once.
        m.apply(Event::Directed(Directed { from: "N0SRCX".into(), to: "@MAGNET".into(), text: sr.into(), snr: -5.0, ..Directed::default() }), now - 30_000);
        let fwd = "K4RELY: @MAGNET ,EM73,3,T32,111111111111,OK,N4FWDX,{F%}";
        m.apply(Event::Directed(Directed { from: "K4RELY".into(), to: "@MAGNET".into(), text: fwd.into(), snr: -9.0, ..Directed::default() }), now - 20_000);
        m.apply(Event::Spot(Heard { call: "N4FWDX".into(), snr: -12.0, ..Heard::default() }), now - 10_000);
        let v = build(&m, H, now);
        let n0 = v.iter().find(|s| s.call == "N0SRCX").unwrap();
        assert_eq!(n0.statrep.as_ref().map(|s| (s.count, s.via.clone())), Some((1, None)));
        let kn = v.iter().find(|s| s.call == "N4FWDX").unwrap();
        assert_eq!(kn.statrep.as_ref().and_then(|s| s.via.clone()), Some("K4RELY".into()));
        assert!(v.iter().find(|s| s.call == "K4RELY").unwrap().statrep.is_none());
    }

    #[test]
    fn heard_and_mutual() {
        let mut m = model();
        let now = 10 * H;
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "FN31".into(), snr: -10.0, ..Heard::default() }), now - 60_000);
        m.apply(Event::Spot(Heard { call: "N2DEF".into(), grid: "EM73".into(), snr: -3.0, ..Heard::default() }), now - 60_000);
        m.apply(
            Event::Directed(Directed { from: "N2DEF".into(), to: "W6MZT".into(), extra: "-07".into(), text: "N2DEF: W6MZT SNR -07".into(), snr: -4.0, ..Directed::default() }),
            now - 30_000,
        );
        let v = build(&m, H, now);
        let k1 = v.iter().find(|s| s.call == "K1ABC").unwrap();
        let n2 = v.iter().find(|s| s.call == "N2DEF").unwrap();
        assert_eq!(k1.kind, Kind::Heard);
        assert_eq!(n2.kind, Kind::Mutual);
        assert_eq!(n2.snr_tx, Some(-7));
        assert_eq!(n2.snr_rx, -4.0);
        assert!(k1.latlon.is_some());
    }

    #[test]
    fn outside_window_hidden() {
        let mut m = model();
        let now = 10 * H;
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), ..Heard::default() }), now - 3 * H);
        assert!(build(&m, H, now).is_empty());
    }

    #[test]
    fn heartbeat_grid_and_flag() {
        let mut m = model();
        let now = 10 * H;
        let h = Heard { call: "K1ABC".into(), text: "K1ABC: @HB HEARTBEAT FN42".into(), utc_ms: now - 1000, ..Heard::default() };
        m.apply(Event::BandActivity(vec![h]), now);
        let v = build(&m, H, now);
        assert_eq!(v[0].grid, "FN42");
        assert!(v[0].via_hb);
    }

    #[test]
    fn js8call_grid_beats_text_and_cache() {
        let mut m = model();
        let now = 10 * H;
        m.learn_grid("K1ABC", "DM79", crate::model::GridHow::Js8Call, now - 30 * 24 * H);
        let d = Directed { from: "K1ABC".into(), to: "N2DEF".into(), text: "K1ABC: N2DEF GRID EM73".into(), ..Directed::default() };
        m.apply(Event::Directed(d), now - 2000);
        // Only a text grid so far: it beats the month-old cache entry.
        assert_eq!(build(&m, H, now)[0].grid, "EM73");
        assert_eq!(build(&m, H, now)[0].loc, Loc::Text);
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), grid: "FN31".into(), ..Heard::default() }), now - 5000);
        let v = build(&m, H, now);
        assert_eq!((v[0].grid.as_str(), v[0].loc), ("FN31", Loc::Js8Call));
    }

    #[test]
    fn cache_places_station_without_grid() {
        let mut m = model();
        let now = 10 * H;
        m.learn_grid("K1ABC", "FN31", crate::model::GridHow::Js8Call, now - 30 * 24 * H);
        let d = Directed { from: "K1ABC/P".into(), to: "W6MZT".into(), text: "K1ABC/P: W6MZT SNR -03".into(), ..Directed::default() };
        m.apply(Event::Directed(d), now - 1000);
        let v = build(&m, H, now);
        assert_eq!((v[0].grid.as_str(), v[0].loc), ("FN31", Loc::Cache));
    }

    #[test]
    fn other_band_hidden() {
        let mut m = model();
        let now = 10 * H;
        m.my_dial = 7_078_000.0;
        m.apply(Event::Spot(Heard { call: "K1ABC".into(), dial: 14_078_000.0, ..Heard::default() }), now);
        m.my_dial = 7_078_000.0;
        assert!(build(&m, H, now).is_empty());
    }
}
