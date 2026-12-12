//! The message log: every message heard in the last 7 days, one line each,
//! tagged by type (like Spotter's Traffic table). Built from JS8Call's
//! directed messages and band activity text; the same message heard both
//! ways is listed once.

use crate::mcforms;
use crate::model::{Model, looks_like_call, statrep_in};

/// What kind of message a line is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    StatRep,
    McForm,
    /// Typed text from one station to another (or a stored MSG).
    Qso,
    /// Typed text to a group such as @MAGNET.
    Group,
    /// A question: SNR?, GRID?, INFO?, QUERY MSGS, a form request …
    Query,
    /// What JS8Call sends by itself: heartbeats, CQs, SNR / GRID / INFO
    /// replies, ACKs, HEARING lists.
    Auto,
    /// Anything else, such as a piece of a message.
    Other,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::StatRep, Kind::McForm, Kind::Qso, Kind::Group, Kind::Query, Kind::Auto, Kind::Other];

    pub fn name(self) -> &'static str {
        match self {
            Kind::StatRep => "StatRep",
            Kind::McForm => "MCForm",
            Kind::Qso => "QSO",
            Kind::Group => "Group",
            Kind::Query => "Query",
            Kind::Auto => "Auto",
            Kind::Other => "Other",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Kind::StatRep => "CommStat status reports (read them in CommStat)",
            Kind::McForm => "MCForms (click Open to read the form)",
            Kind::Qso => "Typed messages from one station to another, and stored messages (MSG)",
            Kind::Group => "Typed messages to a group, such as @MAGNET",
            Kind::Query => "Questions: SNR?, GRID?, INFO?, STATUS?, QUERY MSGS, form requests …",
            Kind::Auto => "What JS8Call sends by itself: heartbeats, CQs, SNR / GRID / INFO replies, ACKs",
            Kind::Other => "Anything else, such as part of a message",
        }
    }
}

/// One heard message.
#[derive(Clone, Debug, PartialEq)]
pub struct LogMsg {
    pub ts: i64,
    pub from: String,
    /// A callsign, a @GROUP, or empty.
    pub to: String,
    /// The message after the sender and the station it is to.
    pub text: String,
    pub kind: Kind,
    pub snr: f64,
    /// Dial frequency and audio offset in Hz (0 when unknown).
    pub dial: f64,
    pub offset: f64,
    /// We sent it (from our own transmissions).
    pub sent: bool,
}

impl LogMsg {
    /// The whole message as sent: "TO TEXT".
    pub fn body(&self) -> String {
        if self.to.is_empty() { self.text.clone() } else if self.text.is_empty() { self.to.clone() } else { format!("{} {}", self.to, self.text) }
    }
}

/// Words JS8Call sends by itself, as the first word after the addressee.
const AUTO_WORDS: [&str; 13] = ["HEARTBEAT", "HB", "SNR", "GRID", "INFO", "STATUS", "ACK", "HEARING", "CQ", "QSL", "NACK", "YES", "NO"];
/// Questions.
const QUERY_WORDS: [&str; 4] = ["QUERY", "CMD", "MSG?", "Q?"];

/// The type of a message, from who it is to and its text.
pub fn classify(to: &str, text: &str) -> Kind {
    let full = format!("{to} {text}");
    if statrep_in(&full).is_some() {
        return Kind::StatRep;
    }
    let up = text.trim().to_ascii_uppercase();
    if up.starts_with("E? F!") || up.contains(" E? F!") {
        return Kind::Query;
    }
    if mcforms::parse_message(&full).is_some() {
        return Kind::McForm;
    }
    let first = up.split_whitespace().next().unwrap_or("");
    if first.ends_with('?') || QUERY_WORDS.contains(&first) {
        return Kind::Query;
    }
    let t = to.to_ascii_uppercase();
    if t == "@HB" || t == "@ALLCALL" && (first == "CQ" || first.is_empty()) || AUTO_WORDS.contains(&first) || up.starts_with("CQ ") {
        return Kind::Auto;
    }
    if t.starts_with('@') {
        Kind::Group
    } else if looks_like_call(&t) {
        Kind::Qso
    } else {
        Kind::Other
    }
}

/// Split "W1AW: K1ABC HELLO ♢" into ("W1AW", "K1ABC", "HELLO"). A line
/// without a sender gets `call` as sender and no addressee.
fn split(call: &str, line: &str) -> (String, String, String) {
    let line = line.trim().trim_end_matches('♢').trim();
    let (from, body) = match line.split_once(':') {
        Some((f, rest)) if looks_like_call(f.trim()) => (f.trim().to_ascii_uppercase(), rest.trim()),
        _ => (call.to_ascii_uppercase(), line),
    };
    let mut words = body.splitn(2, char::is_whitespace);
    let first = words.next().unwrap_or("").trim_end_matches(',');
    if first.starts_with('@') || (looks_like_call(first) && first.to_ascii_uppercase() != from) {
        let to = first.to_ascii_uppercase();
        let rest = words.next().unwrap_or("").trim().to_string();
        (from, to, rest)
    } else {
        (from, String::new(), body.to_string())
    }
}

/// Every message heard since `since` (milliseconds), oldest first.
pub fn build(m: &Model, since: i64) -> Vec<LogMsg> {
    let mut all: Vec<LogMsg> = Vec::new();
    for d in m.directed.iter().filter(|d| d.ts >= since) {
        let (line, sent) = match d.text.strip_suffix("[TX]") {
            Some(t) => (t.trim_end(), true),
            None => (d.text.as_str(), false),
        };
        let (from, to, text) = split(&d.from, line);
        let to = if to.is_empty() { d.to.to_ascii_uppercase() } else { to };
        all.push(LogMsg { ts: d.ts, kind: classify(&to, &text), from, to, text, snr: d.snr, dial: d.dial, offset: d.offset, sent });
    }
    for b in m.band_text.iter().filter(|b| b.ts >= since) {
        let (from, to, text) = split(&b.call, &b.text);
        if to.is_empty() && text.is_empty() {
            continue; // just "W1AW:" — the rest wasn't decoded
        }
        all.push(LogMsg { ts: b.ts, kind: classify(&to, &text), from, to, text, snr: b.snr, dial: b.dial, offset: b.offset, sent: false });
    }
    all.sort_by_key(|x| x.ts);
    // The same message from directed and band activity (or a piece of it):
    // keep one, the longest, at the time first heard.
    let mut out: Vec<LogMsg> = Vec::with_capacity(all.len());
    'next: for n in all {
        let nb = n.body();
        for o in out.iter_mut().rev() {
            if n.ts - o.ts > 120_000 {
                break;
            }
            if o.from != n.from {
                continue;
            }
            let ob = o.body();
            if ob == nb || ob.starts_with(&nb) {
                continue 'next;
            }
            if nb.starts_with(&ob) {
                let ts = o.ts;
                *o = n;
                o.ts = ts;
                continue 'next;
            }
        }
        out.push(n);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BandTextRec, DirectedRec};

    #[test]
    fn classifies() {
        assert_eq!(classify("@HB", "HEARTBEAT EM78"), Kind::Auto);
        assert_eq!(classify("K4TSTX", "SNR -22"), Kind::Auto);
        assert_eq!(classify("@AMRRON", "SNR?"), Kind::Query);
        assert_eq!(classify("W6MZT", "GRID EM92IE"), Kind::Auto);
        assert_eq!(classify("W1AW", "HOW COPY? GOOD SIGNAL HERE"), Kind::Qso);
        assert_eq!(classify("@MAGNET", "NET STARTS AT 0100Z"), Kind::Group);
        assert_eq!(classify("@MAGNET", ",EM78,1,{&%},111111111111,QUIET"), Kind::StatRep);
        assert_eq!(classify("@SITREP", "F!104 100 ST[KY]GR[EM78] all quiet #ABCD"), Kind::McForm);
        assert_eq!(classify("W1AW", "E? F!305"), Kind::Query);
        assert_eq!(classify("", "CQ CQ CQ EM78"), Kind::Auto);
        assert_eq!(classify("", "SOME PIECE OF TEXT"), Kind::Other);
        assert_eq!(classify("K5ZZZX", "NO"), Kind::Auto); // reply to QUERY MSGS
    }

    #[test]
    fn splits_lines() {
        assert_eq!(split("W0ABCX", "W0ABCX: K4TSTX SNR -22 ♢"), ("W0ABCX".into(), "K4TSTX".into(), "SNR -22".into()));
        assert_eq!(split("W0ABCX", "W0ABCX: @AMRRON"), ("W0ABCX".into(), "@AMRRON".into(), String::new()));
        assert_eq!(split("K4RELY", "MORE TEXT HERE"), ("K4RELY".into(), String::new(), "MORE TEXT HERE".into()));
    }

    #[test]
    fn same_message_listed_once() {
        let mut m = Model::in_memory();
        m.directed.push(DirectedRec {
            from: "W0ABCX".into(),
            to: "K4TSTX".into(),
            text: "W0ABCX: K4TSTX SNR -22 ♢".into(),
            cmd: "SNR".into(),
            rsnr: Some(-22),
            snr: -10.0,
            dial: 7_078_000.0,
            offset: 1500.0,
            ts: 10_000,
        });
        let band = |call: &str, text: &str, ts: i64| BandTextRec { call: call.into(), text: text.into(), snr: -10.0, dial: 7_078_000.0, offset: 1500.0, ts };
        m.band_text.push(band("W0ABCX", "W0ABCX: K4TSTX SNR -22", 9_000));
        m.band_text.push(band("K4RELY", "K4RELY:", 9_500));
        m.band_text.push(band("N1ABC", "N1ABC: W1AW HELLO", 20_000));
        m.band_text.push(band("N1ABC", "N1ABC: W1AW HELLO THERE BOB", 40_000));
        let log = build(&m, 0);
        assert_eq!(log.len(), 2, "{log:#?}");
        assert_eq!(log[0].from, "W0ABCX");
        assert_eq!(log[0].ts, 9_000);
        assert_eq!(log[1].text, "HELLO THERE BOB");
        assert_eq!(log[1].ts, 20_000);
        assert_eq!(log[1].kind, Kind::Qso);
    }
}
