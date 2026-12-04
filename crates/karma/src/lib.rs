//! **40-karma** — `nick++` / `nick--` und `!karma`.
//!
//!   • `Ada++` / `Ada--` (auch `Ada: ++`-frei, nur direkt angehängt) zählt,
//!     wenn Ada gerade im Kanal ist — so bleibt `c++` unbehelligt.
//!   • `!karma` (eigenes), `!karma Ada`, `!karma top` (die besten 5).
//!
//! Gezählt wird je Konto, ohne Konto je Nick. Selbstlob zählt nicht, und
//! dieselbe Person kann dieselbe Person nur alle `cooldown_secs` bewerten.
//! Höchstens 3 Bewertungen pro Nachricht, höchstens 200 Einträge (danach
//! fällt der unauffälligste heraus).
//!
//! Rechte: `send_message`.

use std::cell::RefCell;
use std::collections::HashMap;

use ferrix_sdk as fx;

fx::export_alloc!();
fx::export_deferred_timer!();

const MAX_ENTRIES: usize = 200;
const INDEX: &str = "idx";

thread_local! {
    static LAST_VOTE: RefCell<HashMap<(String, String), i64>> = RefCell::new(HashMap::new());
}

/// Ein `nick++`/`nick--` aus der Nachricht.
#[derive(Debug, PartialEq, Eq)]
struct Vote {
    nick: String,
    delta: i64,
}

fn parse_votes(text: &str) -> Vec<Vote> {
    text.split_whitespace()
        .filter_map(|token| {
            let token = token.trim_end_matches([',', '.', '!', '?', ';', ':', ')']);
            let (nick, delta) = if let Some(n) = token.strip_suffix("++") {
                (n, 1)
            } else if let Some(n) = token.strip_suffix("--") {
                (n, -1)
            } else {
                return None;
            };
            let nick = nick.trim_start_matches('@');
            fx::is_nick(nick).then(|| Vote { nick: nick.to_owned(), delta })
        })
        .take(3)
        .collect()
}

/// Gespeicherte Form: `"<punkte>|<anzeigename>"`.
fn read(key: &str) -> Option<(i64, String)> {
    let raw = fx::kv_get(&format!("k:{key}"))?;
    let (score, name) = raw.split_once('|')?;
    Some((score.parse().ok()?, name.to_owned()))
}

fn index() -> Vec<String> {
    fx::kv_get(INDEX)
        .map(|v| v.split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn write(key: &str, score: i64, name: &str) {
    let mut idx = index();
    if !idx.iter().any(|k| k == key) {
        if idx.len() >= MAX_ENTRIES {
            // Den mit dem kleinsten Betrag verdrängen.
            if let Some((pos, _)) = idx
                .iter()
                .enumerate()
                .min_by_key(|(_, k)| read(k).map_or(0, |(s, _)| s.abs()))
            {
                let old = idx.remove(pos);
                fx::kv_set(&format!("k:{old}"), "");
            }
        }
        idx.push(key.to_owned());
        fx::kv_set(INDEX, &idx.join(","));
    }
    fx::kv_set(&format!("k:{key}"), &format!("{score}|{name}"));
}

/// Schlüssel und Anzeigename für einen Nick: angemeldet → Konto.
fn identity(nick: &str) -> (String, String) {
    match fx::user_info(nick).as_ref().and_then(fx::account_of) {
        Some(account) => (format!("a.{}", fx::fold(&account)), account),
        None => (format!("n.{}", fx::fold(nick)), nick.to_owned()),
    }
}

fn top() -> String {
    let mut rows: Vec<(i64, String)> = index().iter().filter_map(|k| read(k)).collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    if rows.is_empty() {
        return "Noch hat niemand Karma.".to_owned();
    }
    let list: Vec<String> = rows.iter().take(5).map(|(s, n)| format!("{n} ({s:+})")).collect();
    format!("Karma-Bestenliste: {}", list.join(", "))
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_message_v2(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    let source = fx::field(&event, "source");
    let channel = fx::field(&event, "target");
    let text = fx::field(&event, "text").trim();
    if source.is_empty() || !channel.starts_with('#') {
        return 0;
    }

    if let Some(rest) = text.strip_prefix("!karma") {
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return 0;
        }
        let arg = rest.trim();
        let reply = if arg.eq_ignore_ascii_case("top") {
            top()
        } else {
            let who = if arg.is_empty() { source } else { arg };
            if !fx::is_nick(who) {
                return 0;
            }
            let (key, name) = identity(who);
            match read(&key) {
                Some((score, stored)) => format!("{stored} hat {score:+} Karma."),
                None => format!("{name} hat noch kein Karma."),
            }
        };
        fx::defer_message(channel, &reply);
        return 0;
    }

    let votes = parse_votes(text);
    if votes.is_empty() {
        return 0;
    }
    let members: Vec<String> = fx::channel_members(channel)
        .unwrap_or_default()
        .iter()
        .map(|m| fx::fold(m.trim_start_matches(['@', '+', '%', '&', '~'])))
        .collect();
    let (giver, _) = identity(source);
    let cooldown = fx::config_num("cooldown_secs", 60).max(0) * 1000;
    let now = fx::now_ms();
    let mut replies = Vec::new();

    for vote in votes {
        if !members.contains(&fx::fold(&vote.nick)) {
            continue; // kein Mensch im Kanal → vermutlich `c++` o.ä.
        }
        let (key, name) = identity(&vote.nick);
        if key == giver {
            replies.push(format!("{source}: Eigenlob zählt nicht."));
            continue;
        }
        let pair = (giver.clone(), key.clone());
        let fresh = LAST_VOTE.with_borrow_mut(|last| {
            last.retain(|_, t| now - *t < cooldown);
            if last.contains_key(&pair) {
                false
            } else {
                last.insert(pair, now);
                true
            }
        });
        if !fresh {
            continue; // stilles Ignorieren statt Kanal-Lärm
        }
        let score = read(&key).map_or(0, |(s, _)| s) + vote.delta;
        write(&key, score, &name);
        replies.push(format!("{name} hat jetzt {score:+} Karma."));
    }
    if !replies.is_empty() {
        fx::defer_message(channel, &replies.join(" "));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn votes() {
        assert_eq!(
            parse_votes("danke Ada++ und Bob--, aber c++ nicht"),
            vec![
                Vote { nick: "Ada".into(), delta: 1 },
                Vote { nick: "Bob".into(), delta: -1 },
                Vote { nick: "c".into(), delta: 1 },
            ]
        );
        assert!(parse_votes("i++ 1++ ++").iter().all(|v| v.nick == "i"));
        assert_eq!(parse_votes("a++ b++ c++ d++").len(), 3);
    }
}
