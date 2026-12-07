//! **60-chanbot** — hält die Standardkanäle offen und vergibt Ops.
//!
//! ferrixd räumt einen leeren Kanal ab; ein registrierter Kanal entsteht erst
//! beim nächsten JOIN wieder (mit gespeichertem Topic und Modi). Damit die
//! Standardkanäle immer da sind — in `/LIST`, mit Topic, für jeden betretbar
//! —, sitzt der Bot des Plugins (`[plugins.bots."60-chanbot"]`) dauerhaft
//! darin. Der Server lässt ihn beim Start alle Kanäle der Bot-Konfiguration
//! betreten; dieses Plugin prüft regelmäßig nach und holt ihn zurück, falls
//! er gekickt wurde oder einen Kanal verlassen hat.
//!
//! Zusätzlich:
//!   • **Ops nach Konto:** Wer mit einem Konto aus `op_accounts` einen der
//!     `channels` betritt, bekommt `+o` (einen Takt später — der Hook läuft
//!     vor dem eigentlichen JOIN). Der Gründer eines registrierten Kanals wird
//!     von ferrixd selbst geoppt und braucht hier keinen Eintrag.
//!   • **Einladungs-Ausnahmen:** `invex` setzt `+I`-Masken, sobald ein Kanal
//!     existiert — Listen gehören nicht zum gespeicherten Kanalzustand und
//!     wären nach jedem Neustart sonst weg. Format:
//!     `"#ops ~a:konto *!*@bot.example; #anderer maske"`.
//!
//!   • **Schutz** (`protect`, Standard = `channels`): Topic, Op und Kanalmodi
//!     der Standardkanäle gehören den Betreibern (`trusted_accounts`, dazu
//!     IRC-Operatoren und Bots). Andere können das Topic nicht ändern, bekommen
//!     kein `+o` — auch nicht von einem Betreiber —, und ein Op, der keiner ist,
//!     darf nur `b`/`e`/`I`/`v`/`m` setzen. Weil `RENAME` nur Ops dürfen (und es
//!     dafür keinen Hook gibt), kann damit auch niemand sonst umbenennen. Wer
//!     einen *leeren* geschützten Kanal betreten will, würde ihn neu anlegen und
//!     automatisch Op werden: dieser JOIN wird abgewiesen und der Bot legt den
//!     Kanal zuerst an (ein zweiter Versuch Sekunden später klappt).
//!
//! Einstellungen: `nick` (wie in `[plugins.bots]`), `channels`, `op_accounts`,
//! `invex`, `check_secs` (Nachprüfung, Standard 60), `protect`,
//! `trusted_accounts`.
//! Rechte: `bot`, `mode`. Braucht `[plugins] tick_secs` > 0.

use std::cell::RefCell;
use std::collections::HashSet;

use ferrix_sdk as fx;

fx::export_alloc!();

/// Höchstens so viele Aktionen je Hook-Aufruf (Host-Grenze: 4).
const ACTIONS_PER_CALL: usize = 4;
const MAX_PENDING: usize = 64;

#[derive(Default)]
struct State {
    /// (Kanal, Nick), die beim nächsten Takt `+o` bekommen.
    pending_ops: Vec<(String, String)>,
    /// Kanäle, deren `+I`-Masken in diesem Serverlauf gesetzt sind.
    invex_done: HashSet<String>,
    /// Takte seit der letzten Nachprüfung (`None` = noch nie geprüft).
    since_check: Option<i64>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// `"#ops a b; #x c"` → `[("#ops", ["a","b"]), ("#x", ["c"])]`, Kanal klein.
fn parse_invex(raw: &str) -> Vec<(String, Vec<String>)> {
    raw.split(';')
        .filter_map(|entry| {
            let mut words = entry.split_whitespace();
            let channel = words.next()?;
            if !channel.starts_with(['#', '&']) {
                return None;
            }
            let masks: Vec<String> = words.take(8).map(str::to_owned).collect();
            (!masks.is_empty()).then(|| (fx::fold(channel), masks))
        })
        .collect()
}

fn is_member(channel: &str, nick: &str) -> Option<bool> {
    let members = fx::channel_members(channel)?;
    let nick = fx::fold(nick);
    Some(members.iter().any(|m| fx::fold(m) == nick))
}

fn protected(channel: &str) -> bool {
    let list = fx::config_list("protect", "");
    let list = if list.is_empty() { fx::config_list("channels", "") } else { list };
    list.contains(&fx::fold(channel))
}

/// Betreiber: Konto in `trusted_accounts`, IRC-Operator oder Bot.
fn trusted_info(info: Option<&serde_json::Value>) -> bool {
    let Some(info) = info else { return false };
    if fx::is_privileged(info) {
        return true;
    }
    fx::account_of(info)
        .is_some_and(|a| fx::config_list("trusted_accounts", "").contains(&fx::fold(&a)))
}

fn trusted(nick: &str) -> bool {
    trusted_info(fx::user_info(nick).as_ref())
}

/// Ziele von `+o` in einem Modus-String (`"+ov-b a b c"` → `["a"]`).
/// `remove_o` = irgendwo `-o`; `others` = Flags außerhalb von `b e I v m o`.
#[derive(Debug, Default, PartialEq, Eq)]
struct ModeChange {
    op_targets: Vec<String>,
    remove_o: bool,
    others: bool,
}

fn parse_modes(raw: &str) -> ModeChange {
    let mut words = raw.split_whitespace();
    let flags = words.next().unwrap_or("");
    let mut args = words;
    let mut out = ModeChange::default();
    let mut adding = true;
    for c in flags.chars() {
        match c {
            '+' => adding = true,
            '-' => adding = false,
            'o' => {
                let target = args.next().unwrap_or("");
                if adding {
                    out.op_targets.push(target.to_owned());
                } else {
                    out.remove_o = true;
                }
            }
            'v' | 'b' | 'e' | 'I' => {
                args.next();
            }
            'm' => {}
            'k' => {
                args.next();
                out.others = true;
            }
            'l' => {
                if adding {
                    args.next();
                }
                out.others = true;
            }
            _ => out.others = true,
        }
    }
    out
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_topic(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    if !protected(fx::field(&event, "channel")) || trusted(fx::field(&event, "nick")) {
        return 0;
    }
    fx::set_reason("Das Topic der Standardkanäle pflegen die Betreiber.");
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_mode(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    if !protected(fx::field(&event, "channel")) {
        return 0;
    }
    let change = parse_modes(fx::field(&event, "modes"));
    if !trusted(fx::field(&event, "nick")) && (change.others || change.remove_o) {
        fx::set_reason("Kanalmodi und Ops der Standardkanäle verwalten die Betreiber.");
        return 1;
    }
    if change.op_targets.iter().any(|t| !trusted(t)) {
        fx::set_reason("Op gibt es in den Standardkanälen nur für Betreiber-Konten.");
        return 1;
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_join(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    let nick = fx::field(&event, "nick");
    let channel = fx::field(&event, "channel");
    let info = fx::user_info(nick);

    // Leerer geschützter Kanal: wer ihn anlegt, wird Op — das soll der Bot sein.
    if protected(channel)
        && !trusted_info(info.as_ref())
        && fx::channel_members(channel).is_none_or(|m| m.is_empty())
    {
        fx::bot_join(channel);
        fx::set_reason("Der Kanal wird gerade bereitgestellt – bitte in ein paar Sekunden erneut betreten.");
        fx::log(fx::WARN, &format!("chanbot: JOIN von {nick} in leeren Kanal {channel} abgewiesen, Bot springt ein"));
        return 1;
    }

    if !fx::config_list("channels", "").contains(&fx::fold(channel)) {
        return 0;
    }
    let Some(account) = info.as_ref().and_then(fx::account_of) else { return 0 };
    if !fx::config_list("op_accounts", "").contains(&fx::fold(&account)) {
        return 0;
    }
    STATE.with_borrow_mut(|state| {
        let item = (channel.to_owned(), nick.to_owned());
        if state.pending_ops.len() < MAX_PENDING && !state.pending_ops.contains(&item) {
            state.pending_ops.push(item);
        }
    });
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_timer(_ptr: i32, _len: i32) -> i32 {
    let mut budget = ACTIONS_PER_CALL;

    // 1. Vorgemerkte Ops — nur, wer inzwischen wirklich im Kanal ist.
    let due: Vec<(String, String)> = STATE.with_borrow_mut(|state| {
        let n = state.pending_ops.len().min(budget);
        state.pending_ops.drain(..n).collect()
    });
    for (channel, nick) in due {
        if is_member(&channel, &nick) == Some(true) && fx::set_mode(&channel, &format!("+o {nick}")) {
            budget -= 1;
            fx::log(fx::INFO, &format!("chanbot: +o {nick} in {channel}"));
        }
    }

    // 2. Nachprüfung im Abstand von `check_secs` (Takt = `tick_secs`, meist 1 s).
    let check_every = fx::config_num("check_secs", 60).clamp(5, 3600);
    let due_check = STATE.with_borrow_mut(|state| {
        let ticks = state.since_check.map_or(check_every, |t| t + 1);
        if ticks >= check_every {
            state.since_check = Some(0);
            true
        } else {
            state.since_check = Some(ticks);
            false
        }
    });
    if !due_check || budget == 0 {
        return 0;
    }

    // 2a. +I-Masken für existierende Kanäle (einmal je Serverlauf).
    for (channel, masks) in parse_invex(&fx::config_or("invex", "")) {
        if budget == 0 {
            break;
        }
        let done = STATE.with_borrow(|state| state.invex_done.contains(&channel));
        if done || fx::channel_info(&channel).is_none() {
            continue;
        }
        let flags = format!("+{}", "I".repeat(masks.len()));
        if fx::set_mode(&channel, &format!("{flags} {}", masks.join(" "))) {
            budget -= 1;
            STATE.with_borrow_mut(|state| state.invex_done.insert(channel.clone()));
            fx::log(fx::INFO, &format!("chanbot: {flags} in {channel} gesetzt"));
        }
    }

    // 2b. Bot zurück in jeden Kanal, in dem er fehlt.
    let bot = fx::config_or("nick", "");
    if bot.is_empty() {
        return 0;
    }
    for channel in fx::config_list("channels", "") {
        if budget == 0 {
            // Rest beim nächsten Takt.
            STATE.with_borrow_mut(|state| state.since_check = Some(check_every));
            break;
        }
        if is_member(&channel, &bot) != Some(true) && fx::bot_join(&channel) {
            budget -= 1;
            fx::log(fx::INFO, &format!("chanbot: Bot betritt {channel}"));
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_parsing() {
        assert_eq!(
            parse_modes("+ov-b ada bob *!*@x"),
            ModeChange { op_targets: vec!["ada".into()], remove_o: false, others: false }
        );
        assert!(parse_modes("-t").others);
        assert!(parse_modes("+l 5").others);
        assert!(parse_modes("-o ada").remove_o);
        assert_eq!(parse_modes("+bm *!*@y"), ModeChange::default());
        assert_eq!(parse_modes("+vo ada bob").op_targets, vec!["bob".to_owned()]);
    }

    #[test]
    fn invex_parsing() {
        assert_eq!(
            parse_invex("#Ops ~a:josun *!*@bot.x; ; kein-kanal a; #leer"),
            vec![("#ops".to_owned(), vec!["~a:josun".to_owned(), "*!*@bot.x".to_owned()])]
        );
        assert_eq!(parse_invex("#a 1 2 3 4 5 6 7 8 9")[0].1.len(), 8);
    }
}
