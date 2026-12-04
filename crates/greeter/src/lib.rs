//! **30-greeter** — begrüßt Neulinge.
//!
//! Wer zum ersten Mal einen der `channels` betritt, bekommt eine NOTICE mit
//! `message` (Platzhalter `{nick}`, `{channel}`). „Zum ersten Mal" gilt je
//! Konto, ohne Konto je Nick; gemerkt werden nur 64-Bit-Prüfsummen (FNV),
//! keine Namen — höchstens `MAX_REMEMBERED`, die ältesten fallen heraus.
//!
//! Rechte: `send_notice`.

use std::cell::RefCell;

use ferrix_sdk as fx;

fx::export_alloc!();

/// 900 × 17 Zeichen ≈ 15 KiB, verteilt auf zwei KV-Werte zu je 8 KiB.
const MAX_REMEMBERED: usize = 900;
const CHUNK: usize = 450;
const KEYS: [&str; 2] = ["seen.0", "seen.1"];

const DEFAULT_MESSAGE: &str = "Willkommen in {channel}, {nick}! Schön, dass du da bist. \
Tipp: mit einem Konto (/REGISTER <konto> * <passwort>) behältst du deinen Nick, \
siehst den Verlauf auf allen Geräten und darfst Links posten.";

thread_local! {
    /// Geladene Merkliste (älteste zuerst).
    static SEEN: RefCell<Option<Vec<u64>>> = const { RefCell::new(None) };
}

fn load() -> Vec<u64> {
    KEYS.iter()
        .filter_map(|key| fx::kv_get(key))
        .flat_map(|value| {
            value
                .split(',')
                .filter_map(|h| u64::from_str_radix(h, 16).ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn save(seen: &[u64]) {
    for (i, key) in KEYS.iter().enumerate() {
        let part: Vec<String> = seen.iter().skip(i * CHUNK).take(CHUNK).map(|h| format!("{h:x}")).collect();
        if !fx::kv_set(key, &part.join(",")) {
            fx::log(fx::WARN, "greeter: Merkliste konnte nicht gespeichert werden");
        }
    }
}

/// Merkt sich die Identität; `true`, wenn sie neu war.
fn remember(identity: &str) -> bool {
    let hash = fx::fnv64(identity);
    SEEN.with_borrow_mut(|cell| {
        let seen = cell.get_or_insert_with(load);
        if seen.contains(&hash) {
            return false;
        }
        seen.push(hash);
        if seen.len() > MAX_REMEMBERED {
            let excess = seen.len() - MAX_REMEMBERED;
            seen.drain(..excess);
        }
        save(seen);
        true
    })
}

fn render(template: &str, nick: &str, channel: &str) -> String {
    template.replace("{nick}", nick).replace("{channel}", channel)
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_join(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    let nick = fx::field(&event, "nick");
    let channel = fx::field(&event, "channel");
    if !fx::config_list("channels", "#flausch").contains(&fx::fold(channel)) {
        return 0;
    }
    // Nur lokale Menschen begrüßen.
    let Some(info) = fx::user_info(nick) else { return 0 };
    if info.get("bot").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        return 0;
    }
    let identity = match fx::account_of(&info) {
        Some(account) => format!("a:{}", fx::fold(&account)),
        None => format!("n:{}", fx::fold(nick)),
    };
    if remember(&identity) {
        let template = fx::config_or("message", DEFAULT_MESSAGE);
        fx::send_notice(nick, &render(&template, nick, channel));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders() {
        assert_eq!(render("Hallo {nick} in {channel}", "Ada", "#flausch"), "Hallo Ada in #flausch");
    }

    #[test]
    fn remembers_once() {
        assert!(remember("n:ada"));
        assert!(!remember("n:ada"));
        assert!(remember("a:ada"));
    }
}
