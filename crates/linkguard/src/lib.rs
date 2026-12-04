//! **20-linkguard** — Links nur für angemeldete Konten.
//!
//! Spam-Bots kommen fast immer ohne Konto und mit einem Link. Dieses Plugin
//! blockiert Kanal-Nachrichten mit Links von Nutzern *ohne* Konto; Domains
//! aus `allow_domains` (samt Subdomains) sind immer erlaubt. Operatoren und
//! Bots sind ausgenommen, ebenso Nutzer anderer Server im Netz (über die
//! weiß dieser Server zu wenig — fail-open).
//!
//! Einstellungen: `allow_domains` (Komma-Liste), `channels` (leer = alle).
//! Rechte: keine (blockt nur, mit Begründung).

use ferrix_sdk as fx;

fx::export_alloc!();

/// Alle Hostnamen, auf die die Nachricht verlinkt.
fn link_hosts(text: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| "<>()[]{}\"'.,;:!?".contains(c)).to_ascii_lowercase();
        let rest = if let Some(i) = token.find("://") {
            let scheme = &token[..i];
            if !matches!(scheme, "http" | "https" | "ftp" | "irc" | "ircs") {
                continue;
            }
            &token[i + 3..]
        } else if token.starts_with("www.") || token.starts_with("discord.gg/") || token.starts_with("t.me/") {
            token.as_str()
        } else {
            continue;
        };
        // Host = bis zum ersten / ? # ; Benutzerinfo und Port ab.
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or("");
        let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
        if !host.is_empty() {
            hosts.push(host.to_owned());
        }
    }
    hosts
}

fn allowed(host: &str, allow: &[String]) -> bool {
    allow.iter().any(|domain| host == domain || host.ends_with(&format!(".{domain}")))
}

#[unsafe(no_mangle)]
pub extern "C" fn ferrix_on_message_v2(ptr: i32, len: i32) -> i32 {
    let Some(event) = fx::payload(ptr, len) else { return 0 };
    let channel = fx::field(&event, "target");
    let text = fx::field(&event, "text");

    let channels = fx::config_list("channels", "");
    if !channels.is_empty() && !channels.contains(&fx::fold(channel)) {
        return 0;
    }
    let allow = fx::config_list("allow_domains", "flausch-code.de");
    let blocked = link_hosts(text).into_iter().any(|host| !allowed(&host, &allow));
    if !blocked {
        return 0;
    }

    let nick = fx::field(&event, "source");
    let Some(info) = fx::user_info(nick) else { return 0 };
    if fx::is_privileged(&info) || fx::account_of(&info).is_some() {
        return 0;
    }
    fx::set_reason(
        "Links bitte nur mit Konto: /REGISTER <konto> * <passwort>, dann per SASL anmelden \
         (im Web-Client: Konto anlegen).",
    );
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_hosts() {
        assert_eq!(link_hosts("schau https://Example.com/x?y=1"), vec!["example.com"]);
        assert_eq!(link_hosts("(www.spam.net)"), vec!["www.spam.net"]);
        assert_eq!(link_hosts("join discord.gg/abc"), vec!["discord.gg"]);
        assert_eq!(link_hosts("http://user@evil.org:8080/"), vec!["evil.org"]);
        assert!(link_hosts("c++ ist toll, 1.5 ist eine Zahl, mailto:x").is_empty());
    }

    #[test]
    fn allow_list_matches_subdomains_only() {
        let allow = vec!["flausch-code.de".to_owned()];
        assert!(allowed("flausch-code.de", &allow));
        assert!(allowed("irc.flausch-code.de", &allow));
        assert!(!allowed("evilflausch-code.de", &allow));
        assert!(!allowed("flausch-code.de.evil.org", &allow));
    }
}
