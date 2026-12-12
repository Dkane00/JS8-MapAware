//! JS8Call's TCP API: one JSON object per line, `{"type", "value", "params"}`.
//! This turns each line into an [`Event`] the rest of the program can use.
//!
//! Field names and quirks follow what JS8Map Spotter (KW3KW) found in live
//! JS8Call logs: numbers sometimes arrive as strings, BAND_ACTIVITY is keyed by
//! offset with the callsign inside TEXT, CALL_ACTIVITY is keyed by callsign.

use serde_json::{Map, Value};

/// The only requests JS8-MapAware ever sends. All of them just ask JS8Call
/// for information; none of them can make the radio transmit.
pub const SAFE_REQUESTS: &[&str] = &[
    "STATION.GET_CALLSIGN",
    "STATION.GET_GRID",
    "STATION.GET_INFO",
    "RIG.GET_FREQ",
    "RX.GET_BAND_ACTIVITY",
    "RX.GET_CALL_ACTIVITY",
];

/// One station JS8Call heard, as found in a spot or an activity list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Heard {
    pub call: String,
    pub grid: String,
    pub snr: f64,
    pub dial: f64,
    pub offset: f64,
    pub speed: i64,
    /// JS8Call's own decode time (ms since 1970), 0 if it gave none.
    pub utc_ms: i64,
    /// Full decoded text, when the message carries one.
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Directed {
    pub from: String,
    pub to: String,
    pub cmd: String,
    /// EXTRA: for an SNR report, how well the sender hears the station it is
    /// talking to (e.g. "-05").
    pub extra: String,
    pub text: String,
    pub grid: String,
    /// How well WE hear the sender.
    pub snr: f64,
    pub dial: f64,
    pub offset: f64,
    pub utc_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Spot(Heard),
    Directed(Directed),
    BandActivity(Vec<Heard>),
    CallActivity(Vec<Heard>),
    /// Our own station: callsign and/or grid (either may be empty).
    MyStation { call: String, grid: String },
    /// Dial frequency in Hz.
    Dial(f64),
    /// Text we transmitted (TX.TEXT / TX.FRAME / TX.SENT).
    TxText(String),
    /// One decoded frame of anyone's message (RX.ACTIVITY): a message's
    /// first frame starts "FROM: TO …".
    Activity { text: String, utc_ms: i64 },
    Close,
    Other(String),
}

/// A JSON request line for one of the [`SAFE_REQUESTS`]. Anything else is
/// refused, so a programming mistake can never key the radio.
pub fn request_line(kind: &str) -> Option<String> {
    if !SAFE_REQUESTS.contains(&kind) {
        return None;
    }
    let v = serde_json::json!({"type": kind, "value": "", "params": {}});
    Some(format!("{v}\n"))
}

fn num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn first<'a>(m: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| m.get(*k).filter(|v| !v.is_null()))
}

pub fn norm_call(s: &str) -> String {
    s.trim().to_ascii_uppercase()
}

fn heard_from(m: &Map<String, Value>, call: String) -> Heard {
    Heard {
        call,
        grid: crate::grid::clean_grid(&text(first(m, &["GRID", "LOCATOR"]))),
        snr: num(m.get("SNR")),
        dial: num(first(m, &["DIAL", "FREQ"])),
        offset: num(m.get("OFFSET")),
        speed: num(m.get("SPEED")) as i64,
        utc_ms: num(m.get("UTC")) as i64,
        text: text(m.get("TEXT")),
    }
}

/// Callsign at the start of a decoded line, "N4SIMX: KW3KW SNR +05" -> N4SIMX.
pub fn call_before_colon(t: &str) -> String {
    match t.split_once(':') {
        Some((c, _)) => {
            let c = norm_call(c);
            if !c.is_empty() && c.len() <= 12 && !c.contains(' ') { c } else { String::new() }
        }
        None => String::new(),
    }
}

/// Parse one line from JS8Call. Returns None for lines that are not JSON.
pub fn parse_line(line: &str) -> Option<Event> {
    let msg: Value = serde_json::from_str(line.trim()).ok()?;
    let kind = msg.get("type").and_then(Value::as_str).unwrap_or("").to_string();
    let value = text(msg.get("value"));
    let empty = Map::new();
    let params = msg.get("params").and_then(Value::as_object).unwrap_or(&empty);

    let ev = match kind.as_str() {
        "RX.SPOT" => {
            let call = norm_call(&text(first(params, &["CALL", "CALLSIGN"])));
            Event::Spot(heard_from(params, call))
        }
        "RX.DIRECTED" => Event::Directed(Directed {
            from: norm_call(&text(params.get("FROM"))),
            to: norm_call(&text(params.get("TO"))),
            cmd: text(params.get("CMD")),
            extra: text(params.get("EXTRA")),
            text: {
                let t = text(params.get("TEXT"));
                if t.is_empty() { value.clone() } else { t }
            },
            grid: crate::grid::clean_grid(&text(params.get("GRID"))),
            snr: num(params.get("SNR")),
            dial: num(first(params, &["DIAL", "FREQ"])),
            offset: num(params.get("OFFSET")),
            utc_ms: num(params.get("UTC")) as i64,
        }),
        "RX.ACTIVITY" => Event::Activity { text: value.clone(), utc_ms: num(params.get("UTC")) as i64 },
        "RX.BAND_ACTIVITY" => {
            let mut list = Vec::new();
            for item in params.values().filter_map(Value::as_object) {
                let mut call = norm_call(&text(first(item, &["CALLSIGN", "CALL", "FROM"])));
                if call.is_empty() {
                    call = call_before_colon(&text(item.get("TEXT")));
                }
                let latest = heard_from(item, call);
                // JS8Call Subspace Edition adds HISTORY: earlier decodes at
                // this offset, possibly from other stations.
                if let Some(hist) = item.get("HISTORY").and_then(Value::as_array) {
                    for h in hist.iter().filter_map(Value::as_object) {
                        let t = text(h.get("TEXT"));
                        let mut e = Heard {
                            call: call_before_colon(&t),
                            snr: num(h.get("SNR")),
                            utc_ms: num(h.get("UTC")) as i64,
                            text: t,
                            ..latest.clone()
                        };
                        e.grid = String::new();
                        if e.utc_ms != latest.utc_ms || e.call != latest.call {
                            list.push(e);
                        }
                    }
                }
                list.push(latest);
            }
            Event::BandActivity(list)
        }
        "RX.CALL_ACTIVITY" => {
            let mut list = Vec::new();
            for (key, item) in params {
                if key.starts_with('_') {
                    continue;
                }
                if let Some(item) = item.as_object() {
                    list.push(heard_from(item, norm_call(key)));
                }
            }
            Event::CallActivity(list)
        }
        "STATION.CALLSIGN" => {
            let c = text(first(params, &["CALLSIGN", "CALL"]));
            let c = if c.is_empty() { value.clone() } else { c };
            Event::MyStation { call: norm_call(&c), grid: String::new() }
        }
        "STATION.GRID" | "STATION.INFO" => my_station(params, &value),
        "RIG.FREQ" | "STATION.STATUS" => Event::Dial(num(params.get("DIAL"))),
        "TX.TEXT" | "TX.FRAME" | "TX.SENT" => {
            let t = if value.is_empty() { text(params.get("TEXT")) } else { value.clone() };
            Event::TxText(t)
        }
        "CLOSE" => Event::Close,
        _ => Event::Other(kind),
    };
    Some(ev)
}

/// JS8Call versions disagree on where they put the callsign and grid in
/// STATION.INFO / STATION.GRID, so look everywhere and tell them apart by shape.
fn my_station(params: &Map<String, Value>, value: &str) -> Event {
    use crate::grid::is_valid_grid;
    let mut call = String::new();
    let mut grid = crate::grid::clean_grid(&text(params.get("GRID")));
    let raw = norm_call(&text(first(params, &["CALLSIGN", "CALL"])));
    if !raw.is_empty() {
        if is_valid_grid(&raw) {
            if grid.is_empty() {
                grid = raw;
            }
        } else {
            call = raw;
        }
    }
    for tok in value.split_whitespace().map(norm_call) {
        if grid.is_empty() && is_valid_grid(&tok) {
            grid = crate::grid::clean_grid(&tok);
        } else if call.is_empty()
            && !is_valid_grid(&tok)
            && tok.chars().any(|c| c.is_ascii_digit())
            && tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
        {
            call = tok;
        }
    }
    Event::MyStation { call, grid }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spot() {
        let e = parse_line(r#"{"type":"RX.SPOT","value":"","params":{"CALL":"k1abc","GRID":"FN31","SNR":-12,"DIAL":7078000,"OFFSET":"1500"}}"#).unwrap();
        match e {
            Event::Spot(h) => {
                assert_eq!(h.call, "K1ABC");
                assert_eq!(h.grid, "FN31");
                assert_eq!(h.snr, -12.0);
                assert_eq!(h.offset, 1500.0);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn band_activity() {
        let e = parse_line(r#"{"type":"RX.BAND_ACTIVITY","params":{"1845":{"DIAL":7078000,"OFFSET":1845,"SNR":-5,"TEXT":"N4SIMX: W6MZT SNR +05 ","UTC":1765400000000},"_ID":1}}"#).unwrap();
        match e {
            Event::BandActivity(v) => {
                assert_eq!(v.len(), 1);
                assert_eq!(v[0].call, "N4SIMX");
            }
            _ => panic!(),
        }
    }

    #[test]
    fn band_activity_history() {
        let e = parse_line(r#"{"type":"RX.BAND_ACTIVITY","params":{"1903":{"DIAL":7110000,"OFFSET":1903,"SNR":-13,"TEXT":"W4TSTX: @HB HEARTBEAT CN82 ","UTC":20,"HISTORY":[{"SNR":-18,"TEXT":"K4RELY: W6MZT SNR -15 ","UTC":10},{"SNR":-13,"TEXT":"W4TSTX: @HB HEARTBEAT CN82 ","UTC":20}]}}}"#).unwrap();
        match e {
            Event::BandActivity(v) => {
                let calls: Vec<&str> = v.iter().map(|h| h.call.as_str()).collect();
                assert_eq!(calls, ["K4RELY", "W4TSTX"]);
                assert_eq!(v[0].dial, 7_110_000.0);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn call_activity_skips_id() {
        let e = parse_line(r#"{"type":"RX.CALL_ACTIVITY","params":{"N0CALX":{"GRID":"","SNR":-7,"UTC":1},"_ID":5}}"#).unwrap();
        assert!(matches!(e, Event::CallActivity(v) if v.len() == 1 && v[0].call == "N0CALX"));
    }

    #[test]
    fn station_info_grid_in_callsign_field() {
        let e = parse_line(r#"{"type":"STATION.INFO","params":{"CALLSIGN":"EM73"},"value":"W6MZT EM73"}"#).unwrap();
        assert_eq!(e, Event::MyStation { call: "W6MZT".into(), grid: "EM73".into() });
    }

    #[test]
    fn refuses_unsafe_requests() {
        assert!(request_line("TX.SEND_MESSAGE").is_none());
        assert!(request_line("RX.GET_BAND_ACTIVITY").is_some());
    }
}
