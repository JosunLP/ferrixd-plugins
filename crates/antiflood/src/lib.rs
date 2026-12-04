//! **10-antiflood** — bremst Nachrichtenfluten in Kanälen.
//!
//! Zwei Regeln, je Nick über alle Kanäle hinweg (Flut über mehrere Kanäle ist
//! auch Flut):
//!
//!   • Rate: mehr als `max_messages` Nachrichten in `window_secs` Sekunden.
//!   • Wiederholung: derselbe Text zum `repeat_limit`-ten Mal in Folge
//!     innerhalb von `repeat_window_secs`.
//!
//! Eine geblockte Nachricht wird nicht zugestellt und landet nicht in der
//! Historie; der Absender bekommt einen Hinweis. Wer weitermacht, sammelt
//! Verwarnungen (höchstens eine je 5 s); bei `strikes_to_kick` Verwarnungen
//! in `strike_window_secs` folgt ein Kick aus dem Kanal. Operatoren und Bots
//! sind ausgenommen.
//!
//! Rechte: `send_notice` (erste Verwarnung), `kick`.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use ferrix_sdk as fx;

fx::export_alloc!();

/// Einstellungen (aus `[plugins.config."10-antiflood"]`).
#[derive(Clone, Copy)]
struct Limits {
    max_messages: usize,
    window_ms: i64,
    repeat_limit: u32,
    repeat_window_ms: i64,
    strikes_to_kick: usize,
    strike_window_ms: i64,
}

impl Limits {
    fn load() -> Self {
        Self {
            max_messages: fx::config_num("max_messages", 6).clamp(2, 100) as usize,
            window_ms: fx::config_num("window_secs", 8).clamp(1, 600) * 1000,
            repeat_limit: fx::config_num("repeat_limit", 3).clamp(2, 50) as u32,
            repeat_window_ms: fx::config_num("repeat_window_secs", 60).clamp(1, 3600) * 1000,
            strikes_to_kick: fx::config_num("strikes_to_kick", 3).clamp(0, 50) as usize,
            strike_window_ms: fx::config_num("strike_window_secs", 300).clamp(10, 86_400) * 1000,
        }
    }
}

/// Mindestabstand zwischen zwei Verwarnungen — eine Flut aus 20 Zeilen in
/// einer Sekunde soll nicht sofort zum Kick führen.
const STRIKE_SPACING_MS: i64 = 5_000;

#[derive(Default)]
struct Track {
    times: VecDeque<i64>,
    last_hash: u64,
    last_text_at: i64,
    repeats: u32,
    strikes: VecDeque<i64>,
    last_seen: i64,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Allow,
    /// Blockieren; `strike` = neue Verwarnung, `kick` = jetzt rauswerfen.
    Block { rate: bool, strike: usize, kick: bool },
}

impl Track {
    fn judge(&mut self, limits: &Limits, now: i64, text: &str) -> Verdict {
        self.last_seen = now;

        // Fenster der Rate-Regel nachziehen.
        while self.times.front().is_some_and(|&t| now - t > limits.window_ms) {
            self.times.pop_front();
        }
        self.times.push_back(now);
        let rate = self.times.len() > limits.max_messages;

        // Wiederholung: Groß/Klein und Leerraum spielen keine Rolle.
        let normalized: String = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        let hash = fx::fnv64(&normalized);
        if hash == self.last_hash && now - self.last_text_at <= limits.repeat_window_ms {
            self.repeats += 1;
        } else {
            self.repeats = 1;
            self.last_hash = hash;
        }
        self.last_text_at = now;
        let repeat = self.repeats >= limits.repeat_limit;

        if !rate && !repeat {
            return Verdict::Allow;
        }

        while self.strikes.front().is_some_and(|&t| now - t > limits.strike_window_ms) {
            self.strikes.pop_front();
        }
        let new_strike = self.strikes.back().is_none_or(|&t| now - t >= STRIKE_SPACING_MS);
        if new_strike {
            self.strikes.push_back(now);
        }
        let kick = new_strike && limits.strikes_to_kick > 0 && self.strikes.len() >= limits.strikes_to_kick;
        if kick {
            self.strikes.clear();
            self.times.clear();
        }
        Verdict::Block { rate, strike: if new_strike { self.strikes.len().max(1) } else { 0 }, kick }
    }
}

thread_local! {
    static LIMITS: RefCell<Option<Limits>> = const { RefCell::new(None) };
    static TRACKS: RefCell<HashMap<String, Track>> = RefCell::new(HashMap::new());
}

fn limits() -> Limits {
    LIMITS.with_borrow_mut(|cell| *cell.get_or_insert_with(Limits::load))
}

/// Alte Einträge abräumen, damit der Speicher nicht mit jedem Besucher wächst.
fn prune(tracks: &mut HashMap<String, Track>, now: i64) {
    if tracks.len() > 500 {
        tracks.retain(|_, t| now - t.last_seen < 30 * 60_000);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_message_v2(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    let nick = fx::field(&event, "source");
    let channel = fx::field(&event, "target");
    let text = fx::field(&event, "text");
    if nick.is_empty() || !channel.starts_with(['#', '&']) {
        return 0;
    }
    // Nur lokale Nutzer bewerten; Operatoren und Bots sind ausgenommen.
    let Some(info) = fx::user_info(nick) else { return 0 };
    if fx::is_privileged(&info) {
        return 0;
    }

    let limits = limits();
    let now = fx::now_ms();
    let verdict = TRACKS.with_borrow_mut(|tracks| {
        prune(tracks, now);
        tracks.entry(fx::fold(nick)).or_default().judge(&limits, now, text)
    });

    match verdict {
        Verdict::Allow => 0,
        Verdict::Block { rate, strike, kick } => {
            fx::set_reason(if rate {
                "Langsam bitte – zu viele Nachrichten in kurzer Zeit."
            } else {
                "Bitte nicht dieselbe Nachricht wiederholen."
            });
            if kick {
                fx::kick(channel, nick, "Flood – bitte etwas langsamer");
                fx::log(fx::WARN, &format!("antiflood: {nick} aus {channel} gekickt"));
            } else if strike == 1 {
                fx::send_notice(
                    nick,
                    "Hinweis: Deine Nachrichten werden gerade blockiert (zu schnell oder wiederholt). \
                     Wer weitermacht, fliegt aus dem Kanal.",
                );
            }
            1
        }
    }
}

/// Wer geht, wird vergessen (spart Speicher, kein Nachtragen über Sitzungen).
#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_quit(ptr: i32, len: i32) -> i32 {
    if let Some(event) = fx::payload(ptr, len) {
        let nick = fx::fold(fx::field(&event, "nick"));
        TRACKS.with_borrow_mut(|tracks| tracks.remove(&nick));
    }
    0
}

/// Nickwechsel nimmt den Zähler mit — sonst wäre `/nick` ein Freifahrtschein.
#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_nick(ptr: i32, len: i32) -> i32 {
    if let Some(event) = fx::payload(ptr, len) {
        let old = fx::fold(fx::field(&event, "old"));
        let new = fx::fold(fx::field(&event, "new"));
        TRACKS.with_borrow_mut(|tracks| {
            if let Some(track) = tracks.remove(&old) {
                tracks.insert(new, track);
            }
        });
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Limits = Limits {
        max_messages: 3,
        window_ms: 5_000,
        repeat_limit: 3,
        repeat_window_ms: 60_000,
        strikes_to_kick: 3,
        strike_window_ms: 300_000,
    };

    #[test]
    fn normal_chat_passes() {
        let mut t = Track::default();
        for (i, text) in ["hi", "wie gehts", "gut", "und dir"].iter().enumerate() {
            assert_eq!(t.judge(&L, i as i64 * 2_000, text), Verdict::Allow);
        }
    }

    #[test]
    fn burst_is_blocked() {
        let mut t = Track::default();
        for i in 0..3 {
            assert_eq!(t.judge(&L, i * 100, &format!("m{i}")), Verdict::Allow);
        }
        assert_eq!(t.judge(&L, 400, "m4"), Verdict::Block { rate: true, strike: 1, kick: false });
        // Weitere Zeile direkt danach: geblockt, aber keine zweite Verwarnung.
        assert_eq!(t.judge(&L, 500, "m5"), Verdict::Block { rate: true, strike: 0, kick: false });
    }

    #[test]
    fn repeats_are_blocked_case_insensitive() {
        let mut t = Track::default();
        assert_eq!(t.judge(&L, 0, "Kauft Gold"), Verdict::Allow);
        assert_eq!(t.judge(&L, 10_000, "kauft   gold"), Verdict::Allow);
        assert!(matches!(t.judge(&L, 20_000, "KAUFT GOLD"), Verdict::Block { rate: false, .. }));
    }

    #[test]
    fn persistent_flooder_is_kicked() {
        let mut t = Track::default();
        let mut kicked = false;
        let mut now = 0;
        for i in 0..200 {
            now += 500;
            if let Verdict::Block { kick: true, .. } = t.judge(&L, now, &format!("x{i}")) {
                kicked = true;
                break;
            }
        }
        assert!(kicked);
        // drei Verwarnungen mit je ≥5 s Abstand → frühestens nach ~10 s
        assert!(now >= 10_000, "zu früh gekickt: {now}");
    }
}
