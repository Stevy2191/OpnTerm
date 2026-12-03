#!/usr/bin/env bats
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Tests for deploy/install.sh. Run from the repository root:
#   bats deploy/tests/install.bats
# Docker, ss, curl and sudo are replaced by stubs on PATH; nothing here needs
# a Docker daemon (the CI job server-docker runs the real thing).

setup() {
    REPO=$(cd "$BATS_TEST_DIRNAME/../.." && pwd)
    STUBS=$BATS_TEST_TMPDIR/stubs
    mkdir -p "$STUBS"
    export STUB_LOG=$BATS_TEST_TMPDIR/calls.log
    : >"$STUB_LOG"
    # Default stubs: nothing listens, no containers.
    stub ss ''
    stub docker 'exit 0'
    stub lsof 'exit 1'
    stub netstat 'exit 1'
    ORIG_PATH=$PATH
    PATH=$STUBS:$PATH
    OPNTERM_INSTALL_SOURCE_ONLY=1 source "$REPO/deploy/install.sh"
}

teardown() {
    PATH=$ORIG_PATH
}

# stub NAME BODY: an executable NAME on PATH running BODY (bash) with the args.
stub() {
    printf '#!/usr/bin/env bash\necho "%s $*" >>"$STUB_LOG"\n%s\n' "$1" "$2" >"$STUBS/$1"
    chmod +x "$STUBS/$1"
}

# A fake `ss` listing these ports (ss -ltn) and owner processes (ss -ltnp).
fake_ss() {
    local body='cat <<OUT
State  Recv-Q Send-Q Local Address:Port Peer Address:Port Process
'
    local p
    for p in "$@"; do
        body+="LISTEN 0      4096   0.0.0.0:$p         0.0.0.0:*     users:((\"web$p\",pid=4$p,fd=3))
"
    done
    body+='OUT'
    stub ss "$body"
}

# ------------------------------------------------------------ arg parsing

@test "parse_args reads every flag" {
    parse_args --dir /srv/opnterm --url https://term.example.net/ --port 9000 \
        --image opnterm-server:ci --no-pull --yes
    [ "$OPT_DIR" = /srv/opnterm ]
    [ "$OPT_URL" = https://term.example.net ]
    [ "$OPT_PORT" = 9000 ]
    [ "$OPT_IMAGE" = opnterm-server:ci ]
    [ "$OPT_PULL" = 0 ]
    [ "$OPT_YES" = 1 ]
}

@test "parse_args accepts --flag=value and makes the dir absolute" {
    cd "$BATS_TEST_TMPDIR"
    parse_args --dir=rel/dir --port=8741 --url=http://10.0.0.5:8740
    [ "$OPT_DIR" = "$BATS_TEST_TMPDIR/rel/dir" ]
    [ "$OPT_PORT" = 8741 ]
    [ "$OPT_URL" = http://10.0.0.5:8740 ]
    [ "$OPT_YES" = 0 ]
    [ "$OPT_PULL" = 1 ]
}

@test "parse_args rejects bad input with exit 2" {
    run parse_args --port 70000
    [ "$status" -eq 2 ]
    [[ $output == *"--port must be a number"* ]]
    run parse_args --port abc
    [ "$status" -eq 2 ]
    run parse_args --port
    [ "$status" -eq 2 ]
    [[ $output == *"--port needs a value"* ]]
    run parse_args --url ftp://x.example.net
    [ "$status" -eq 2 ]
    [[ $output == *"https:// or http://"* ]]
    run parse_args --bogus
    [ "$status" -eq 2 ]
    [[ $output == *"unknown option: --bogus"* ]]
}

@test "--help prints usage and exits 0" {
    run parse_args --help
    [ "$status" -eq 0 ]
    [[ $output == *"--port N"* && $output == *"--yes"* && $output == *"--no-pull"* ]]
}

@test "--yes without a URL on a first install is an error" {
    stub docker 'case "$1" in info) exit 0 ;; compose) exit 0 ;; *) exit 0 ;; esac'
    run main --yes --dir "$BATS_TEST_TMPDIR/inst"
    [ "$status" -eq 2 ]
    [[ $output == *"--yes needs --url"* ]]
}

# ------------------------------------------------------------ URL checks

@test "normalize_url accepts http(s) URLs and strips trailing slashes" {
    [ "$(normalize_url https://term.example.net/)" = https://term.example.net ]
    [ "$(normalize_url https://term.example.net//)" = https://term.example.net ]
    [ "$(normalize_url http://192.168.1.5:8740)" = http://192.168.1.5:8740 ]
    [ "$(normalize_url 'http://[fd00::5]:8740/')" = 'http://[fd00::5]:8740' ]
    [ "$(normalize_url https://example.net/opnterm/)" = https://example.net/opnterm ]
}

@test "normalize_url rejects anything else" {
    local bad
    for bad in "" term.example.net ftp://x.y https:// "https:///path" "https://a b" \
        "https://u@host" 'https://x/<script>' 'https://x/$HOME' "https://x/a'b" \
        "https://:8740" 'https://x/a"b' 'https://x/#frag' 'https://x/?q=1'; do
        run normalize_url "$bad"
        [ "$status" -ne 0 ] || { echo "accepted: $bad"; false; }
    done
}

# ------------------------------------------------------------ port check

@test "used_ports reads ss and ports published by containers" {
    fake_ss 22 8740
    stub docker '[ "$1" = ps ] && printf "%s\n" "0.0.0.0:9000->8740/tcp, [::]:9000->8740/tcp" "" "0.0.0.0:7000-7002->7000-7002/tcp"; exit 0'
    run used_ports
    [ "$status" -eq 0 ]
    [ "$output" = "$(printf '%s\n' 22 7000 7001 7002 8740 9000)" ]
}

@test "next_free_port skips every port in use" {
    fake_ss 8740 8741 8743
    [ "$(next_free_port 8740)" = 8742 ]
    [ "$(next_free_port 8742)" = 8744 ]
}

@test "port_in_use names the process from ss" {
    fake_ss 8740
    run port_in_use 8740
    [ "$status" -eq 0 ]
    [ "$output" = "process web8740 (pid 48740)" ]
    run port_in_use 8741
    [ "$status" -eq 1 ]
}

@test "port_in_use names the container that publishes the port" {
    stub docker '[ "$1" = ps ] || exit 0
case "$*" in
  *Names*) printf "other\t0.0.0.0:80->80/tcp\nopnterm-old\t0.0.0.0:8740->8740/tcp\n" ;;
  *) printf "0.0.0.0:80->80/tcp\n0.0.0.0:8740->8740/tcp\n" ;;
esac'
    run port_in_use 8740
    [ "$status" -eq 0 ]
    [ "$output" = "container opnterm-old" ]
}

@test "port check falls back to lsof when ss is missing" {
    rm "$STUBS/ss"
    # Hide a real ss too.
    local only=$BATS_TEST_TMPDIR/only
    mkdir -p "$only"
    local t
    for t in awk sort grep sed tr tail head seq cat env bash; do
        ln -sf "$(command -v "$t")" "$only/$t"
    done
    stub lsof 'cat <<OUT
COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME
nginx   77  root 6u IPv4 1234   0t0      TCP  *:8740 (LISTEN)
OUT'
    PATH=$STUBS:$only
    [ "$(used_ports)" = 8740 ]
    [ "$(next_free_port 8739)" = 8741 ]
    run port_in_use 8740
    [ "$output" = "process nginx (pid 77)" ]
}

@test "choose_port in --yes mode: a taken port exits 2 and suggests the next free one" {
    fake_ss 8740 8741
    OPT_YES=1
    run choose_port 8740
    [ "$status" -eq 2 ]
    [[ $output == *"Port 8740 is already in use by process web8740 (pid 48740)."* ]]
    [[ $output == *"re-run with --port 8742"* ]]
}

@test "choose_port keeps a free port, and the port our own server publishes" {
    fake_ss 8740
    OPT_YES=1
    [ "$(choose_port 8750)" = 8750 ]
    [ "$(choose_port 8740 8740)" = 8740 ]
}

# ------------------------------------------------------------ full run (stubbed docker)

# Docker stub for a whole install: daemon up, compose works, container healthy,
# logs hold a setup link.
stub_docker_ok() {
    stub docker 'case "$1" in
  info) exit 0 ;;
  inspect) echo healthy ;;
  ps) exit 0 ;;
  compose)
    case "$*" in
      *" version"*) echo "Docker Compose version v2.30.0" ;;
      *" ps "*) echo cid123 ;;
      *" logs "*) echo "opnterm  | 2026-11-30 INFO starting"; echo "setup link: https://term.example.net/setup/TOKEN123" ;;
    esac ;;
esac
exit 0'
    stub curl 'case "$*" in
  */v1/info*) echo "{\"server_version\":\"0.2.3\",\"setup_needed\":${SETUP_NEEDED:-true}}" ;;
  *) echo ok ;;
esac'
}

@test "first install writes .env (0600) and compose.yml, starts and prints the setup link" {
    stub_docker_ok
    # Data-dir ownership needs root; record instead of running it.
    as_root() { echo "as_root $*" >>"$STUB_LOG"; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --port 8740 --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"setup link: https://term.example.net/setup/TOKEN123"* ]]
    [[ $output == *"Cloudflare Tunnel or your reverse proxy: point it at http://"*":8740"* ]]
    [ "$(stat -c %a "$dir/.env")" = 600 ]
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
    grep -qx 'OPNTERM_PORT=8740' "$dir/.env"
    grep -qx 'OPNTERM_VERSION=latest' "$dir/.env"
    grep -qE '^OPNTERM_SECRET_KEY=[A-Za-z0-9+/]{43}=$' "$dir/.env"
    # A server sessions key of its own, not the secret key.
    grep -qE '^OPNTERM_SESSIONS_KEY=[A-Za-z0-9+/]{43}=$' "$dir/.env"
    [ "$(env_get "$dir/.env" OPNTERM_SESSIONS_KEY)" != "$(env_get "$dir/.env" OPNTERM_SECRET_KEY)" ]
    [[ $output == *"Keep a copy apart from your backups"* ]]
    run grep -q OPNTERM_IMAGE "$dir/.env"
    [ "$status" -eq 1 ]
    cmp "$dir/compose.yml" "$REPO/deploy/compose.yml"
    [ "$(stat -c %a "$dir/data")" = 700 ]
    grep -q "compose --project-directory $dir -f $dir/compose.yml pull opnterm-server" "$STUB_LOG"
    grep -q "compose --project-directory $dir -f $dir/compose.yml up -d" "$STUB_LOG"
    grep -q "as_root chown 10001:10001 $dir/data" "$STUB_LOG"
}

@test "re-run keeps the secret and extra settings, takes new flags, and says 'updated'" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --port 8740 --dir "$dir"
    [ "$status" -eq 0 ]
    local secret sessions
    secret=$(grep '^OPNTERM_SECRET_KEY=' "$dir/.env")
    sessions=$(grep '^OPNTERM_SESSIONS_KEY=' "$dir/.env")
    echo 'OPNTERM_TRUSTED_PROXIES=173.245.48.0/20' >>"$dir/.env"
    export SETUP_NEEDED=false
    run main --yes --dir "$dir" --image opnterm-server:ci --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"upgrading it"* ]]
    [[ $output == *"Server updated — open OpnTerm and sign in"* ]]
    [[ $output != *"setup link:"* ]]
    [ "$(grep '^OPNTERM_SECRET_KEY=' "$dir/.env")" = "$secret" ]
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
    grep -qx 'OPNTERM_IMAGE=opnterm-server:ci' "$dir/.env"
    grep -qx 'OPNTERM_TRUSTED_PROXIES=173.245.48.0/20' "$dir/.env"
    [ "$(grep -c '^OPNTERM_SECRET_KEY=' "$dir/.env")" = 1 ]
    [ "$(grep '^OPNTERM_SESSIONS_KEY=' "$dir/.env")" = "$sessions" ]
    [ "$(grep -c '^OPNTERM_SESSIONS_KEY=' "$dir/.env")" = 1 ]
    [[ $output != *"Generated a server sessions key"* ]]
    [ "$(stat -c %a "$dir/.env")" = 600 ]
}

@test "a sessions key from a file (a Docker secret) is left alone" {
    local f=$BATS_TEST_TMPDIR/env
    printf '%s\n' 'OPNTERM_SESSIONS_KEY_FILE=/run/secrets/opnterm_sessions' >"$f"
    run ensure_sessions_key "$f"
    [ "$status" -eq 0 ]
    run grep -c '^OPNTERM_SESSIONS_KEY=' "$f"
    [ "$output" = 0 ]
}

@test "missing Docker: explains where to get it and exits 1" {
    rm "$STUBS/docker"
    local only=$BATS_TEST_TMPDIR/only
    mkdir -p "$only"
    local t
    for t in cat env bash; do
        ln -sf "$(command -v "$t")" "$only/$t"
    done
    PATH=$STUBS:$only
    run check_docker
    [ "$status" -eq 1 ]
    [[ $output == *"https://docs.docker.com/engine/install/"* ]]
}

@test "the compose file in the script matches deploy/compose.yml" {
    diff <(compose_yml) "$REPO/deploy/compose.yml"
}

@test "env_get reads the last value and strips quotes" {
    local f=$BATS_TEST_TMPDIR/e
    printf '%s\n' '# c' 'OPNTERM_PORT=1' 'OPNTERM_PORT="8741"' 'OPNTERM_SECRET_KEY=ab+/cd==' >"$f"
    [ "$(env_get "$f" OPNTERM_PORT)" = 8741 ]
    [ "$(env_get "$f" OPNTERM_SECRET_KEY)" = 'ab+/cd==' ]
    [ -z "$(env_get "$f" OPNTERM_NONE)" ]
    [ -z "$(env_get "$BATS_TEST_TMPDIR/missing" OPNTERM_PORT)" ]
}

# ------------------------------------------------------------------ backups

@test "parse_args reads --backup-dir and --restore and makes them absolute" {
    cd "$BATS_TEST_TMPDIR"
    parse_args --backup-dir=/mnt/nas/opnterm --restore b.obak
    [ "$OPT_BACKUP_DIR" = /mnt/nas/opnterm ]
    [ "$OPT_RESTORE" = "$BATS_TEST_TMPDIR/b.obak" ]
    run parse_args --restore
    [ "$status" -eq 2 ]
}

@test "first install makes the backup folder; --backup-dir is kept in .env across re-runs" {
    stub_docker_ok
    as_root() { echo "as_root $*" >>"$STUB_LOG"; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    [ -d "$dir/backups" ]
    [ "$(stat -c %a "$dir/backups")" = 700 ]
    grep -q "as_root chown 10001:10001 $dir/backups" "$STUB_LOG"
    [[ $output == *"backups (to $dir/backups or a share)"* ]]
    run grep -q OPNTERM_BACKUP_DIR "$dir/.env"
    [ "$status" -eq 1 ]
    local nas=$BATS_TEST_TMPDIR/nas
    export SETUP_NEEDED=false
    run main --yes --dir "$dir" --backup-dir "$nas"
    [ "$status" -eq 0 ]
    grep -qx "OPNTERM_BACKUP_DIR=$nas" "$dir/.env"
    [ -d "$nas" ]
    run main --yes --dir "$dir"
    [ "$status" -eq 0 ]
    grep -qx "OPNTERM_BACKUP_DIR=$nas" "$dir/.env"
    [ "$(grep -c '^OPNTERM_BACKUP_DIR=' "$dir/.env")" = 1 ]
}

@test "a backup folder that can't be handed over only warns" {
    stub_docker_ok
    as_root() {
        echo "as_root $*" >>"$STUB_LOG"
        [[ $1 != chown || $3 != *nas ]]
    }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir" --backup-dir "$BATS_TEST_TMPDIR/nas"
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"uid=10001,gid=10001"* ]]
}

# as_root for the restore tests: run it (install without changing owners).
restore_as_root() {
    as_root() {
        echo "as_root $*" >>"$STUB_LOG"
        if [[ $1 == install ]]; then
            cp "${@: -2:1}" "${@: -1}"
        elif [[ $1 != chown && $1 != chmod ]]; then
            "$@"
        fi
    }
}

@test "--restore stops the server, restores, puts the backup's secret in .env and starts it" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir"
    [ "$status" -eq 0 ]
    echo 'OPNTERM_TRUSTED_PROXIES=10.0.0.0/8' >>"$dir/.env"
    restore_as_root
    # The container's restore writes the backup's secret key into data/.
    stub docker 'case "$*" in
  *" run "*) printf restoredSecretKey123 >"'"$dir"'/data/restored-secret-key"; [ -f "'"$dir"'/data/.restore-input.obak" ] || exit 9 ;;
  *" ps "*) echo cid123 ;;
  inspect*) echo healthy ;;
esac
exit 0'
    echo backup >"$BATS_TEST_TMPDIR/b.obak"
    export OPNTERM_BACKUP_KEY=AAAA
    run main --yes --dir "$dir" --restore "$BATS_TEST_TMPDIR/b.obak"
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"Restored."* ]]
    grep -qx 'OPNTERM_SECRET_KEY=restoredSecretKey123' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
    grep -qx 'OPNTERM_TRUSTED_PROXIES=10.0.0.0/8' "$dir/.env"
    [ "$(stat -c %a "$dir/.env")" = 600 ]
    [ ! -e "$dir/data/restored-secret-key" ]
    [ ! -e "$dir/data/.restore-input.obak" ]
    grep -q "compose .* stop opnterm-server" "$STUB_LOG"
    grep -q "compose .* run --rm --no-deps -e OPNTERM_BACKUP_KEY -T opnterm-server restore --force /data/.restore-input.obak" "$STUB_LOG"
    grep -q "compose .* up -d" "$STUB_LOG"
}

@test "a failed restore keeps the secret, cleans up, restarts and exits 1" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir"
    local secret
    secret=$(grep '^OPNTERM_SECRET_KEY=' "$dir/.env")
    restore_as_root
    stub docker 'case "$*" in *" run "*) exit 1 ;; esac; exit 0'
    echo backup >"$BATS_TEST_TMPDIR/b.obak"
    export OPNTERM_BACKUP_KEY=AAAA
    run main --yes --dir "$dir" --restore "$BATS_TEST_TMPDIR/b.obak"
    echo "$output"
    [ "$status" -eq 1 ]
    [[ $output == *"unchanged"* ]]
    [ "$(grep '^OPNTERM_SECRET_KEY=' "$dir/.env")" = "$secret" ]
    [ ! -e "$dir/data/.restore-input.obak" ]
    grep -q "compose .* up -d" "$STUB_LOG"
}

@test "--restore needs an existing install" {
    stub_docker_ok
    run main --yes --dir "$BATS_TEST_TMPDIR/none" --restore /tmp/x.obak
    [ "$status" -eq 1 ]
    [[ $output == *"Install it first"* ]]
}

# ------------------------------------------ reverse proxy, published tunnels

@test "parse_args reads --proxy, --domain and --publish-ports, and checks them" {
    parse_args --proxy caddy --domain term.example.net --publish-ports 21100-21109
    [ "$OPT_PROXY" = caddy ]
    [ "$OPT_DOMAIN" = term.example.net ]
    [ "$OPT_PUBLISH" = 21100-21109 ]
    run parse_args --proxy nginx
    [ "$status" -eq 2 ]
    run parse_args --domain localhost
    [ "$status" -eq 2 ]
    run parse_args --publish-ports 80-90
    [ "$status" -eq 2 ]
    run parse_args --publish-ports 21000-21200
    [ "$status" -eq 2 ]
    parse_args --publish-ports none
    [ "$OPT_PUBLISH" = none ]
}

@test "port ranges: valid and overlapping" {
    valid_range 21100-21109
    valid_range 30000
    ! valid_range 21109-21100
    ! valid_range 1000-1010
    ! valid_range 21100-21200
    ranges_overlap 20000-20999 20999-21005
    ranges_overlap 8740 8700-8800
    ! ranges_overlap 20000-20999 21100-21109
}

@test "compose_yml with a range publishes it, and stays as deploy/compose.yml without" {
    run compose_yml 21100-21109
    [[ $output == *'- "21100-21109:21100-21109"'* ]]
    diff <(compose_yml "") "$REPO/deploy/compose.yml"
}

@test "a first install records its choices: own proxy and nothing published by default" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --port 8740 --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PROXY=own' "$dir/.env"
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=' "$dir/.env"
    grep -qx 'COMPOSE_PROFILES=' "$dir/.env"
    grep -qx 'OPNTERM_HTTP_BIND=0.0.0.0' "$dir/.env"
    [ ! -e "$dir/Caddyfile" ]
    [[ $output == *"Set up the rest in the OpnTerm app"* ]]
    [ "$(stat -c %a "$dir/.env")" = 600 ]
}

@test "--proxy caddy writes the Caddyfile, binds the server to localhost and uses https" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --proxy caddy --domain term.example.net --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
    grep -qx 'COMPOSE_PROFILES=caddy' "$dir/.env"
    grep -qx 'OPNTERM_HTTP_BIND=127.0.0.1' "$dir/.env"
    grep -qx 'term.example.net {' "$dir/Caddyfile"
    grep -q 'reverse_proxy opnterm-server:8740' "$dir/Caddyfile"
    [[ $output == *"Caddy serves https://term.example.net"* ]]
    # Re-run without flags: the choice and the domain are kept.
    run main --yes --dir "$dir" --no-pull
    [ "$status" -eq 0 ]
    grep -qx 'COMPOSE_PROFILES=caddy' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
}

@test "--proxy caddy needs a domain with --yes, and ports 80 and 443" {
    stub_docker_ok
    as_root() { :; }
    run main --yes --proxy caddy --dir "$BATS_TEST_TMPDIR/a"
    [ "$status" -eq 2 ]
    [[ $output == *"--proxy caddy needs --domain"* ]]
    fake_ss 443
    run main --yes --proxy caddy --domain term.example.net --dir "$BATS_TEST_TMPDIR/b"
    [ "$status" -eq 2 ]
    [[ $output == *"port 443 is already in use"* ]]
}

@test "--proxy http without a URL uses this host's address" {
    stub_docker_ok
    as_root() { :; }
    this_host() { echo box.lan; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --proxy http --port 8750 --dir "$dir"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PUBLIC_URL=http://box.lan:8750' "$dir/.env"
    [[ $output == *"Plain HTTP"* ]]
}

@test "--publish-ports maps the range and records it; a re-run keeps it; none removes it" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir" --publish-ports 21100-21109
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=21100-21109' "$dir/.env"
    grep -qF -- '- "21100-21109:21100-21109"' "$dir/compose.yml"
    [[ $output == *"Published tunnels: ports 21100-21109"* ]]
    # Re-run: kept, and the running server's own mapping counts as free.
    fake_ss 21100
    run main --yes --dir "$dir" --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qF -- '- "21100-21109:21100-21109"' "$dir/compose.yml"
    run main --yes --dir "$dir" --no-pull --publish-ports none
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=' "$dir/.env"
    cmp "$dir/compose.yml" "$REPO/deploy/compose.yml"
}

@test "published ports must be free and must not overlap the tunnel ports" {
    stub_docker_ok
    as_root() { :; }
    fake_ss 21105
    run main --yes --url https://term.example.net --dir "$BATS_TEST_TMPDIR/a" --publish-ports 21100-21109
    [ "$status" -eq 2 ]
    [[ $output == *"port 21105"*"already in use"* ]]
    fake_ss
    run main --yes --url https://term.example.net --dir "$BATS_TEST_TMPDIR/b" --publish-ports 20500-20509
    [ "$status" -eq 2 ]
    [[ $output == *"overlap"* ]]
}
