#!/usr/bin/env bash
# Baut die FlauschCode-Plugins für ferrixd (ABI 4) im Rust-Container,
# testet sie nativ und legt sie samt Manifest nach /opt/ferrixd/plugins.
# Danach: docker restart ferrixd (Plugins laden nur beim Start).
set -euo pipefail
cd "$(dirname "$0")"
OUT=${OUT:-/opt/ferrixd/plugins}   # Ziel per OUT=... überschreibbar
RUST_IMAGE=rust:1.95-slim

# Dateiname (= Plugin-Name in [plugins.grants]) | Crate | Rechte | Beschreibung
PLUGINS=(
  "10-antiflood|antiflood|send_notice,kick|Bremst Nachrichtenfluten und Wiederholungen, kickt Dauertäter"
  "20-linkguard|linkguard||Links nur für angemeldete Konten (Domain-Ausnahmen)"
  "30-greeter|greeter|send_notice|Begrüßt Neulinge beim ersten Betreten"
  "40-karma|karma|send_message|nick++ / nick-- / !karma"
  "50-seen|seen|send_message|!seen nick – nur Zeit, Art und Kanal, nie Text"
  "60-chanbot|chanbot|bot,mode|Hält die Standardkanäle per Bot offen, Ops nach Konto, +I-Masken"
)

docker run --rm -v "$PWD":/src -w /src -e CARGO_HOME=/src/.cargo-home "$RUST_IMAGE" sh -ec '
  rustup target add wasm32-unknown-unknown >/dev/null 2>&1
  cargo test --quiet --workspace
  cargo build --release --quiet --target wasm32-unknown-unknown --workspace
'

mkdir -p "$OUT"
for entry in "${PLUGINS[@]}"; do
  IFS='|' read -r name crate caps desc <<<"$entry"
  wasm="target/wasm32-unknown-unknown/release/${crate}.wasm"
  install -m 0644 "$wasm" "$OUT/$name.wasm"
  sum=$(sha256sum "$OUT/$name.wasm" | cut -d' ' -f1)
  capslist=$(echo "$caps" | awk -F, '{for(i=1;i<=NF;i++) printf "%s\"%s\"", (i>1?", ":""), $i}')
  cat > "$OUT/$name.plugin.toml" <<TOML
name = "$name"
version = "$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
abi = 4
description = "$desc"
capabilities = [$capslist]
sha256 = "$sum"
TOML
  chmod 0644 "$OUT/$name.plugin.toml"
  printf '%-14s %6s Bytes  %s\n' "$name" "$(stat -c %s "$OUT/$name.wasm")" "${caps:-–}"
done
