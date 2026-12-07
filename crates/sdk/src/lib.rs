//! Gemeinsame Hilfen für die FlauschCode-Plugins (ferrixd Plugin-ABI 4).
//!
//! Jedes Plugin ruft einmal [`export_alloc!`] auf — das legt den Export
//! `alloc` an, über den ferrixd die Ereignisdaten in den Speicher schreibt.
//! Der Puffer ist **fest**: der Host gibt nie etwas frei, und pro Hook-Aufruf
//! lebt genau eine Nutzlast. Ein frischer Puffer je Aufruf würde den Speicher
//! bis `max_memory` wachsen lassen, danach wäre das Plugin stillschweigend tot.
//!
//! Alles andere sind dünne, sichere Hüllen um die Host-Funktionen.

use serde_json::Value;

/// Größe des Nutzlast-Puffers. Eine IRC-Zeile ist auf ~8,7 KiB begrenzt
/// (`max_line_bytes`), JSON-Escaping kann das höchstens versechsfachen.
pub const PAYLOAD_CAP: usize = 64 * 1024;

#[doc(hidden)]
pub static mut PAYLOAD: [u8; PAYLOAD_CAP] = [0; PAYLOAD_CAP];

/// Legt den `alloc`-Export an (in jedem Plugin genau einmal aufrufen).
#[macro_export]
macro_rules! export_alloc {
    () => {
        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(len: i32) -> i32 {
            if len < 0 || len as usize > $crate::PAYLOAD_CAP {
                // Zu groß: ein Nullzeiger lässt den Host-Schreibzugriff
                // scheitern → das Ereignis wird erlaubt (fail-open).
                return 0;
            }
            core::ptr::addr_of_mut!($crate::PAYLOAD) as i32
        }
    };
}

#[cfg(target_arch = "wasm32")]
mod host {
    #[link(wasm_import_module = "ferrix")]
    unsafe extern "C" {
        pub fn log_at(level: i32, ptr: *const u8, len: i32);
        pub fn set_reason(ptr: *const u8, len: i32);
        pub fn set_text(ptr: *const u8, len: i32);
        pub fn kv_set(kptr: *const u8, klen: i32, vptr: *const u8, vlen: i32) -> i32;
        pub fn kv_get(kptr: *const u8, klen: i32, out: *mut u8, cap: i32) -> i32;
        pub fn now_ms() -> i64;
        pub fn channel_members(cptr: *const u8, clen: i32, out: *mut u8, cap: i32) -> i32;
        pub fn user_info(nptr: *const u8, nlen: i32, out: *mut u8, cap: i32) -> i32;
        pub fn channel_info(cptr: *const u8, clen: i32, out: *mut u8, cap: i32) -> i32;
        pub fn config_get(kptr: *const u8, klen: i32, out: *mut u8, cap: i32) -> i32;
        pub fn send_notice(tptr: *const u8, tlen: i32, ptr: *const u8, len: i32) -> i32;
        pub fn send_message(tptr: *const u8, tlen: i32, ptr: *const u8, len: i32) -> i32;
        pub fn kick(cptr: *const u8, clen: i32, nptr: *const u8, nlen: i32, rptr: *const u8, rlen: i32) -> i32;
        pub fn set_mode(cptr: *const u8, clen: i32, mptr: *const u8, mlen: i32) -> i32;
        pub fn bot_join(cptr: *const u8, clen: i32) -> i32;
    }
}

/// Platzhalter für native Tests: keine Ausgaben, kein Speicher, Zeit 0.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::missing_safety_doc, unused_variables)]
mod host {
    pub unsafe fn log_at(level: i32, ptr: *const u8, len: i32) {}
    pub unsafe fn set_reason(ptr: *const u8, len: i32) {}
    pub unsafe fn set_text(ptr: *const u8, len: i32) {}
    pub unsafe fn kv_set(kptr: *const u8, klen: i32, vptr: *const u8, vlen: i32) -> i32 { 0 }
    pub unsafe fn kv_get(kptr: *const u8, klen: i32, out: *mut u8, cap: i32) -> i32 { -1 }
    pub unsafe fn now_ms() -> i64 { 0 }
    pub unsafe fn channel_members(cptr: *const u8, clen: i32, out: *mut u8, cap: i32) -> i32 { -1 }
    pub unsafe fn user_info(nptr: *const u8, nlen: i32, out: *mut u8, cap: i32) -> i32 { -1 }
    pub unsafe fn channel_info(cptr: *const u8, clen: i32, out: *mut u8, cap: i32) -> i32 { -1 }
    pub unsafe fn config_get(kptr: *const u8, klen: i32, out: *mut u8, cap: i32) -> i32 { -1 }
    pub unsafe fn send_notice(tptr: *const u8, tlen: i32, ptr: *const u8, len: i32) -> i32 { 0 }
    pub unsafe fn send_message(tptr: *const u8, tlen: i32, ptr: *const u8, len: i32) -> i32 { 0 }
    pub unsafe fn kick(cptr: *const u8, clen: i32, nptr: *const u8, nlen: i32, rptr: *const u8, rlen: i32) -> i32 { 0 }
    pub unsafe fn set_mode(cptr: *const u8, clen: i32, mptr: *const u8, mlen: i32) -> i32 { 0 }
    pub unsafe fn bot_join(cptr: *const u8, clen: i32) -> i32 { 0 }
}

// ------------------------------------------------------------------ Eingang

/// Liest die Nutzlast eines Hooks als JSON (`None` bei kaputten Daten).
pub fn payload(ptr: i32, len: i32) -> Option<Value> {
    if ptr == 0 || len <= 0 {
        return None;
    }
    // SAFETY: der Host hat genau `len` Bytes an `ptr` geschrieben — in den
    // Puffer, den `alloc` geliefert hat.
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
    serde_json::from_slice(bytes).ok()
}

/// Feld einer Nutzlast als Text ("" wenn es fehlt oder `null` ist).
pub fn field<'a>(event: &'a Value, key: &str) -> &'a str {
    event.get(key).and_then(Value::as_str).unwrap_or("")
}

// --------------------------------------------------------------- Anfragen

/// Ruft eine Host-Abfrage mit „Länge zurück, schreiben wenn es passt"-Vertrag
/// auf; vergrößert den Puffer einmal, falls nötig.
fn query(call: impl Fn(*mut u8, i32) -> i32) -> Option<String> {
    let mut buf = vec![0u8; 2048];
    let mut n = call(buf.as_mut_ptr(), buf.len() as i32);
    if n < 0 {
        return None;
    }
    if n as usize > buf.len() {
        buf = vec![0u8; n as usize];
        n = call(buf.as_mut_ptr(), buf.len() as i32);
        if n < 0 || n as usize > buf.len() {
            return None;
        }
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).ok()
}

/// Einstellung aus `[plugins.config.<plugin>]`.
pub fn config(key: &str) -> Option<String> {
    // SAFETY: Schlüssel und Ausgabepuffer leben für die Dauer des Aufrufs.
    query(|out, cap| unsafe { host::config_get(key.as_ptr(), key.len() as i32, out, cap) })
}

pub fn config_or(key: &str, default: &str) -> String {
    config(key).unwrap_or_else(|| default.to_owned())
}

/// Zahl aus der Konfiguration; ungültige Werte fallen auf den Standard zurück.
pub fn config_num(key: &str, default: i64) -> i64 {
    config(key).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// Kommagetrennte Liste aus der Konfiguration, getrimmt und klein geschrieben.
pub fn config_list(key: &str, default: &str) -> Vec<String> {
    config_or(key, default)
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn now_ms() -> i64 {
    // SAFETY: keine Argumente.
    unsafe { host::now_ms() }
}

/// Infos zu einem *lokal* verbundenen Nutzer
/// (`{"nick","user","host","account","away","oper","bot"}`).
pub fn user_info(nick: &str) -> Option<Value> {
    // SAFETY: siehe `query`.
    let raw = query(|out, cap| unsafe { host::user_info(nick.as_ptr(), nick.len() as i32, out, cap) })?;
    serde_json::from_str(&raw).ok()
}

/// Ist der Nutzer IRC-Operator oder ein Bot? Solche sind von Regeln ausgenommen.
pub fn is_privileged(info: &Value) -> bool {
    info.get("oper").and_then(Value::as_bool).unwrap_or(false)
        || info.get("bot").and_then(Value::as_bool).unwrap_or(false)
}

/// Kontoname eines Nutzers, wenn angemeldet.
pub fn account_of(info: &Value) -> Option<String> {
    info.get("account").and_then(Value::as_str).filter(|a| !a.is_empty()).map(str::to_owned)
}

/// Nicks im Kanal (lokal und entfernt, die ersten 512).
pub fn channel_members(channel: &str) -> Option<Vec<String>> {
    // SAFETY: siehe `query`.
    let raw = query(|out, cap| unsafe { host::channel_members(channel.as_ptr(), channel.len() as i32, out, cap) })?;
    serde_json::from_str(&raw).ok()
}

/// Kanal-Infos (`{"name","topic","modes",…}`).
pub fn channel_info(channel: &str) -> Option<Value> {
    // SAFETY: siehe `query`.
    let raw = query(|out, cap| unsafe { host::channel_info(channel.as_ptr(), channel.len() as i32, out, cap) })?;
    serde_json::from_str(&raw).ok()
}

/// Geheimer oder privater Kanal (+s / +p)?
pub fn channel_is_secret(channel: &str) -> bool {
    channel_info(channel)
        .and_then(|info| info.get("modes").and_then(Value::as_str).map(str::to_owned))
        .map(|modes| {
            let flags = modes.split(' ').next().unwrap_or("");
            flags.contains('s') || flags.contains('p')
        })
        .unwrap_or(false)
}

// ---------------------------------------------------------------- Speicher

/// Wert aus dem plugin-eigenen KV-Speicher (8 KiB je Wert, 64 KiB gesamt).
pub fn kv_get(key: &str) -> Option<String> {
    // SAFETY: siehe `query`.
    query(|out, cap| unsafe { host::kv_get(key.as_ptr(), key.len() as i32, out, cap) })
}

/// Schreibt (leerer Wert = löschen). `false`, wenn eine Grenze überschritten wäre.
pub fn kv_set(key: &str, value: &str) -> bool {
    // SAFETY: beide Puffer leben für die Dauer des Aufrufs.
    unsafe { host::kv_set(key.as_ptr(), key.len() as i32, value.as_ptr(), value.len() as i32) == 0 }
}

// ---------------------------------------------------------------- Ausgabe

pub const DEBUG: i32 = 0;
pub const INFO: i32 = 1;
pub const WARN: i32 = 2;

pub fn log(level: i32, text: &str) {
    // SAFETY: gültiger UTF-8-Puffer für die Dauer des Aufrufs.
    unsafe { host::log_at(level, text.as_ptr(), text.len() as i32) }
}

/// Begründung für die `FAIL`-Antwort, wenn der Hook blockiert.
pub fn set_reason(text: &str) {
    // SAFETY: wie oben.
    unsafe { host::set_reason(text.as_ptr(), text.len() as i32) }
}

/// Ersetzt den Text der aktuellen Nachricht (danach `0` zurückgeben).
pub fn set_text(text: &str) {
    // SAFETY: wie oben.
    unsafe { host::set_text(text.as_ptr(), text.len() as i32) }
}

/// Server-NOTICE (Recht `send_notice`). `true` = eingereiht.
pub fn send_notice(target: &str, text: &str) -> bool {
    // SAFETY: wie oben.
    unsafe { host::send_notice(target.as_ptr(), target.len() as i32, text.as_ptr(), text.len() as i32) == 0 }
}

/// Server-PRIVMSG (Recht `send_message`). `true` = eingereiht.
pub fn send_message(target: &str, text: &str) -> bool {
    // SAFETY: wie oben.
    unsafe { host::send_message(target.as_ptr(), target.len() as i32, text.as_ptr(), text.len() as i32) == 0 }
}

/// Wirft einen Nick aus einem Kanal (Recht `kick`). `true` = eingereiht.
pub fn kick(channel: &str, nick: &str, reason: &str) -> bool {
    // SAFETY: wie oben.
    unsafe {
        host::kick(
            channel.as_ptr(),
            channel.len() as i32,
            nick.as_ptr(),
            nick.len() as i32,
            reason.as_ptr(),
            reason.len() as i32,
        ) == 0
    }
}

/// Kanalmodus setzen, als Server (Recht `mode`), z. B. `"+o nick"` oder
/// `"+II maske1 maske2"`. `true` = eingereiht.
pub fn set_mode(channel: &str, modes: &str) -> bool {
    // SAFETY: wie oben.
    unsafe { host::set_mode(channel.as_ptr(), channel.len() as i32, modes.as_ptr(), modes.len() as i32) == 0 }
}

/// Lässt den Bot des Plugins einen Kanal betreten (Recht `bot`). `true` = eingereiht.
pub fn bot_join(channel: &str) -> bool {
    // SAFETY: wie oben.
    unsafe { host::bot_join(channel.as_ptr(), channel.len() as i32) == 0 }
}

// ------------------------------------------------------ verzögerte Antworten

thread_local! {
    static DEFERRED: core::cell::RefCell<std::collections::VecDeque<(String, String)>> =
        const { core::cell::RefCell::new(std::collections::VecDeque::new()) };
}

/// Antwort für den nächsten Timer-Takt vormerken.
///
/// ferrixd führt Plugin-Aktionen aus, *bevor* es die auslösende Nachricht
/// zustellt — eine sofortige Antwort stünde im Verlauf über der Frage. Mit
/// `[plugins] tick_secs = 1` und [`flush_deferred`] in `ferrix_on_timer`
/// kommt sie eine Sekunde später und damit in der richtigen Reihenfolge.
pub fn defer_message(target: &str, text: &str) {
    DEFERRED.with_borrow_mut(|queue| {
        if queue.len() < 32 {
            queue.push_back((target.to_owned(), text.to_owned()));
        }
    });
}

/// Verschickt vorgemerkte Antworten (höchstens 4 je Aufruf — Host-Grenze).
pub fn flush_deferred() {
    DEFERRED.with_borrow_mut(|queue| {
        for _ in 0..4 {
            let Some((target, text)) = queue.pop_front() else { break };
            send_message(&target, &text);
        }
    });
}

/// Legt den Timer-Hook an, der vorgemerkte Antworten verschickt.
#[macro_export]
macro_rules! export_deferred_timer {
    () => {
        #[unsafe(no_mangle)]
        pub extern "C" fn ferrix_on_timer(_ptr: i32, _len: i32) -> i32 {
            $crate::flush_deferred();
            0
        }
    };
}

// ----------------------------------------------------------------- Helfer

/// Nick-/Kontonamen vergleichbar machen (`casemapping = ascii` auf dem Server).
pub fn fold(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Gültiger IRC-Nick (für Befehlsargumente und `nick++`).
pub fn is_nick(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else { return false };
    let special = |c: char| "[]\\`_^{|}".contains(c);
    text.len() <= 30
        && (first.is_ascii_alphabetic() || special(first))
        && chars.all(|c| c.is_ascii_alphanumeric() || special(c) || c == '-')
}

/// FNV-1a, 64 Bit — für kompakte Merklisten (keine Kryptografie nötig).
pub fn fnv64(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// „vor 3 Std. 12 Min.", „vor 2 Tagen" …
pub fn ago(ms: i64) -> String {
    let secs = (ms / 1000).max(0);
    if secs < 60 {
        return "gerade eben".to_owned();
    }
    let (mins, hours, days) = (secs / 60, secs / 3600, secs / 86_400);
    if days >= 2 {
        format!("vor {days} Tagen")
    } else if days == 1 {
        format!("vor 1 Tag {} Std.", hours - 24)
    } else if hours >= 1 {
        format!("vor {hours} Std. {} Min.", mins % 60)
    } else {
        format!("vor {mins} Min.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nicks() {
        assert!(is_nick("Alice"));
        assert!(is_nick("[bot]_x-1"));
        assert!(!is_nick("1abc"));
        assert!(!is_nick("c++"));
        assert!(!is_nick(""));
    }

    #[test]
    fn ago_text() {
        assert_eq!(ago(5_000), "gerade eben");
        assert_eq!(ago(5 * 60_000), "vor 5 Min.");
        assert_eq!(ago(3_720_000), "vor 1 Std. 2 Min.");
        assert_eq!(ago(3 * 86_400_000), "vor 3 Tagen");
    }
}
