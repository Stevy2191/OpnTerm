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
    # Nothing resolves; this machine is 192.168.1.10 on its LAN.
    stub getent 'exit 2'
    stub ip 'case "$*" in
  *"route get"*) echo "1.1.1.1 via 192.168.1.1 dev eth0 src 192.168.1.10 uid 0" ;;
  *"addr show"*) printf "%s\n" "1: lo    inet 127.0.0.1/8 scope host lo" "2: eth0    inet 192.168.1.10/24 brd 192.168.1.255 scope global eth0" ;;
esac'
    # No systemd units from the tests (one test turns it on in a temp dir).
    export OPNTERM_NO_UPDATER=1
    export OPNTERM_HELPER_LINK=$BATS_TEST_TMPDIR/bin/opnterm-server
    mkdir -p "$BATS_TEST_TMPDIR/bin"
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

# absent CMD...: CMD fails. (A bare "! cmd" does not fail a bats test.)
absent() { if "$@"; then return 1; fi; }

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
      *" exec "*" create-admin "*)
        echo "admin account: ${ADMIN_ACCOUNT:-admin (admin@example.net)}"
        echo "temporary password: TEMPpassword234ABCDE"
        echo "good until: 2026-12-06 10:00 UTC" ;;
      *" exec "*" reset-admin-password"*)
        if [[ -n ${PENDING:-} ]]; then
          echo "admin account: admin (admin@example.net)"
          echo "temporary password: NEWpassword234ABCDEF"
          echo "good until: 2026-12-07 10:00 UTC"
        else
          echo "Error: no admin account waits" >&2; exit 1
        fi ;;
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
    [[ $output == *"Point your proxy at http://192.168.1.10:8740 with WebSockets on"* ]]
    [[ $output == *"This will:"*"create $dir"*"on port 8740"*"https://term.example.net, through your reverse proxy"* ]]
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

@test "first install with --admin-user and --admin-email makes the admin and shows its temporary password" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --port 8740 --dir "$dir" \
        --admin-user Admin --admin-email admin@example.net
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"Sign in at https://term.example.net as admin (admin@example.net) with this temporary password:"* ]]
    [[ $output == *"      TEMPpassword234ABCDE"* ]]
    [[ $output == *"It works until 2026-12-06 10:00 UTC"* ]]
    [[ $output == *"reset-admin-password"* ]]
    [[ $output != *"setup link:"* ]]
    grep -q "exec -T opnterm-server /usr/local/bin/opnterm-server create-admin --username Admin --email admin@example.net" "$STUB_LOG"
    # Never written to a file.
    run grep -r TEMPpassword234ABCDE "$dir"
    [ "$status" -eq 1 ]
}

@test "--admin-user and --admin-email are checked" {
    OPT_ADMIN_USER="-bad"
    OPT_ADMIN_EMAIL=admin@example.net
    run ask_admin
    [ "$status" -eq 2 ]
    [[ $output == *"--admin-user must be"* ]]
    OPT_ADMIN_USER=ok
    OPT_ADMIN_EMAIL=not-an-email
    run ask_admin
    [ "$status" -eq 2 ]
    [[ $output == *"--admin-email must be"* ]]
    OPT_ADMIN_EMAIL=ok@example.net
    [ "$(ask_admin)" = "ok ok@example.net" ]
    # With --yes and no options: nothing (the setup link is shown).
    OPT_ADMIN_USER="" OPT_ADMIN_EMAIL="" OPT_YES=1
    [ -z "$(ask_admin)" ]
}

@test "with --yes and no admin options the setup link is shown, and a failed create-admin falls back to it" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --port 8740 --dir "$dir"
    [ "$status" -eq 0 ]
    [[ $output == *"setup link: https://term.example.net/setup/TOKEN123"* ]]
    run grep -q " create-admin " "$STUB_LOG"
    [ "$status" -eq 1 ]
}

@test "an upgrade while the admin waits for its first sign-in gives a new temporary password" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --port 8740 --dir "$dir" \
        --admin-user admin --admin-email admin@example.net
    [ "$status" -eq 0 ]
    export SETUP_NEEDED=false PENDING=1
    run main --yes --dir "$dir" --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"The admin account still waits for its first sign-in."* ]]
    [[ $output == *"      NEWpassword234ABCDEF"* ]]
    unset PENDING
    run main --yes --dir "$dir" --no-pull
    [ "$status" -eq 0 ]
    [[ $output == *"Server updated"* ]]
    [[ $output != *"temporary password"* ]]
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
    [[ $output == *"backups go to $dir/backups or a share"* ]]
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

@test "compose_yml for discovery: host networking, and NET_RAW only with capture" {
    run compose_yml "" host no
    [ "$status" -eq 0 ]
    [ "$(grep -c '^    network_mode: host$' <<<"$output")" = 2 ]
    [[ $output != *"    ports:"* ]]
    [[ $output == *'OPNTERM_PORT: "${OPNTERM_PORT:-8740}"'* ]]
    [[ $output == *'OPNTERM_BIND: "${OPNTERM_HTTP_BIND:-0.0.0.0}"'* ]]
    [[ $output == *"OPNTERM_DISCOVERY_NETWORK: host"* ]]
    [[ $output == *'OPNTERM_TUNNELS_LOOPBACK_ONLY: "true"'* ]]
    [[ $output != *"NET_RAW"* ]]
    [ "$(grep -c 'no-new-privileges:true' <<<"$output")" = 2 ]
    # Never a published range with host networking.
    run compose_yml 21100-21109 host no
    [[ $output != *"21100-21109"* ]]
    run compose_yml "" host yes
    [[ $output == *$'    cap_drop:\n      - ALL\n    cap_add:\n      - NET_RAW\n    healthcheck:'* ]]
    [[ $output == *'OPNTERM_DISCOVERY_CAPTURE: "true"'* ]]
    # Lifted for the server only; Caddy keeps it.
    [ "$(grep -c 'no-new-privileges:true' <<<"$output")" = 1 ]
    diff <(compose_yml "" bridge no) "$REPO/deploy/compose.yml"
}

@test "caddyfile points at the server on this machine with host networking" {
    run caddyfile term.example.net
    [[ $output == *"reverse_proxy opnterm-server:8740"* ]]
    run caddyfile term.example.net 127.0.0.1:8741
    [[ $output == *"reverse_proxy 127.0.0.1:8741"* ]]
}

@test "--discovery-network host: host networking, kept on upgrades; --capture yes adds NET_RAW" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --proxy caddy --domain term.example.net --dir "$dir" --discovery-network host
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_DISCOVERY_NETWORK=host' "$dir/.env"
    grep -qx 'OPNTERM_DISCOVERY_CAPTURE=false' "$dir/.env"
    diff "$dir/compose.yml" <(compose_yml "" host no)
    grep -q 'reverse_proxy 127.0.0.1:8740' "$dir/Caddyfile"
    [[ $output == *"host networking, so network discovery sees this network fully"* ]]
    # Re-run: kept.
    run main --yes --dir "$dir" --no-pull
    [ "$status" -eq 0 ]
    diff "$dir/compose.yml" <(compose_yml "" host no)
    run main --yes --dir "$dir" --no-pull --capture yes
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_DISCOVERY_CAPTURE=true' "$dir/.env"
    diff "$dir/compose.yml" <(compose_yml "" host yes)
    [[ $output == *"listen for ARP and DHCP"* ]]
    # Back to Docker's network: capture goes with it.
    run main --yes --dir "$dir" --no-pull --discovery-network bridge
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_DISCOVERY_CAPTURE=false' "$dir/.env"
    grep -q 'reverse_proxy opnterm-server:8740' "$dir/Caddyfile"
    cmp "$dir/compose.yml" "$REPO/deploy/compose.yml"
}

@test "discovery options are checked, and host networking refuses published ports" {
    run parse_args --discovery-network macvlan
    [ "$status" -eq 2 ]
    run parse_args --capture maybe
    [ "$status" -eq 2 ]
    run parse_args --discovery-network bridge --capture yes
    [ "$status" -eq 2 ]
    [[ $output == *"--capture yes needs --discovery-network host"* ]]
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir" --publish-ports 21100-21109
    [ "$status" -eq 0 ]
    run main --yes --dir "$dir" --no-pull --discovery-network host
    [ "$status" -eq 2 ]
    [[ $output == *"published tunnel ports (21100-21109) need Docker's network"* ]]
    grep -qx 'OPNTERM_DISCOVERY_NETWORK=bridge' "$dir/.env"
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
    [[ $output == *"Set up the rest as the admin, on its web page or in the OpnTerm app"* ]]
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
    [[ $output == *"Caddy gets its certificate on the first visit"* ]]
    [[ $output == *"term.example.net does not resolve yet"* ]]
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

@test "--proxy http without a URL uses this machine's LAN address" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --proxy http --port 8750 --dir "$dir"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PUBLIC_URL=http://192.168.1.10:8750' "$dir/.env"
    grep -qx 'OPNTERM_PROXY=http' "$dir/.env"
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
    [[ $output == *"Published tunnel ports: 21100-21109."* ]]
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

# ------------------------------------------ questions that follow the answers

# answers LINE...: what the questions get, in order (an empty line takes the
# default). Each prompt is written to $ASKED. Run main with run_main: running
# out of answers stops it instead of looping.
answers() {
    ANSWERS=$BATS_TEST_TMPDIR/answers
    ASKED=$BATS_TEST_TMPDIR/asked
    printf '%s\n' "$@" >"$ANSWERS"
    : >"$ASKED"
    have_tty() { return 0; }
    ask() {
        # The admin account's questions come last: a test that gives no
        # answers for them gets the setup link, as with --yes.
        if [[ ! -s $ANSWERS && $1 == Admin* ]]; then
            return 1
        fi
        printf '%s\n' "$1" >>"$ASKED"
        if [[ ! -s $ANSWERS ]]; then
            echo "ran out of answers at: $1" >&2
            kill -TERM "$MAIN_PID"
            return 1
        fi
        local a
        a=$(head -n 1 "$ANSWERS")
        sed -i 1d "$ANSWERS"
        printf '%s\n' "${a:-${2:-}}"
    }
}

run_main() {
    MAIN_PID=$BASHPID
    main "$@"
}

@test "trusted proxy lists: IPs and CIDRs only" {
    [ "$(normalize_cidrs '192.168.1.20, 10.0.0.0/8')" = 192.168.1.20,10.0.0.0/8 ]
    [ "$(normalize_cidrs 'fd00::/8 172.18.0.1')" = fd00::/8,172.18.0.1 ]
    local bad
    for bad in "" "300.1.1.1" "10.0.0.0/33" "10.0.0.0/" "proxy.lan" "1.2.3" "fd00::/129" "10.0.0.1;rm"; do
        run normalize_cidrs "$bad"
        [ "$status" -ne 0 ] || { echo "accepted: $bad"; false; }
    done
    parse_args --trusted-proxies 192.168.1.20 --proxy local --advanced --reconfigure
    [ "$OPT_TRUSTED" = 192.168.1.20 ]
    [ "$OPT_PROXY" = http ]
    [ "$OPT_ADVANCED" = 1 ]
    [ "$OPT_RECONFIGURE" = 1 ]
    run parse_args --trusted-proxies nope
    [ "$status" -eq 2 ]
}

@test "own proxy with flags: URL and trusted proxy in .env, summary, where to point the proxy" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --proxy own --url https://term.example.net --trusted-proxies 192.168.1.20 --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PROXY=own' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
    grep -qx 'OPNTERM_TRUSTED_PROXIES=192.168.1.20' "$dir/.env"
    grep -qx 'OPNTERM_HTTP_BIND=0.0.0.0' "$dir/.env"
    cmp "$dir/compose.yml" "$REPO/deploy/compose.yml"
    [[ $output == *"trust forwarded visitor addresses from 192.168.1.20 only"* ]]
    [[ $output == *"Point your proxy at http://192.168.1.10:8740 with WebSockets on"* ]]
    [ -x "$dir/opnterm-server" ]
    # --trusted-proxies private takes the line away (the server's default).
    run main --yes --dir "$dir" --trusted-proxies private --no-pull
    [ "$status" -eq 0 ]
    run grep -q OPNTERM_TRUSTED_PROXIES "$dir/.env"
    [ "$status" -eq 1 ]
}

@test "--trusted-proxies docker writes the gateway of the server's Docker network" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/My.Inst
    # The network exists only once compose has created the container.
    stub docker 'case "$1" in
  info) exit 0 ;;
  inspect) echo healthy ;;
  network)
    [ "$3" = myinst_default ] && [ -e "'"$BATS_TEST_TMPDIR"'/created" ] && echo "172.18.0.1 " && exit 0
    exit 1 ;;
  compose)
    case "$*" in
      *" version"*) echo "Docker Compose version v2.30.0" ;;
      *"up --no-start"*) touch "'"$BATS_TEST_TMPDIR"'/created" ;;
      *" ps "*) echo cid123 ;;
    esac ;;
esac
exit 0'
    run main --yes --url https://term.example.net --trusted-proxies docker --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"the gateway of the server's Docker network"* ]]
    grep -qx 'OPNTERM_TRUSTED_PROXIES=172.18.0.1' "$dir/.env"
    grep -q "up --no-start opnterm-server" "$STUB_LOG"
}

@test "Caddy with flags: DNS pointing at this machine is confirmed" {
    stub_docker_ok
    as_root() { :; }
    stub getent 'echo "192.168.1.10    STREAM term.example.net"'
    run main --yes --proxy caddy --domain term.example.net --dir "$BATS_TEST_TMPDIR/inst"
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"DNS: term.example.net points at this machine (192.168.1.10)."* ]]
    stub getent 'echo "203.0.113.7    STREAM term.example.net"'
    run main --yes --proxy caddy --domain term.example.net --dir "$BATS_TEST_TMPDIR/b"
    [ "$status" -eq 0 ]
    [[ $output == *"points at 203.0.113.7, which is not an address of this machine"* ]]
}

@test "local network with flags (--proxy local): plain HTTP on the LAN address" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --proxy local --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PROXY=http' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=http://192.168.1.10:8740' "$dir/.env"
    [[ $output == *"http://192.168.1.10:8740, on your local network only (plain HTTP)"* ]]
    run grep -q OPNTERM_TRUSTED_PROXIES "$dir/.env"
    [ "$status" -eq 1 ]
}

@test "interactive, own proxy: asks the folder (opnterm/ here offered), the address and the port, not the proxy's IP" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    mkdir -p "$BATS_TEST_TMPDIR/srv/docker"
    cd "$BATS_TEST_TMPDIR/srv/docker"
    answers "" 1 "" http://term.example.net https://term.example.net/ "" ""
    run run_main
    echo "$output"
    cat "$ASKED"
    [ "$status" -eq 0 ]
    local dir=$BATS_TEST_TMPDIR/srv/docker/opnterm
    [[ $output == *"How will people reach this server?"* ]]
    [[ $output == *"Enter the https:// address your proxy serves"* ]]
    [[ $output == *"This will:"*"create $dir with compose.yml"* ]]
    [[ $output != *"trust forwarded"* && $output != *"Where does your proxy run?"* ]]
    [ "$(grep -c . "$ASKED")" = 7 ]
    [ "$(sed -n 1p "$ASKED")" = "Install folder" ]
    grep -q 'Port for the server' "$ASKED"
    grep -q 'Continue? \[Y/n\]' "$ASKED"
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
    grep -qx 'OPNTERM_PORT=8740' "$dir/.env"
    # The server's default: any private address.
    run grep -q OPNTERM_TRUSTED_PROXIES "$dir/.env"
    [ "$status" -eq 1 ]
    [ ! -e "$DEFAULT_DIR" ]
}

@test "interactive: asks the admin's user name and email last, again when not valid" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/inst
    answers "$dir" 1 "" https://term.example.net "" "" "bad name" "" nope admin@example.net
    run run_main
    echo "$output"
    cat "$ASKED"
    [ "$status" -eq 0 ]
    [ "$(tail -n 4 "$ASKED" | tr '\n' '|')" = "Admin user name|Admin user name|Admin email|Admin email|" ]
    [[ $output == *"A user name is 1 to 32 letters"* ]]
    [[ $output == *"That is not an email address."* ]]
    grep -q "create-admin --username admin --email admin@example.net" "$STUB_LOG"
    [[ $output == *"      TEMPpassword234ABCDE"* ]]
    [[ $output != *"setup link:"* ]]
}

@test "interactive, own proxy with --advanced: also asks the proxy's IP" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/inst
    answers "$dir" 1 "" https://term.example.net 2 192.168.1.20 "" ""
    run run_main --advanced
    echo "$output"
    cat "$ASKED"
    [ "$status" -eq 0 ]
    [[ $output == *"Where does your proxy run?"* ]]
    [[ $output == *"This will:"*"trust forwarded visitor addresses from 192.168.1.20 only"* ]]
    grep -qx 'OPNTERM_TRUSTED_PROXIES=192.168.1.20' "$dir/.env"
}

@test "interactive, local network: asks the folder, the port and to confirm" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/inst
    answers "$dir" 3 8800 "" y
    run run_main
    echo "$output"
    [ "$status" -eq 0 ]
    [ "$(grep -c . "$ASKED")" = 5 ]
    grep -qx 'OPNTERM_PORT=8800' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=http://192.168.1.10:8800' "$dir/.env"
}

@test "interactive: a taken default port offers the next free one" {
    stub_docker_ok
    as_root() { :; }
    fake_ss 8740
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/inst
    answers "$dir" 3 "" "" ""
    run run_main
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PORT=8741' "$dir/.env"
}

@test "interactive, Caddy: asks the domain, not the port" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/inst
    answers "$dir" 2 localhost term.example.net "" ""
    run run_main
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"Enter a domain name like term.example.net."* ]]
    run grep -q 'Port for the server' "$ASKED"
    [ "$status" -eq 1 ]
    grep -qx 'COMPOSE_PROFILES=caddy' "$dir/.env"
    grep -qx 'term.example.net {' "$dir/Caddyfile"
}

@test "interactive: discovery's question; listening passively is only an option" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/inst
    answers "$dir" 3 "" 1 ""
    run run_main
    echo "$output"
    cat "$ASKED"
    [ "$status" -eq 0 ]
    [[ $output == *"Let discovery see this network fully?"* ]]
    [[ $output == *"tunnels can then not be published"* ]]
    [[ $output != *"passively"* ]]
    grep -qx 'OPNTERM_DISCOVERY_NETWORK=host' "$dir/.env"
    grep -qx 'OPNTERM_DISCOVERY_CAPTURE=false' "$dir/.env"
    diff "$dir/compose.yml" <(compose_yml "" host no)
    # Turned on with --capture yes, it stays on, also with --reconfigure.
    run main --yes --dir "$dir" --no-pull --capture yes
    [ "$status" -eq 0 ]
    diff "$dir/compose.yml" <(compose_yml "" host yes)
    answers "" "" "" ""
    run run_main --dir "$dir" --no-pull --reconfigure
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_DISCOVERY_CAPTURE=true' "$dir/.env"
    [[ $output == *"--capture no turns it off"* ]]
    # Docker's network turns it off.
    answers "" "" 2 ""
    run run_main --dir "$dir" --no-pull --reconfigure
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_DISCOVERY_CAPTURE=false' "$dir/.env"
    cmp "$dir/compose.yml" "$REPO/deploy/compose.yml"
}

@test "host networking: says how to reach it and which firewall rule is needed" {
    # Docker's published ports skip ufw; with host networking ufw applies, and
    # a proxy elsewhere just hangs.
    stub_docker_ok
    as_root() { :; }
    export OPNTERM_UFW_CONF=$BATS_TEST_TMPDIR/ufw.conf
    printf 'ENABLED=yes\n' >"$OPNTERM_UFW_CONF"
    run main --yes --dir "$BATS_TEST_TMPDIR/a" --url https://term.example.net --discovery-network host
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"A proxy in Docker"*"not opnterm-server or localhost"* ]]
    [[ $output == *"sudo ufw allow from PROXY-IP to any port 8740 proto tcp"* ]]
    # On the local network: for everyone there. With Caddy: its own ports.
    run main --yes --dir "$BATS_TEST_TMPDIR/b" --proxy local --discovery-network host
    [[ $output == *"sudo ufw allow 8740/tcp"* ]]
    run main --yes --dir "$BATS_TEST_TMPDIR/c" --proxy caddy --domain term.example.net --discovery-network host
    [[ $output == *"sudo ufw allow 80,443/tcp"* ]]
    # Not without the firewall, and not on Docker's network.
    run main --yes --dir "$BATS_TEST_TMPDIR/d" --url https://term.example.net
    [ "$status" -eq 0 ]
    [[ $output != *"ufw"* && $output != *"A proxy in Docker"* ]]
    printf 'ENABLED=no\n' >"$OPNTERM_UFW_CONF"
    run main --yes --dir "$BATS_TEST_TMPDIR/e" --url https://term.example.net --discovery-network host
    [ "$status" -eq 0 ]
    [[ $output != *"ufw allow"* ]]
}

@test "going back keeps the sessions key the devices know" {
    install_for_update
    sed -i '/^OPNTERM_SESSIONS_KEY=/d' "$DIR/.env"
    echo 0.3.5 >"$BATS_TEST_TMPDIR/next"
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    local key
    key=$(grep '^OPNTERM_SESSIONS_KEY=' "$DIR/.env")
    echo 0.3.4 >"$BATS_TEST_TMPDIR/next"
    run "$DIR/opnterm-server" rollback --yes
    [ "$status" -eq 0 ]
    [ "$(grep '^OPNTERM_SESSIONS_KEY=' "$DIR/.env")" = "$key" ]
}

@test "interactive: answering no at the summary writes nothing" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/inst
    answers "$dir" 3 "" "" n
    run run_main
    [ "$status" -eq 1 ]
    [[ $output == *"This will:"* && $output == *"nothing was changed"* ]]
    [ ! -e "$dir" ]
    run grep -E " (up|pull) " "$STUB_LOG"
    [ "$status" -eq 1 ]
}

@test "the install folder: relative and ~ paths, and never over another app's files" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local stacks=$BATS_TEST_TMPDIR/stacks
    mkdir -p "$stacks"
    echo "services: {}" >"$stacks/compose.yml"
    cd "$stacks"
    [ "$(abs_dir sub/)" = "$stacks/sub" ]
    [ "$(abs_dir .)" = "$stacks" ]
    [ "$(abs_dir ./a/../b/./)" = "$stacks/b" ]
    [ "$(abs_dir /)" = / ]
    [ "$(HOME=/home/u abs_dir '~/x')" = /home/u/x ]
    # The current folder has another app's compose.yml: asked again.
    answers . opnterm 3 "" "" ""
    run run_main
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"$stacks already has a compose.yml of another app"* ]]
    [ "$(grep -c 'Install folder' "$ASKED")" = 2 ]
    [ "$(cat "$stacks/compose.yml")" = "services: {}" ]
    is_install "$stacks/opnterm"
    # --dir there is refused.
    run main --yes --proxy local --dir "$stacks"
    [ "$status" -eq 2 ]
    [[ $output == *"already has a compose.yml of another app"* ]]
}

@test "an existing install is found and upgraded wherever it is" {
    stub_docker_ok
    as_root() { :; }
    DEFAULT_DIR=$BATS_TEST_TMPDIR/opt
    local dir=$BATS_TEST_TMPDIR/srv/opnterm
    run main --yes --proxy local --dir "$dir"
    [ "$status" -eq 0 ]
    export SETUP_NEEDED=false
    # Found from the folder Docker Compose ran the server from.
    stub docker 'case "$1" in
  info) exit 0 ;;
  inspect) echo healthy ;;
  ps) echo "'"$dir"'" ;;
  compose) case "$*" in *" version"*) echo "Docker Compose version v2.30.0" ;; *" ps "*) echo cid123 ;; esac ;;
esac
exit 0'
    cd "$BATS_TEST_TMPDIR"
    [ "$(find_install)" = "$dir" ]
    answers ""
    run run_main --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    [ "$(cat "$ASKED")" = 'Continue? [Y/n]' ]
    [[ $output == *"Found an existing install in $dir"*"re-run with --dir PATH"* ]]
    # Found from the current folder too.
    stub_docker_ok
    cd "$dir"
    [ "$(find_install)" = "$dir" ]
    cd "$BATS_TEST_TMPDIR/srv"
    [ "$(find_install)" = "$dir" ]
}

@test "--advanced asks the folder and the port, with the port-taken handling" {
    stub_docker_ok
    as_root() { :; }
    fake_ss 9000
    local dir=$BATS_TEST_TMPDIR/custom
    answers "$dir" 3 9000 9001 "" ""
    run run_main --advanced
    echo "$output"
    cat "$ASKED"
    [ "$status" -eq 0 ]
    grep -q 'Install folder' "$ASKED"
    [ "$(grep -c 'Port for the server' "$ASKED")" = 2 ]
    [[ $output == *"Port 9000 is already in use by process web9000"* ]]
    grep -qx 'OPNTERM_PORT=9001' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=http://192.168.1.10:9001' "$dir/.env"
}

@test "the default port, when taken, moves to the next free one without asking" {
    stub_docker_ok
    as_root() { :; }
    fake_ss 8740 8741
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"Port 8740 is in use by process web8740 (pid 48740); using 8742."* ]]
    grep -qx 'OPNTERM_PORT=8742' "$dir/.env"
}

@test "interactive upgrade: asks only to confirm and says what is kept; --reconfigure asks again" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --trusted-proxies 192.168.1.20 --dir "$dir"
    [ "$status" -eq 0 ]
    export SETUP_NEEDED=false
    answers ""
    run run_main --dir "$dir" --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    [ "$(cat "$ASKED")" = 'Continue? [Y/n]' ]
    [[ $output == *"This will upgrade the OpnTerm server in $dir:"* ]]
    [[ $output == *"keep data/, .env with the secret and sessions keys, and the backups"* ]]
    grep -qx 'OPNTERM_TRUSTED_PROXIES=192.168.1.20' "$dir/.env"
    # --reconfigure: the current answers are the defaults; the trusted
    # proxies are kept (asked only with --advanced).
    answers "" "" "" "" ""
    run run_main --dir "$dir" --no-pull --reconfigure
    echo "$output"
    cat "$ASKED"
    [ "$status" -eq 0 ]
    [ "$(grep -c . "$ASKED")" = 5 ]
    grep -q 'Port for the server' "$ASKED"
    grep -qx 'OPNTERM_PROXY=own' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=https://term.example.net' "$dir/.env"
    grep -qx 'OPNTERM_TRUSTED_PROXIES=192.168.1.20' "$dir/.env"
    # Switch to the local network.
    answers 3 "" "" ""
    run run_main --dir "$dir" --no-pull --reconfigure
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PROXY=http' "$dir/.env"
    grep -qx 'OPNTERM_PUBLIC_URL=http://192.168.1.10:8740' "$dir/.env"
}

@test "an install from before the proxy question upgrades without questions" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/inst
    mkdir -p "$dir"
    printf '%s\n' 'OPNTERM_PUBLIC_URL=https://old.example.net' 'OPNTERM_SECRET_KEY=abc' 'OPNTERM_PORT=8745' >"$dir/.env"
    compose_yml >"$dir/compose.yml"
    export SETUP_NEEDED=false
    answers ""
    run run_main --dir "$dir" --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_PROXY=own' "$dir/.env"
    grep -qx 'OPNTERM_PORT=8745' "$dir/.env"
    grep -qx 'OPNTERM_SECRET_KEY=abc' "$dir/.env"
}

# --------------------------------------------------------- opnterm-server helper

# install_for_helper: a first install in $DIR (stubbed docker), for the helper.
install_for_helper() {
    stub_docker_ok
    as_root() { :; }
    DIR=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$DIR"
    [ "$status" -eq 0 ]
    : >"$STUB_LOG"
}

@test "the helper is written next to compose.yml and linked on PATH" {
    stub_docker_ok
    as_root() { echo "as_root $*" >>"$STUB_LOG"; }
    local dir=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$dir"
    [ "$status" -eq 0 ]
    [ -x "$dir/opnterm-server" ]
    head -n 2 "$dir/opnterm-server" | grep -qx '# SPDX-License-Identifier: AGPL-3.0-or-later'
    grep -q "as_root ln -sfn $dir/opnterm-server $OPNTERM_HELPER_LINK" "$STUB_LOG"
    [[ $output == *"Publish a tunnel on a port of this machine with: opnterm-server publish PORT"* ]]
    run "$dir/opnterm-server" help
    [ "$status" -eq 0 ]
    [[ $output == *"publish PORT|A-B"* && $output == *"unpublish PORT|A-B|all"* ]]
    run "$dir/opnterm-server" bogus
    [ "$status" -eq 2 ]
}

@test "helper publish maps the port as install.sh would, and restarts the server" {
    install_for_helper
    run "$DIR/opnterm-server" publish 21100-21109
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=21100-21109' "$DIR/.env"
    diff "$DIR/compose.yml" <(compose_yml 21100-21109)
    grep -q "compose --project-directory $DIR -f $DIR/compose.yml up -d" "$STUB_LOG"
    [ "$(stat -c %a "$DIR/.env")" = 600 ]
    run "$DIR/opnterm-server" publish 21105
    [ "$status" -eq 0 ]
    [[ $output == *"already published"* ]]
    run "$DIR/opnterm-server" ports
    [ "$status" -eq 0 ]
    [[ $output == *"Published for server tunnels: 21100-21109 (10 ports)"* ]]
    [[ $output == *"Server: port 8740"* ]]
}

@test "helper publish widens the one range; unpublish takes ports off its ends" {
    install_for_helper
    run "$DIR/opnterm-server" publish 5432
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=5432' "$DIR/.env"
    grep -qF -- '- "5432:5432"' "$DIR/compose.yml"
    run "$DIR/opnterm-server" publish 5435
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=5432-5435' "$DIR/.env"
    [[ $output == *"all of 5432-5435 is mapped"* ]]
    [ "$(grep -c '^      # Tunnels an admin publishes' "$DIR/compose.yml")" = 1 ]
    run "$DIR/opnterm-server" unpublish 5433
    [ "$status" -eq 2 ]
    [[ $output == *"only be taken off its ends"* ]]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=5432-5435' "$DIR/.env"
    run "$DIR/opnterm-server" unpublish 5435
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=5432-5434' "$DIR/.env"
    run "$DIR/opnterm-server" unpublish 5432
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=5433-5434' "$DIR/.env"
    run "$DIR/opnterm-server" unpublish 9999
    [ "$status" -eq 0 ]
    [[ $output == *"not published"* ]]
    run "$DIR/opnterm-server" unpublish all
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=' "$DIR/.env"
    cmp "$DIR/compose.yml" "$REPO/deploy/compose.yml"
    run "$DIR/opnterm-server" ports
    [[ $output == *"No ports are published"* ]]
}

@test "helper publish refuses bad input and changes nothing" {
    install_for_helper
    fake_ss 30000
    local bad
    for bad in 80 abc 70000 21109-21100 20500 8740 30000-30200 30000 "1 2"; do
        run "$DIR/opnterm-server" publish "$bad"
        echo "$bad: $output"
        [ "$status" -eq 2 ] || { echo "accepted: $bad"; false; }
    done
    run "$DIR/opnterm-server" publish 30000
    [[ $output == *"port 30000 is already in use"* ]]
    run "$DIR/opnterm-server" publish 20500
    [[ $output == *"overlaps 20000-20999"* ]]
    run "$DIR/opnterm-server" publish
    [ "$status" -eq 2 ]
    # Too far from what is published: more than 100 ports in one range.
    run "$DIR/opnterm-server" publish 21100
    [ "$status" -eq 0 ]
    run "$DIR/opnterm-server" publish 21300
    [ "$status" -eq 2 ]
    [[ $output == *"at most 100"* ]]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=21100' "$DIR/.env"
    # Only the good publish restarted the server.
    [ "$(grep -c ' up -d' "$STUB_LOG")" = 1 ]
}

@test "helper publish refuses with host networking" {
    stub_docker_ok
    as_root() { :; }
    DIR=$BATS_TEST_TMPDIR/inst
    run main --yes --url https://term.example.net --dir "$DIR" --discovery-network host
    [ "$status" -eq 0 ]
    run "$DIR/opnterm-server" publish 21100
    [ "$status" -eq 2 ]
    [[ $output == *"runs with host networking"* ]]
    diff "$DIR/compose.yml" <(compose_yml "" host no)
}

@test "helper upgrade re-runs the installer non-interactively" {
    install_for_helper
    printf '#!/usr/bin/env bash\necho "installer $*" >>"$STUB_LOG"\n' >"$BATS_TEST_TMPDIR/inst.sh"
    OPNTERM_INSTALLER=$BATS_TEST_TMPDIR/inst.sh run "$DIR/opnterm-server" upgrade --no-pull
    [ "$status" -eq 0 ]
    grep -qx "installer --yes --dir $DIR --no-pull" "$STUB_LOG"
    OPNTERM_INSTALLER=$BATS_TEST_TMPDIR/inst.sh run "$DIR/opnterm-server" upgrade --reconfigure
    grep -qx "installer --dir $DIR --reconfigure" "$STUB_LOG"
}

@test "re-running the installer keeps the data and the ports the helper published" {
    install_for_helper
    touch "$DIR/data/marker"
    local secret
    secret=$(grep '^OPNTERM_SECRET_KEY=' "$DIR/.env")
    run "$DIR/opnterm-server" publish 21100-21104
    [ "$status" -eq 0 ]
    # The running server publishes them itself now.
    fake_ss 21100
    export SETUP_NEEDED=false
    run main --yes --dir "$DIR" --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"keep the published tunnel ports 21100-21104"* ]]
    grep -qx 'OPNTERM_TUNNELS_PUBLISHED_PORTS=21100-21104' "$DIR/.env"
    grep -qF -- '- "21100-21104:21100-21104"' "$DIR/compose.yml"
    [ -e "$DIR/data/marker" ]
    [ "$(grep '^OPNTERM_SECRET_KEY=' "$DIR/.env")" = "$secret" ]
}

# ------------------------------------------------------- web page updates

@test "the updater is set up with systemd: a path unit, enabled, and the marker for the server" {
    local dir=$BATS_TEST_TMPDIR/inst
    mkdir -p "$dir/data" "$BATS_TEST_TMPDIR/units" "$BATS_TEST_TMPDIR/run-systemd"
    export OPNTERM_UNIT_DIR=$BATS_TEST_TMPDIR/units OPNTERM_SYSTEMD_RUN=$BATS_TEST_TMPDIR/run-systemd
    unset OPNTERM_NO_UPDATER
    stub systemctl 'exit 0'
    # chown to the server's uid needs root: skip it, run the rest.
    as_root() { [[ $1 == chown ]] || "$@"; }
    run install_updater "$dir"
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx "PathExists=$dir/data/update/request" "$OPNTERM_UNIT_DIR/opnterm-update.path"
    grep -qx "ExecStart=$dir/opnterm-server apply-update" "$OPNTERM_UNIT_DIR/opnterm-update.service"
    grep -q "systemctl enable --now opnterm-update.path" "$STUB_LOG"
    [ "$(cat "$dir/data/update/updater")" = systemd ]
    [[ $output == *"update the server from the web page"* ]]

    # No systemd: no units, and the marker goes (the page shows the command).
    rmdir "$OPNTERM_SYSTEMD_RUN"
    rm -f "$OPNTERM_UNIT_DIR"/*
    run install_updater "$dir"
    [ "$status" -eq 0 ]
    [ ! -e "$dir/data/update/updater" ]
    [ ! -e "$OPNTERM_UNIT_DIR/opnterm-update.path" ]
}

# install_for_update: an install running 0.3.4 whose server reports the
# version in $VER (the stubbed "compose up" moves it to $NEXT).
install_for_update() {
    install_for_helper
    VER=$BATS_TEST_TMPDIR/ver
    echo 0.3.4 >"$VER"
    echo 0.3.4 >"$BATS_TEST_TMPDIR/next"
    stub curl 'case "$*" in
  */v1/info*) printf "{\"server_version\":\"%s\",\"setup_needed\":false}\n" "$(cat '"$VER"')" ;;
  *server-image.json*)
    out=""; prev=""
    for a in "$@"; do [ "$prev" = -o ] && out=$a; prev=$a; done
    echo signed >"$out" ;;
  *) echo ok ;;
esac'
    stub docker 'case "$*" in
  info*) exit 0 ;;
  *" version"*) echo "Docker Compose version v2.30.0" ;;
  *" ps -q "*) echo cid0 ;;
  inspect*) echo sha256:image ;;
  *verify-release*) echo sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd ;;
  *" up "*) cp '"$BATS_TEST_TMPDIR/next"' '"$VER"' ;;
esac
exit 0'
    mkdir -p "$DIR/data/update"
    echo "the database" >"$DIR/data/opnterm.db"
    sed -i 's/^OPNTERM_VERSION=.*/OPNTERM_VERSION=0.3.4/' "$DIR/.env"
}

@test "apply-update backs up first, then pulls and restarts the release asked for" {
    install_for_update
    echo 0.3.5 >"$BATS_TEST_TMPDIR/next"
    printf '{"version":"0.3.5","at":1}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    echo "$output"
    [ "$status" -eq 0 ]
    [ ! -e "$DIR/data/update/request" ]
    grep -qx 'OPNTERM_VERSION=0.3.5' "$DIR/.env"
    # Pinned to the digest the signed manifest gave (#120), not a tag.
    grep -qx 'OPNTERM_PINNED=ghcr.io/stevy2191/opnterm-server@sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd' "$DIR/.env"
    grep -q 'verify-release v0.3.5' "$STUB_LOG"
    local backup
    backup=$(ls "$DIR"/backups/opnterm-pre-update-0.3.4-to-0.3.5-*Z.tar.gz)
    [ "$(stat -c %a "$backup")" = 600 ]
    # Taken while the server was stopped, before the pull, with the old .env.
    tar -tzf "$backup" | grep -qx 'data/opnterm.db'
    tar -xzOf "$backup" .env | grep -qx 'OPNTERM_VERSION=0.3.4'
    tar -tzf "$backup" | grep -qx 'compose.yml'
    local stop pull
    stop=$(grep -n ' stop opnterm-server' "$STUB_LOG" | cut -d: -f1)
    pull=$(grep -n ' pull opnterm-server' "$STUB_LOG" | cut -d: -f1)
    ((stop < pull))
    grep -q '"state":"done","version":"0.3.5"' "$DIR/data/update/status"
}

@test "apply-update refuses anything but a newer X.Y.Z, and a custom image" {
    install_for_update
    local req
    for req in '{"version":"0.3.4"}' '{"version":"0.3.3"}' '{"version":"latest"}' \
        '{"version":"0.3.5; rm -rf /"}' 'junk'; do
        printf '%s' "$req" >"$DIR/data/update/request"
        run "$DIR/opnterm-server" apply-update
        echo "$req: $output"
        [ "$status" -ne 0 ]
        grep -q '"state":"failed"' "$DIR/data/update/status"
        [ ! -e "$DIR/data/update/request" ]
    done
    printf '%s\n' 'OPNTERM_IMAGE=registry.example.net/mine:1' >>"$DIR/.env"
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -ne 0 ]
    grep -q 'own image' "$DIR/data/update/status"
    ! grep -q ' pull ' "$STUB_LOG"
    grep -qx 'OPNTERM_VERSION=0.3.4' "$DIR/.env"
    [ -z "$(ls "$DIR/backups" | grep pre-update || true)" ]
}

@test "a failed pull puts the old version back" {
    install_for_update
    stub docker 'case "$*" in
  info*) exit 0 ;;
  *" version"*) echo "Docker Compose version v2.30.0" ;;
  *" ps -q "*) echo cid0 ;;
  inspect*) echo sha256:image ;;
  *verify-release*) echo sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd ;;
  *" pull "*) exit 1 ;;
esac
exit 0'
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -ne 0 ]
    grep -qx 'OPNTERM_VERSION=0.3.4' "$DIR/.env"
    grep -q 'could not be downloaded' "$DIR/data/update/status"
}

@test "rollback puts back the data and version from before the last update" {
    install_for_update
    echo 0.3.5 >"$BATS_TEST_TMPDIR/next"
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -eq 0 ]
    echo "changed by 0.3.5" >"$DIR/data/opnterm.db"
    run "$DIR/opnterm-server" rollback </dev/null
    echo "no --yes: $output"
    [ "$status" -ne 0 ]
    [[ $output == *"nothing changed"* ]]
    run "$DIR/opnterm-server" rollback --yes
    echo "$output"
    [ "$status" -eq 0 ]
    [ "$(cat "$DIR/data/opnterm.db")" = "the database" ]
    grep -qx 'OPNTERM_VERSION=0.3.4' "$DIR/.env"
    [ "$(cat "$DIR"/data.before-rollback-*/opnterm.db)" = "changed by 0.3.5" ]
    [[ $output == *"Back on 0.3.4"* ]]
}

# updated_to_035: apply-update moved the server from 0.3.4 to 0.3.5.
updated_to_035() {
    install_for_update
    echo 0.3.5 >"$BATS_TEST_TMPDIR/next"
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    echo "$output"
    [ "$status" -eq 0 ]
    echo "changed by 0.3.5" >"$DIR/data/opnterm.db"
}

@test "an update that does not start goes back by itself" {
    install_for_update
    # The new version never answers; the old one does once it is back.
    echo 0.3.4 >"$BATS_TEST_TMPDIR/next"
    export OPNTERM_WAIT_UP=0
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    echo "$output"
    [ "$status" -ne 0 ]
    [ "$(cat "$DIR/data/opnterm.db")" = "the database" ]
    grep -qx 'OPNTERM_VERSION=0.3.4' "$DIR/.env"
    grep -q '"state":"failed","version":"0.3.5".*went back to 0.3.4' "$DIR/data/update/status"
    # No device has anything from a version that never ran: none is asked.
    [ ! -e "$DIR/data/rolled-back" ]
}

@test "an update that does not start says so when the old version does not answer either" {
    install_for_update
    echo "" >"$BATS_TEST_TMPDIR/next"
    export OPNTERM_WAIT_UP=0 OPNTERM_WAIT_BACK=0
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -ne 0 ]
    [[ $output == *"0.3.4 does not answer either"* ]]
    grep -q '"state":"failed".*does not answer either' "$DIR/data/update/status"
}

@test "an update makes a sessions key when there is none, after the backup" {
    install_for_update
    sed -i '/^OPNTERM_SESSIONS_KEY=/d' "$DIR/.env"
    echo 0.3.5 >"$BATS_TEST_TMPDIR/next"
    printf '{"version":"0.3.5"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -eq 0 ]
    grep -qE '^OPNTERM_SESSIONS_KEY=[A-Za-z0-9+/]{43}=$' "$DIR/.env"
    tar -xzOf "$DIR"/backups/*.tar.gz .env >"$BATS_TEST_TMPDIR/env.old"
    absent grep -q '^OPNTERM_SESSIONS_KEY=' "$BATS_TEST_TMPDIR/env.old"
    # One that is there stays.
    local key
    key=$(grep '^OPNTERM_SESSIONS_KEY=' "$DIR/.env")
    echo 0.3.6 >"$BATS_TEST_TMPDIR/next"
    printf '{"version":"0.3.6"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -eq 0 ]
    [ "$(grep '^OPNTERM_SESSIONS_KEY=' "$DIR/.env")" = "$key" ]
}

@test "the web page can ask to go back to before the last update" {
    updated_to_035
    grep -q '"version":"0.3.4","at":[0-9]' "$DIR/data/update/rollback"
    [ ! -e "$DIR/data/rolled-back" ]
    printf '{"rollback":"0.3.4","at":1}' >"$DIR/data/update/request"
    echo 0.3.4 >"$BATS_TEST_TMPDIR/next"
    run "$DIR/opnterm-server" apply-update
    echo "$output"
    [ "$status" -eq 0 ]
    [ ! -e "$DIR/data/update/request" ]
    [ "$(cat "$DIR/data/opnterm.db")" = "the database" ]
    grep -qx 'OPNTERM_VERSION=0.3.4' "$DIR/.env"
    grep -q '"state":"rolled_back","version":"0.3.4"' "$DIR/data/update/status"
    grep -q '"id":"[0-9a-f]\{32\}","at":[0-9]' "$DIR/data/rolled-back"
    [ "$(cat "$DIR"/data.before-rollback-*/opnterm.db)" = "changed by 0.3.5" ]
}

@test "going back takes only the version of the newest backup from before an update" {
    updated_to_035
    local req
    for req in '{"rollback":"0.3.3"}' '{"rollback":"../../x"}' '{"rollback":"0.3.4; rm -rf /"}'; do
        printf '%s' "$req" >"$DIR/data/update/request"
        run "$DIR/opnterm-server" apply-update
        echo "$req: $output"
        [ "$status" -ne 0 ]
        [ "$(cat "$DIR/data/opnterm.db")" = "changed by 0.3.5" ]
        grep -q '"state":"failed"' "$DIR/data/update/status"
    done
}

@test "going back takes only a backup the host itself made" {
    # The server's container can write to the backups folder: a file planted
    # there, or the real one changed, must not be put back.
    updated_to_035
    local real evil=$BATS_TEST_TMPDIR/evil
    real=$(ls "$DIR"/backups/opnterm-pre-update-0.3.4-*.tar.gz)
    mkdir -p "$evil/data"
    echo planted >"$evil/data/opnterm.db"
    cp "$DIR/.env" "$evil/.env"
    echo "privileged: true" >"$evil/compose.yml"
    tar -czf "$DIR/backups/opnterm-pre-update-0.3.4-to-0.3.5-29990101-000000Z.tar.gz" -C "$evil" data .env compose.yml
    touch -d '2099-01-01' "$DIR"/backups/*2999*
    printf '{"rollback":"0.3.4"}' >"$DIR/data/update/request"
    echo 0.3.4 >"$BATS_TEST_TMPDIR/next"
    run "$DIR/opnterm-server" apply-update
    echo "$output"
    [ "$status" -eq 0 ]
    [ "$(cat "$DIR/data/opnterm.db")" = "the database" ]
    absent grep -q privileged "$DIR/compose.yml"

    echo "still here" >"$DIR/data/opnterm.db"
    cp "$DIR"/backups/*2999* "$real"
    printf '{"rollback":"0.3.4"}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -ne 0 ]
    [ "$(cat "$DIR/data/opnterm.db")" = "still here" ]
    absent grep -q privileged "$DIR/compose.yml"
    run "$DIR/opnterm-server" rollback --yes
    [ "$status" -ne 0 ]
    [[ $output == *"changed since it was made"* ]]
    [ "$(cat "$DIR/data/opnterm.db")" = "still here" ]
}

@test "going back keeps the web page's updater" {
    updated_to_035
    echo 1 >"$DIR/data/update/updater"
    printf '{"rollback":"0.3.4"}' >"$DIR/data/update/request"
    echo 0.3.4 >"$BATS_TEST_TMPDIR/next"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -eq 0 ]
    [ -e "$DIR/data/update/updater" ]
}

@test "a damaged backup is found before the server stops" {
    updated_to_035
    echo junk >"$(ls "$DIR"/backups/opnterm-pre-update-*.tar.gz)"
    : >"$STUB_LOG"
    run "$DIR/opnterm-server" rollback --yes
    [ "$status" -ne 0 ]
    [[ $output == *"changed since it was made"* ]]
    absent grep -q ' stop ' "$STUB_LOG"
    [ "$(cat "$DIR/data/opnterm.db")" = "changed by 0.3.5" ]
}

@test "the helper passes shellcheck" {
    command -v shellcheck >/dev/null 2>&1 || skip "shellcheck is not installed"
    PATH=$ORIG_PATH
    helper_script >"$BATS_TEST_TMPDIR/opnterm-server"
    shellcheck "$BATS_TEST_TMPDIR/opnterm-server"
}

@test "the release key in the script is the one in packaging/release-signing.pub" {
    [ "$RELEASE_PUBKEY" = "$(sed -n 2p "$REPO/packaging/release-signing.pub")" ]
}

@test "the compose file runs a pinned image when OPNTERM_PINNED is set, and never a bare tag by default" {
    grep -qF 'image: ${OPNTERM_IMAGE:-${OPNTERM_PINNED:-ghcr.io/stevy2191/opnterm-server:${OPNTERM_VERSION:-latest}}}' "$REPO/deploy/compose.yml"
}

@test "release_digest does nothing without minisign" {
    local only=$BATS_TEST_TMPDIR/nominisign
    mkdir -p "$only"
    PATH=$only
    run release_digest 0.6.2
    [ "$status" -eq 1 ]
    [ -z "$output" ]
}

@test "the helper's updater verifies the signed image manifest before it changes anything" {
    local h=$BATS_TEST_TMPDIR/helper.sh
    helper_script >"$h"
    bash -n "$h"
    # verification comes before the backup and the pull, and pins by digest
    local v b p
    v=$(grep -n 'verified_image "\$want"' "$h" | head -n 1 | cut -d: -f1)
    b=$(grep -n 'compose stop "\$SERVICE"' "$h" | head -n 1 | cut -d: -f1)
    p=$(grep -n 'set_pin "\$pin"' "$h" | head -n 1 | cut -d: -f1)
    [ -n "$v" ] && [ "$v" -lt "$b" ] && [ "$b" -lt "$p" ]
    grep -q 'verify-release' "$h"
}

@test "the helper's release key is the one in packaging/release-signing.pub too" {
    local key
    key=$(helper_script | sed -n 's/^RELEASE_PUBKEY=//p')
    [ "$key" = "$(sed -n 2p "$REPO/packaging/release-signing.pub")" ]
}

@test "--version takes a release or latest, nothing else" {
    parse_args --version 0.6.2
    [ "$OPT_VERSION" = 0.6.2 ]
    parse_args --version=v0.7.0
    [ "$OPT_VERSION" = 0.7.0 ]
    parse_args --version latest
    [ "$OPT_VERSION" = latest ]
    run parse_args --version "0.6.2; rm -rf /"
    [ "$status" -eq 2 ]
    run parse_args --version nightly
    [ "$status" -eq 2 ]
}

# install_to_upgrade: DIR runs 0.6.1, and GitHub's newest release is 0.6.2.
install_to_upgrade() {
    stub_docker_ok
    as_root() { :; }
    DIR=$BATS_TEST_TMPDIR/srv/opnterm
    run main --yes --proxy local --dir "$DIR" --version 0.6.1 --no-pull
    [ "$status" -eq 0 ]
    echo "the database" >"$DIR/data/opnterm.db"
    cp "$DIR/.env" "$BATS_TEST_TMPDIR/env.before"
    export SETUP_NEEDED=false
    stub curl 'case "$*" in
  *releases/latest*) echo "https://github.com/stevy2191/opnterm/releases/tag/v0.6.2" ;;
  *) echo ok ;;
esac'
    : >"$STUB_LOG"
}

@test "an upgrade backs up first, and rollback goes back to it" {
    install_to_upgrade
    # An upgrade that adds a line to .env: the backup has it as it was.
    sed -i '/^OPNTERM_SESSIONS_KEY=/d' "$DIR/.env"
    run main --yes --dir "$DIR"
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output == *"back up data/, .env and compose.yml first"* ]]
    [[ $output == *"Go back to 0.6.1 with: "*"rollback"* ]]
    local backup stop pull up
    backup=$(ls "$DIR"/backups/opnterm-pre-update-0.6.1-to-0.6.2-*Z.tar.gz)
    [ "$(stat -c %a "$backup")" = 600 ]
    [ "$(tar -xzOf "$backup" data/opnterm.db)" = "the database" ]
    tar -xzOf "$backup" .env | grep -qx 'OPNTERM_VERSION=0.6.1'
    tar -xzOf "$backup" .env >"$BATS_TEST_TMPDIR/env.old"
    absent grep -q '^OPNTERM_SESSIONS_KEY=' "$BATS_TEST_TMPDIR/env.old"
    tar -tzf "$backup" | grep -qx 'compose.yml'
    # The server only stops once the new image is there.
    pull=$(grep -n ' pull opnterm-server' "$STUB_LOG" | cut -d: -f1)
    stop=$(grep -n ' stop opnterm-server' "$STUB_LOG" | cut -d: -f1)
    up=$(grep -n ' up -d' "$STUB_LOG" | cut -d: -f1)
    ((pull < stop && stop < up))
    # No copy of the secrets is left behind.
    [ ! -e "$DIR/.before-upgrade" ]
    # The web page offers to go back to it, and the host knows it again.
    grep -q "^$(sha256sum "$backup" | cut -d' ' -f1)  $backup\$" "$DIR/.before-update"
    grep -q '"version":"0.6.1","at":[0-9]' "$DIR/data/update/rollback"

    echo "changed by 0.6.2" >"$DIR/data/opnterm.db"
    run "$DIR/opnterm-server" rollback --yes
    echo "$output"
    [ "$status" -eq 0 ]
    [ "$(cat "$DIR/data/opnterm.db")" = "the database" ]
    grep -qx 'OPNTERM_VERSION=0.6.1' "$DIR/.env"
}

@test "no backup when the version stays, on a first install or with --no-backup" {
    install_to_upgrade
    [ -z "$(ls "$DIR/backups" | grep pre-update || true)" ]
    run main --yes --dir "$DIR" --no-pull --version 0.6.1
    [ "$status" -eq 0 ]
    [ -z "$(ls "$DIR/backups" | grep pre-update || true)" ]
    run main --yes --dir "$DIR" --no-pull --no-backup
    echo "$output"
    [ "$status" -eq 0 ]
    [[ $output != *"back up data/"* ]]
    [ -z "$(ls "$DIR/backups" | grep pre-update || true)" ]
    grep -qx 'OPNTERM_VERSION=0.6.2' "$DIR/.env"
}

@test "an upgrade whose backup fails changes nothing and starts the server again" {
    install_to_upgrade
    stub tar 'exit 1'
    run main --yes --dir "$DIR" --no-pull
    echo "$output"
    [ "$status" -ne 0 ]
    [[ $output == *"could not write the backup"*"--no-backup"* ]]
    cmp "$DIR/.env" "$BATS_TEST_TMPDIR/env.before"
    grep -q ' start opnterm-server' "$STUB_LOG"
    absent grep -q ' up -d' "$STUB_LOG"
    [ ! -e "$DIR/.before-upgrade" ]
    [ -z "$(ls "$DIR/backups" | grep pre-update || true)" ]
}

@test "an upgrade keeps the five newest backups from before updates" {
    install_to_upgrade
    local i
    for i in 1 2 3 4 5 6; do
        touch -d "2026-01-0$i" "$DIR/backups/opnterm-pre-update-0.5.$i-to-0.6.1-2026010${i}-000000Z.tar.gz"
    done
    run main --yes --dir "$DIR" --no-pull
    [ "$status" -eq 0 ]
    [ "$(ls "$DIR"/backups/opnterm-pre-update-* | wc -l)" -eq 5 ]
    ls "$DIR"/backups/opnterm-pre-update-0.6.1-to-0.6.2-*
}

@test "an upgrade moves to the newest release, never back; --version picks one" {
    stub_docker_ok
    as_root() { :; }
    local dir=$BATS_TEST_TMPDIR/srv/opnterm
    run main --yes --proxy local --dir "$dir" --version 0.6.1 --no-pull
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_VERSION=0.6.1' "$dir/.env"
    export SETUP_NEEDED=false
    # GitHub says the newest release is 0.6.2.
    stub curl 'case "$*" in
  *releases/latest*) echo "https://github.com/stevy2191/opnterm/releases/tag/v0.6.2" ;;
  *) echo ok ;;
esac'
    run main --yes --dir "$dir" --no-pull
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_VERSION=0.6.2' "$dir/.env"
    # An older "newest" (or none) keeps the version.
    stub curl 'case "$*" in
  *releases/latest*) echo "https://github.com/stevy2191/opnterm/releases/tag/v0.5.0" ;;
  *) echo ok ;;
esac'
    run main --yes --dir "$dir" --no-pull
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_VERSION=0.6.2' "$dir/.env"
    # --version wins.
    run main --yes --dir "$dir" --no-pull --version 0.6.1
    [ "$status" -eq 0 ]
    grep -qx 'OPNTERM_VERSION=0.6.1' "$dir/.env"
}

@test "with minisign on the host, apply-update checks the signature itself" {
    install_for_update
    echo 0.3.5 >"$BATS_TEST_TMPDIR/next"
    local d=sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee
    stub curl 'case "$*" in
  */v1/info*) printf "{\"server_version\":\"%s\",\"setup_needed\":false}\n" "$(cat '"$VER"')" ;;
  *server-image.json*)
    out=""; prev=""
    for a in "$@"; do [ "$prev" = -o ] && out=$a; prev=$a; done
    printf "{\n  \"digest\": \"'"$d"'\",\n  \"version\": \"0.3.5\"\n}\n" >"$out" ;;
  *) echo ok ;;
esac'
    stub minisign 'echo "Signature and comment signature verified"; echo "Trusted comment: opnterm-release v0.3.5"'
    printf '{"version":"0.3.5","at":1}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    echo "$output"
    [ "$status" -eq 0 ]
    grep -qx "OPNTERM_PINNED=ghcr.io/stevy2191/opnterm-server@$d" "$DIR/.env"
    grep -q "minisign -V -P RWT7zTzCeDI2" "$STUB_LOG"
    ! grep -q 'verify-release' "$STUB_LOG"

    # A signature for another release is refused, and nothing changes.
    stub minisign 'echo "Trusted comment: opnterm-release v0.3.4"'
    echo 0.3.6 >"$BATS_TEST_TMPDIR/next"
    printf '{"version":"0.3.6","at":2}' >"$DIR/data/update/request"
    run "$DIR/opnterm-server" apply-update
    [ "$status" -ne 0 ]
    grep -q 'did not verify' "$DIR/data/update/status"
    grep -qx 'OPNTERM_VERSION=0.3.5' "$DIR/.env"
}
