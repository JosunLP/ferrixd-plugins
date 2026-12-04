//! **50-seen** — `!seen <nick>`: wann war jemand zuletzt da?
//!
//! Gemerkt wird je Nick nur **Zeitpunkt, Art und Kanal** — nie Nachrichtentext.
//! Kanäle mit +s/+p und die aus `hide_channels` werden in Antworten nicht
//! genannt („in einem privaten Kanal"). Gespeichert werden höchstens
//! `MAX_ENTRIES` Nicks (die am längsten stillen fallen heraus); Schreibzugriffe
//! für reine Nachrichten höchstens einmal pro Minute und Nick.
//!
//! Rechte: `send_message`.

use std::cell::RefCell;
use std::collections::HashMap;

use ferrix_sdk as fx;

fx::export_alloc!();
fx::export_deferred_timer!();

const MAX_ENTRIES: usize = 200;
const INDEX: &str = "idx";
const PERSIST_EVERY_MS: i64 = 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sighting {
    nick: String,
    at: i64,
    /// `msg`, `join`, `part`, `quit`, `nick`
    kind: String,
    /// Kanal bzw. bei `nick` der andere Nick.
    detail: String,
}

impl Sighting {
    fn encode(&self) -> String {
        format!("{}|{}|{}|{}", self.at, self.kind, self.detail, self.nick)
    }

    fn decode(raw: &str) -> Option<Self> {
        let mut parts = raw.splitn(4, '|');
        Some(Self {
            at: parts.next()?.parse().ok()?,
            kind: parts.next()?.to_owned(),
            detail: parts.next()?.to_owned(),
            nick: parts.next()?.to_owned(),
        })
    }
}

thread_local! {
    /// Zuletzt gespeicherter Zeitpunkt je Nick (für die Schreibbremse).
    static PERSISTED: RefCell<HashMap<String, (i64, String)>> = RefCell::new(HashMap::new());
}

fn index() -> Vec<String> {
    fx::kv_get(INDEX)
        .map(|v| v.split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn record(nick: &str, kind: &str, detail: &str) {
    if nick.is_empty() {
        return;
    }
    let key = fx::fold(nick);
    let now = fx::now_ms();
    // Nachrichten nur gedrosselt schreiben; Kommen/Gehen immer.
    let skip = kind == "msg"
        && PERSISTED.with_borrow(|p| {
            p.get(&key).is_some_and(|(at, d)| now - at < PERSIST_EVERY_MS && d == detail)
        });
    if skip {
        return;
    }
    PERSISTED.with_borrow_mut(|p| {
        if p.len() > 2 * MAX_ENTRIES {
            p.clear();
        }
        p.insert(key.clone(), (now, detail.to_owned()));
    });

    let sighting = Sighting { nick: nick.to_owned(), at: now, kind: kind.to_owned(), detail: detail.to_owned() };
    // Index: zuletzt gesehen vorn.
    let mut idx = index();
    idx.retain(|k| k != &key);
    idx.insert(0, key.clone());
    while idx.len() > MAX_ENTRIES {
        if let Some(old) = idx.pop() {
            fx::kv_set(&format!("s:{old}"), "");
        }
    }
    fx::kv_set(INDEX, &idx.join(","));
    fx::kv_set(&format!("s:{key}"), &sighting.encode());
}

fn place(channel: &str) -> String {
    let hidden = fx::config_list("hide_channels", "#ops");
    if hidden.contains(&fx::fold(channel)) || fx::channel_is_secret(channel) {
        "in einem privaten Kanal".to_owned()
    } else {
        format!("in {channel}")
    }
}

fn describe(s: &Sighting, now: i64) -> String {
    let when = fx::ago(now - s.at);
    let what = match s.kind.as_str() {
        "msg" => format!("hat {} geschrieben", place(&s.detail)),
        "join" => format!("hat {} betreten", place(&s.detail).trim_start_matches("in ")),
        "part" => format!("hat {} verlassen", place(&s.detail).trim_start_matches("in ")),
        "quit" => "hat das Netz verlassen".to_owned(),
        "nick" => format!("hat den Nick zu {} gewechselt", s.detail),
        "renamed" => format!("kam als {} (vorher {})", s.nick, s.detail),
        _ => "war da".to_owned(),
    };
    format!("{} wurde zuletzt {when} gesehen: {what}.", s.nick)
}

fn answer(source: &str, query: &str) -> String {
    if fx::fold(query) == fx::fold(source) {
        return format!("{source}: Du bist hier. Ganz sicher.");
    }
    if let Some(info) = fx::user_info(query) {
        let away = info.get("away").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let nick = info.get("nick").and_then(serde_json::Value::as_str).unwrap_or(query);
        return if away { format!("{nick} ist online, aber abwesend.") } else { format!("{nick} ist gerade online.") };
    }
    match fx::kv_get(&format!("s:{}", fx::fold(query))).as_deref().and_then(Sighting::decode) {
        Some(sighting) => describe(&sighting, fx::now_ms()),
        None => format!("{query} habe ich hier noch nicht gesehen."),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_message_v2(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    let source = fx::field(&event, "source");
    let channel = fx::field(&event, "target");
    let text = fx::field(&event, "text").trim();
    if !channel.starts_with('#') {
        return 0;
    }
    if let Some(rest) = text.strip_prefix("!seen ") {
        let query = rest.split_whitespace().next().unwrap_or("");
        if fx::is_nick(query) {
            fx::defer_message(channel, &answer(source, query));
        }
    }
    record(source, "msg", channel);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_join(ptr: i32, len: i32) -> i32 {
    if let Some(e) = fx::payload(ptr, len) {
        record(fx::field(&e, "nick"), "join", fx::field(&e, "channel"));
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_part(ptr: i32, len: i32) -> i32 {
    if let Some(e) = fx::payload(ptr, len) {
        record(fx::field(&e, "nick"), "part", fx::field(&e, "channel"));
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_quit(ptr: i32, len: i32) -> i32 {
    if let Some(e) = fx::payload(ptr, len) {
        record(fx::field(&e, "nick"), "quit", "");
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_nick(ptr: i32, len: i32) -> i32 {
    if let Some(e) = fx::payload(ptr, len) {
        let (old, new) = (fx::field(&e, "old"), fx::field(&e, "new"));
        record(old, "nick", new);
        record(new, "renamed", old);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let s = Sighting { nick: "A|b".into(), at: 42, kind: "msg".into(), detail: "#tech".into() };
        assert_eq!(Sighting::decode(&s.encode()), Some(s));
    }

    #[test]
    fn text() {
        let s = Sighting { nick: "Ada".into(), at: 0, kind: "quit".into(), detail: String::new() };
        assert_eq!(describe(&s, 2 * 3_600_000), "Ada wurde zuletzt vor 2 Std. 0 Min. gesehen: hat das Netz verlassen.");
    }
}
