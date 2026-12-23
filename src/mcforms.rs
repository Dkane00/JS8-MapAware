//! MCForms: JS8Spotter / SitRepNet "micro forms" (`F!104 …`).
//!
//! A form file never goes on the air. It lists the form's questions, each
//! with one-character answer codes, and its typed fields:
//!
//! ```text
//! @SITREP Basic Check-in|F!104
//! ! Section title
//! ? Current status
//! @1 *All operations normal - Green      (* = the default answer)
//! @2 Degraded - Yellow
//! [GR] Maidenhead Grid Square:
//! ```
//!
//! On the air only the answers go: `F!104 100 GR[EM78]ST[KY] comment #LBKA`
//! — one character per question in order, typed fields as `XX[value]`, an
//! optional comment, and `#MDHm`, when the form was filled in (month A–L,
//! day A–Z then 0–4, hour A–X, minute in 2-minute steps A–Z then 0–3).
//! That time is the **sender's own clock time, not UTC**: on real traffic
//! a form heard at 18:53 UTC from Georgia carried `#LCN0` = 13:52.
//!
//! The built-in forms are the ones JS8Map Spotter 1.76 ships (JS8Spotter
//! forms by KF7MIX, SitRepNet forms by KN4AM and others); a `.txt` file in
//! the user's forms folder adds a form or replaces a built-in one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const BUILT_IN: &[&str] = &[
    include_str!("../assets/forms/MCF100.txt"),
    include_str!("../assets/forms/MCF101.txt"),
    include_str!("../assets/forms/MCF102.txt"),
    include_str!("../assets/forms/MCF103.txt"),
    include_str!("../assets/forms/MCF104.txt"),
    include_str!("../assets/forms/MCF105.txt"),
    include_str!("../assets/forms/MCF106.txt"),
    include_str!("../assets/forms/MCF107.txt"),
    include_str!("../assets/forms/MCF108.txt"),
    include_str!("../assets/forms/MCF109.txt"),
    include_str!("../assets/forms/MCF300.txt"),
    include_str!("../assets/forms/MCF301.txt"),
    include_str!("../assets/forms/MCF302.txt"),
    include_str!("../assets/forms/MCF303.txt"),
    include_str!("../assets/forms/MCF304.txt"),
    include_str!("../assets/forms/MCF305.txt"),
    include_str!("../assets/forms/MCF306.txt"),
    include_str!("../assets/forms/MCF307.txt"),
    include_str!("../assets/forms/MCF308.txt"),
    include_str!("../assets/forms/MCF309.txt"),
    include_str!("../assets/forms/MCF500.txt"),
    include_str!("../assets/forms/MCF504.txt"),
    include_str!("../assets/forms/MCF505.txt"),
    include_str!("../assets/forms/MCF506.txt"),
    include_str!("../assets/forms/MCF700.txt"),
    include_str!("../assets/forms/MCF701.txt"),
    include_str!("../assets/forms/MCF701A.txt"),
    include_str!("../assets/forms/MCF701B.txt"),
    include_str!("../assets/forms/MCF701C.txt"),
    include_str!("../assets/forms/MCF702.txt"),
    include_str!("../assets/forms/MCF702A.txt"),
    include_str!("../assets/forms/MCF703.txt"),
    include_str!("../assets/forms/MCF704.txt"),
    include_str!("../assets/forms/MCFT01.txt"),
];

/// One line of a form.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Section(String),
    Question { text: String, options: Vec<(char, String)> },
    Field { code: String, label: String },
}

#[derive(Debug, Clone)]
pub struct Form {
    /// "F!104"
    pub id: String,
    pub title: String,
    pub items: Vec<Item>,
}

impl Form {
    pub fn parse(text: &str) -> Option<Form> {
        let mut lines = text.lines();
        let first = lines.next()?.trim_start_matches('\u{feff}').trim();
        let (title, id) = first.rsplit_once('|')?;
        let id = id.trim().to_ascii_uppercase();
        if !id.starts_with("F!") {
            return None;
        }
        let mut items = Vec::new();
        for line in lines {
            let l = line.trim_end();
            if let Some(q) = l.strip_prefix('?') {
                items.push(Item::Question { text: q.trim().to_string(), options: Vec::new() });
            } else if let Some(o) = l.strip_prefix('@') {
                let mut ch = o.chars();
                if let (Some(code), Some(Item::Question { options, .. })) = (ch.next(), items.last_mut()) {
                    let ans = ch.as_str().trim().trim_start_matches('*').trim().to_string();
                    options.push((code.to_ascii_uppercase(), ans));
                }
            } else if let Some(f) = l.strip_prefix('[') {
                if let Some((code, label)) = f.split_once(']') {
                    items.push(Item::Field { code: code.trim().to_ascii_uppercase(), label: label.trim().trim_end_matches(':').trim().to_string() });
                }
            } else if l.starts_with('!') {
                let t = l.trim_start_matches('!').trim();
                if !t.is_empty() {
                    items.push(Item::Section(t.to_string()));
                }
            }
        }
        Some(Form { id, title: title.trim().to_string(), items })
    }

    pub fn questions(&self) -> usize {
        self.items.iter().filter(|i| matches!(i, Item::Question { .. })).count()
    }
}

/// All forms known, by id ("F!104").
pub struct Catalog {
    pub forms: HashMap<String, Form>,
    /// Where the user's own form files go.
    pub folder: PathBuf,
}

impl Catalog {
    /// The built-in forms, then any `.txt` files in `folder` (which win).
    pub fn load(folder: &Path) -> Catalog {
        let mut forms = HashMap::new();
        for text in BUILT_IN {
            if let Some(f) = Form::parse(text) {
                forms.insert(f.id.clone(), f);
            }
        }
        if let Ok(rd) = std::fs::read_dir(folder) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("txt"))
                    && let Ok(t) = std::fs::read_to_string(&p)
                    && let Some(f) = Form::parse(&t)
                {
                    forms.insert(f.id.clone(), f);
                }
            }
        }
        Catalog { forms, folder: folder.to_path_buf() }
    }

    pub fn default_folder() -> PathBuf {
        dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("JS8-MapAware").join("forms")
    }

    pub fn get(&self, id: &str) -> Option<&Form> {
        self.forms.get(&id.to_ascii_uppercase())
    }
}

/// An MCForm as sent on the air.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub form_id: String,
    pub answers: String,
    pub fields: Vec<(String, String)>,
    pub comment: String,
    /// The 4-letter "#MDHm" code, if sent.
    pub datecode: String,
}

/// Find an MCForm in a message's text. Requests for a form (`E? F!305`)
/// aren't forms and give None.
pub fn parse_message(text: &str) -> Option<Message> {
    let t = text.trim_end_matches('♢').trim();
    let i = t.find("F!")?;
    let before = t[..i].trim_end();
    if before.ends_with("E?") {
        return None;
    }
    let rest = &t[i + 2..];
    let id_len = rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len());
    if id_len == 0 {
        return None;
    }
    let form_id = format!("F!{}", rest[..id_len].to_ascii_uppercase());
    let mut body = rest[id_len..].to_string();

    // Typed fields: XX[value]
    let mut fields = Vec::new();
    loop {
        let b = body.as_bytes();
        let Some(open) = (2..b.len()).find(|&k| b[k] == b'[' && b[k - 1].is_ascii_alphanumeric() && b[k - 2].is_ascii_alphanumeric()) else { break };
        let Some(close) = body[open..].find(']').map(|c| c + open) else { break };
        fields.push((body[open - 2..open].to_ascii_uppercase(), body[open + 1..close].trim().to_string()));
        body.replace_range(open - 2..=close, " ");
    }

    // Datecode at the end: #ABCD
    let mut datecode = String::new();
    let trimmed = body.trim_end();
    if let Some(h) = trimmed.rfind('#') {
        let code = &trimmed[h + 1..];
        if code.len() == 4 && code.chars().all(|c| c.is_ascii_alphanumeric()) {
            datecode = code.to_ascii_uppercase();
            body.truncate(h);
        }
    }

    let body = body.trim();
    let (answers, comment) = match body.split_once(char::is_whitespace) {
        Some((a, c)) => (a, c.trim()),
        None => (body, ""),
    };
    let (answers, comment) = if !answers.is_empty() && answers.chars().all(|c| c.is_ascii_alphanumeric()) {
        (answers.to_ascii_uppercase(), comment.to_string())
    } else {
        (String::new(), body.to_string())
    };
    Some(Message { form_id, answers, fields, comment, datecode })
}

/// When the form was filled in, from its "#MDHm" code, in the year that
/// puts it closest before `heard_ms` (a day of slack allowed, which also
/// covers the sender's time zone).
///
/// The code is the sender's local clock time and we don't know their time
/// zone, so the result is that wall-clock time stored *as if* it were UTC:
/// format it with `%Y-%m-%d %H:%M` and never compare it with real UTC times.
pub fn datecode_ms(code: &str, heard_ms: i64) -> Option<i64> {
    use chrono::{Datelike, TimeZone, Utc};
    let c: Vec<char> = code.chars().collect();
    if c.len() != 4 {
        return None;
    }
    let letter = |ch: char, max: u32| -> Option<u32> {
        let v = (ch as u32).checked_sub('A' as u32)?;
        (v < max).then_some(v)
    };
    let month = letter(c[0], 12)? + 1;
    let day = match c[1] {
        'A'..='Z' => letter(c[1], 26)? + 1,
        '0'..='4' => c[1] as u32 - '0' as u32 + 27,
        _ => return None,
    };
    let hour = letter(c[2], 24)?;
    let minute = match c[3] {
        'A'..='Z' => letter(c[3], 26)? * 2,
        '0'..='3' => (c[3] as u32 - '0' as u32 + 26) * 2,
        _ => return None,
    };
    let heard = Utc.timestamp_millis_opt(heard_ms).single()?;
    let mut best = None;
    for year in [heard.year(), heard.year() - 1] {
        if let Some(t) = Utc.with_ymd_and_hms(year, month, day, hour, minute, 0).single() {
            let ms = t.timestamp_millis();
            if ms <= heard_ms + 86_400_000 {
                best = Some(ms);
                break;
            }
        }
    }
    best
}

/// A form decoded against its form file.
pub struct Decoded {
    /// (section, question, code, answer, ok)
    pub answers: Vec<(String, String, char, String, bool)>,
    /// (code, label, value)
    pub fields: Vec<(String, String, String)>,
    pub problems: Vec<String>,
}

pub fn decode(form: &Form, msg: &Message) -> Decoded {
    let mut answers = Vec::new();
    let mut fields = Vec::new();
    let mut problems = Vec::new();
    let codes: Vec<char> = msg.answers.chars().collect();
    let mut section = String::new();
    let mut qi = 0;
    for item in &form.items {
        match item {
            Item::Section(s) => section = s.clone(),
            Item::Question { text, options } => {
                match codes.get(qi) {
                    Some(&c) => match options.iter().find(|o| o.0 == c) {
                        Some(o) => answers.push((section.clone(), text.clone(), c, o.1.clone(), true)),
                        None => answers.push((section.clone(), text.clone(), c, "not a choice on this form".into(), false)),
                    },
                    None => answers.push((section.clone(), text.clone(), '–', "not received".into(), false)),
                }
                qi += 1;
            }
            Item::Field { code, label } => {
                let v = msg.fields.iter().find(|f| &f.0 == code).map(|f| f.1.clone()).unwrap_or_default();
                fields.push((code.clone(), label.clone(), v));
            }
        }
    }
    let n = form.questions();
    if codes.len() < n {
        problems.push(format!("{} of {} answers received — the end may have been lost, or the sender has another version of the form.", codes.len(), n));
    } else if codes.len() > n {
        problems.push(format!("{} answers for {} questions — the sender may have another version of the form.", codes.len(), n));
    }
    for (code, value) in &msg.fields {
        if !fields.iter().any(|f| &f.0 == code) {
            fields.push((code.clone(), String::new(), value.clone()));
        }
    }
    Decoded { answers, fields, problems }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_forms_load() {
        let c = Catalog::load(Path::new("/nonexistent"));
        assert_eq!(c.forms.len(), BUILT_IN.len());
        let f = c.get("F!104").unwrap();
        assert_eq!(f.title, "@SITREP Basic Check-in");
        assert_eq!(f.questions(), 3);
    }

    #[test]
    fn parses_and_decodes() {
        let m = parse_message("N2TEST: @SITREP F!104 1E0 FM[F!305 ALERT]ST[nj]GR[FN20] stay safe #LLBK").unwrap();
        assert_eq!(m.form_id, "F!104");
        assert_eq!(m.answers, "1E0");
        assert_eq!(m.fields, vec![("FM".into(), "F!305 ALERT".into()), ("ST".into(), "nj".into()), ("GR".into(), "FN20".into())]);
        assert_eq!(m.comment, "stay safe");
        assert_eq!(m.datecode, "LLBK");
        let c = Catalog::load(Path::new("/nonexistent"));
        let d = decode(c.get("F!104").unwrap(), &m);
        assert!(d.answers.iter().all(|a| a.4));
        assert!(d.answers[0].3.contains("All operations normal"));
        assert!(d.problems.is_empty());
        assert!(parse_message("K1ABC: N2TEST E? F!305").is_none());
        // Answers glued to the fields, no comment.
        let m = parse_message("W1AW: @SITREP F!104 100ST[NJ]GR[FN20] #LLBK").unwrap();
        assert_eq!((m.answers.as_str(), m.comment.as_str()), ("100", ""));
    }

    #[test]
    fn datecode() {
        // L L B K = Dec 12 01:20 on the sender's clock
        let heard = chrono::DateTime::parse_from_rfc3339("2026-12-12T02:00:00Z").unwrap().timestamp_millis();
        let t = datecode_ms("LLBK", heard).unwrap();
        assert_eq!(chrono::DateTime::from_timestamp_millis(t).unwrap().format("%Y-%m-%d %H:%M").to_string(), "2026-12-12 01:20");
        // Real traffic: heard 18:53:57 UTC from Georgia (UTC-5), code = 13:52 local
        let heard = chrono::DateTime::parse_from_rfc3339("2026-12-03T18:53:57Z").unwrap().timestamp_millis();
        let t = datecode_ms("LCN0", heard).unwrap();
        assert_eq!(chrono::DateTime::from_timestamp_millis(t).unwrap().format("%Y-%m-%d %H:%M").to_string(), "2026-12-03 13:52");
        // A sender ahead of UTC (e.g. UTC+10) can look up to a day "later" than heard
        let heard = chrono::DateTime::parse_from_rfc3339("2026-12-03T20:00:00Z").unwrap().timestamp_millis();
        let t = datecode_ms("LDFA", heard).unwrap(); // Dec 4 05:00 on their clock
        assert_eq!(chrono::DateTime::from_timestamp_millis(t).unwrap().format("%Y-%m-%d").to_string(), "2026-12-04");
        // A December form heard in January belongs to last year.
        let jan = chrono::DateTime::parse_from_rfc3339("2027-01-02T00:00:00Z").unwrap().timestamp_millis();
        assert!(chrono::DateTime::from_timestamp_millis(datecode_ms("LLBK", jan).unwrap()).unwrap().format("%Y").to_string() == "2026");
    }
}
