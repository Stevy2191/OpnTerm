#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The web client's browser tests, end to end: for each test, a fresh server
# (debug build) serving the web bundle, seeded with an admin and a workspace
# whose hosts are the SSH and Telnet fixtures, then a headless Chromium
# driving the page (tests/web/cdp.py).
#
#   tests/web/run.sh [--web <bundle dir>] [test ...]     e.g. w3_terminals
#
# Needs the fixtures running
# (docker compose -f tests/fixtures/compose.yml up -d --build --wait),
# Chromium or Chrome, python3, curl and ssh-keyscan. Without --web it builds
# the bundle with apps/opnterm-web/build.sh. Screenshots go to $OPNTERM_OUT
# (default: a new temporary folder).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/opnterm-web-e2e.XXXXXX")"
WEB=""
if [ "${1:-}" = "--web" ]; then
  WEB="$2"
  shift 2
fi
TESTS=("$@")
if [ ${#TESTS[@]} -eq 0 ]; then
  TESTS=(w2_vault w3_terminals w4_editing w5_files w6_panes w7_phone w7_passkey w8_setup w9_signin_animation w10_admin w11_window w12_dialogs w13_tabs w14_skins w15_import w16_backup w16_hub_move w17_dead_ends w18_discovery w19_topology w20_remember w21_metrics w22_installer_admin w23_signin_passkey w24_quick_connect w25_palette w26_clipboard w27_account_unlock w28_services w29_docker w30_scripts w31_runs w32_destinations w33_history w34_notifications w35_approvals w36_files_server w37_phone_workspaces w38_history w39_host_sections w40_credentials w41_settings_page w42_jobs w43_go_back w44_editor w45_refresh w46_sizes w47_save_login w48_save_config w49_shared_snippets w50_file_editor w51_sharing w52_powershell)
fi
export OPNTERM_OUT="${OPNTERM_OUT:-$WORK/out}"
mkdir -p "$OPNTERM_OUT"

cd "$ROOT"
if [ -z "$WEB" ]; then
  WEB="$WORK/web"
  apps/opnterm-web/build.sh "$WEB"
fi
cargo build -p opnterm-server --bin opnterm-server --example web_e2e_seed
# A pretend switch for the Discovery tab's map (w19_topology).
cargo build -p opnterm-scan --example fake_snmp_agent --features agent
export OPNTERM_SNMP_AGENT="$ROOT/target/debug/examples/fake_snmp_agent"
export OPNTERM_WALKS="$ROOT/crates/opnterm-scan/tests/walks"
SERVER="$ROOT/target/debug/opnterm-server"
SEED="$ROOT/target/debug/examples/web_e2e_seed"
KEY="$ROOT/tests/fixtures/keys/id_ed25519"
export OPNTERM_KEY="$KEY"
# The SSH fixture's host key, as the browser should show it.
OPNTERM_FP="$(ssh-keyscan -p 2222 -t ed25519 127.0.0.1 2>/dev/null | ssh-keygen -lf - | awk '{print $2}')"
export OPNTERM_FP

free_port() {
  python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}

pid=""
cleanup() {
  if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
}
trap cleanup EXIT

failed=()
for t in "${TESTS[@]}"; do
  echo "=== $t"
  data="$WORK/$t"
  mkdir -p "$data"
  port="$(free_port)"
  # WebAuthn and the clipboard need a secure origin, and localhost is one; an IP
  # address is not.
  host=127.0.0.1
  if [ "$t" = w7_passkey ] || [ "$t" = w23_signin_passkey ] || [ "$t" = w26_clipboard ] || [ "$t" = w27_account_unlock ]; then host=localhost; fi
  url="http://$host:$port"
  secret="$(head -c 32 /dev/urandom | base64 | tr -d '\n' | tr '+/' '-_' | tr -d '=')"
  sessions_key="$(head -c 32 /dev/urandom | base64 | tr -d '\n')"
  OPNTERM_SESSIONS_KEY="$sessions_key" OPNTERM_DATA="$data" OPNTERM_PORT="$port" OPNTERM_SECRET_KEY="$secret" OPNTERM_PUBLIC_URL="$url" \
    OPNTERM_WEB_DIR="$WEB" OPNTERM_RELAY_ALLOW=127.0.0.1/32 "$SERVER" >"$data/server.log" 2>&1 &
  pid=$!
  up=""
  for _ in $(seq 100); do
    if curl -fs "http://127.0.0.1:$port/healthz" >/dev/null; then up=1; break; fi
    sleep 0.2
  done
  if [ -z "$up" ]; then
    echo "the server did not start:" >&2
    cat "$data/server.log" >&2
    exit 2
  fi
  token="$(sed -n 's/^setup link: .*#setup=//p' "$data/server.log")"
  # w8_setup creates the first account on the page itself.
  if [ "$t" = w8_setup ]; then
    export OPNTERM_SETUP_TOKEN="$token"
  elif [ "$t" = w22_installer_admin ]; then
    # The installer's admin account instead of the setup link.
    OPNTERM_TEMP_PASSWORD="$(OPNTERM_DATA="$data" OPNTERM_SECRET_KEY="$secret" "$SERVER" create-admin --username Admin --email admin@example.com |
      sed -n 's/^temporary password: //p')"
    export OPNTERM_TEMP_PASSWORD
  elif [ "$t" = w17_dead_ends ] || [ "$t" = w21_metrics ] || [ "$t" = w36_files_server ]; then
    # Tunnels and monitoring need server sessions, off in the other tests.
    OPNTERM_SEED_SERVER_SESSIONS=1 "$SEED" "http://127.0.0.1:$port" "$token" "$KEY"
  elif [ "$t" = w51_sharing ]; then
    # Two people: a shared host runs on the server only (#131).
    OPNTERM_SEED_SERVER_SESSIONS=1 OPNTERM_SEED_FRIEND=1 "$SEED" "http://127.0.0.1:$port" "$token" "$KEY"
  elif [ "$t" = w52_powershell ]; then
    # Also a host of a type that only a newer version knows.
    OPNTERM_SEED_NEWER=1 "$SEED" "http://127.0.0.1:$port" "$token" "$KEY"
  elif [ "$t" = w16_hub_move ]; then
    # The other tests' account has handed its workspaces over already.
    OPNTERM_SEED_UNMOVED=1 "$SEED" "http://127.0.0.1:$port" "$token" "$KEY"
  else
    "$SEED" "http://127.0.0.1:$port" "$token" "$KEY"
  fi
  # OPNTERM_DATA: the server's folder (w21_metrics seeds its database).
  if OPNTERM_URL="$url" OPNTERM_DATA="$data" python3 "$HERE/$t.py"; then
    echo "=== $t passed"
  else
    echo "=== $t FAILED (server log: $data/server.log)"
    failed+=("$t")
  fi
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  pid=""
done

echo "screenshots: $OPNTERM_OUT"
if [ ${#failed[@]} -gt 0 ]; then
  echo "failed: ${failed[*]}" >&2
  exit 1
fi
echo "all passed"
