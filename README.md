# FlauschCode-Plugins für ferrixd (WASM, ABI 4)

| Datei | Zweck | Rechte | Einstellungen (`[plugins.config."<datei>"]`) |
|---|---|---|---|
| `10-antiflood` | blockt Fluten (Rate) und Wiederholungen, warnt einmal, kickt Dauertäter. Opers/Bots ausgenommen | `send_notice`, `kick` | `max_messages`, `window_secs`, `repeat_limit`, `repeat_window_secs`, `strikes_to_kick` (0 = nie kicken), `strike_window_secs` |
| `20-linkguard` | Links nur mit Konto; erlaubte Domains samt Subdomains | – | `allow_domains`, `channels` (leer = alle) |
| `30-greeter` | NOTICE beim ersten Betreten (je Konto, sonst je Nick; nur Prüfsummen gespeichert) | `send_notice` | `channels`, `message` (`{nick}`, `{channel}`) |
| `40-karma` | `nick++`/`nick--` (nur für Anwesende, kein Eigenlob, Cooldown), `!karma [nick\|top]` | `send_message` | `cooldown_secs` |
| `50-seen` | `!seen nick` — nur Zeit, Art, Kanal; +s/+p und `hide_channels` werden verschwiegen | `send_message` | `hide_channels` |
| `60-chanbot` | Bot (`[plugins.bots."60-chanbot"]`) hält die Standardkanäle offen (leere Kanäle räumt ferrixd sonst ab) und kommt zurück, wenn er fehlt; `+o` für Konten aus `op_accounts`; `+I`-Masken nach jedem Neustart; **Schutz:** Topic, `+o` und Kanalmodi nur für `trusted_accounts`/Opers/Bots (damit auch kein `RENAME`), leere Kanäle legt der Bot an statt des ersten Nutzers | `bot`, `mode` | `nick`, `channels`, `op_accounts`, `invex` (`"#ops ~a:konto maske; #x maske"`), `check_secs`, `protect` (leer = `channels`), `trusted_accounts` |

`karma` und `seen` antworten im nächsten Timer-Takt (`[plugins] tick_secs = 1`):
ferrixd führt Plugin-Aktionen vor der Zustellung der auslösenden Nachricht
aus, eine sofortige Antwort stünde sonst über der Frage.

## Bauen und ausrollen

```bash
./build.sh                 # Tests + Release-Build im rust:1.95-Container → ../plugins/*.wasm + Manifest (SHA-256 gepinnt)
docker restart ferrixd     # Plugins laden nur beim Start (vorher: ferrixd ctl clients)
docker exec ferrixd ferrixd ctl plugins    # Aufrufe, Blocks, Abstürze (traps) je Plugin
```

Rechte entziehen ohne Neustart: Zeile in `[plugins.grants]` löschen + REHASH,
oder `ferrixd ctl plugin revoke <plugin> <recht>`.
Plugin abschalten: `.wasm` + `.plugin.toml` aus `/opt/ferrixd/plugins` nehmen, Neustart.

Zustand (KV, Base64 je Zeile): `/var/lib/ferrixd/plugin-state/<plugin>.kv`
im Volume — nur bei gestopptem ferrixd bearbeiten (Plugins halten ihn auch im Speicher).

`crates/sdk`: gemeinsame Hüllen (fester `alloc`-Puffer — der Host gibt nie frei —,
Host-Aufrufe, Platzhalter für native Tests, verzögerte Antworten).
