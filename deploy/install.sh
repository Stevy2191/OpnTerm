#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# OpnTerm server installer.
#
#   curl -fsSL https://raw.githubusercontent.com/stevy2191/opnterm/main/deploy/install.sh | bash
#
# Checks for Docker and Compose (never installs them), asks for the install
# directory, public URL and port (checking the port is free), writes compose.yml
# and .env, starts the server, waits for its health check and prints the
# one-time admin setup link. Safe to re-run: it upgrades in place and keeps the
# data directory and the secret key. Run with --help for the options.
#
# The whole script is functions until the last line, so a download cut short
# runs nothing.

set -euo pipefail

readonly DEFAULT_DIR=/opt/opnterm
readonly DEFAULT_PORT=8740
readonly SERVER_UID=10001
readonly SERVICE=opnterm-server
readonly HEALTH_TIMEOUT=60

# Options (set by parse_args).
OPT_DIR=""
OPT_URL=""
OPT_PORT=""
OPT_IMAGE=""
OPT_YES=0
OPT_PULL=1
OPT_BACKUP_DIR=""
OPT_RESTORE=""

# Docker and Compose commands (set by check_docker; may be prefixed by sudo).
DOCKER=(docker)
COMPOSE=(docker compose)

usage() {
    cat <<'USAGE'
Install or upgrade the OpnTerm server (Docker).

Usage: install.sh [options]

  --dir PATH    install directory (default /opt/opnterm)
  --url URL     public URL of the server, e.g. https://term.example.net
  --port N      port to publish on this host (default 8740)
  --yes         non-interactive: take the options above, ask nothing
                (needs --url on a first install)
  --image REF   run this image instead of ghcr.io/stevy2191/opnterm-server
  --no-pull     do not pull the image (use one that is already local)
  --backup-dir PATH
                folder on this host for the server's local backups (default
                <install dir>/backups). For a NAS, mount its SMB or NFS share
                first and give the mount point; uid 10001 must be able to
                write there (CIFS: mount with uid=10001,gid=10001)
  --restore FILE
                restore a backup into the existing install: stops the server,
                asks for the backup key (or reads OPNTERM_BACKUP_KEY), checks
                the whole backup, replaces the database (the old one is kept
                in data/), puts the backup's secret key in .env and starts
                the server again
  -h, --help    show this help

Re-running upgrades in place: the data directory and .env (with the secret
key) are kept, and settings not given on the command line keep their values.
Backups are set up in the app: Settings > Workspaces > Backups (admins).
USAGE
}

say() { printf '%s\n' "$*" >&2; }
warn() { printf 'Warning: %s\n' "$*" >&2; }
# die [exit-code] message
die() {
    local code=1
    if [[ $# -gt 1 ]]; then
        code=$1
        shift
    fi
    printf 'Error: %s\n' "$*" >&2
    exit "$code"
}

# ---------------------------------------------------------------- arguments

parse_args() {
    while [[ $# -gt 0 ]]; do
        case $1 in
            --dir | --url | --port | --image | --backup-dir | --restore)
                [[ $# -ge 2 && -n $2 ]] || die 2 "$1 needs a value (see --help)"
                case $1 in
                    --dir) OPT_DIR=$2 ;;
                    --url) OPT_URL=$2 ;;
                    --port) OPT_PORT=$2 ;;
                    --image) OPT_IMAGE=$2 ;;
                    --backup-dir) OPT_BACKUP_DIR=$2 ;;
                    --restore) OPT_RESTORE=$2 ;;
                esac
                shift 2
                ;;
            --dir=* | --url=* | --port=* | --image=* | --backup-dir=* | --restore=*)
                local name=${1%%=*} value=${1#*=}
                [[ -n $value ]] || die 2 "$name needs a value (see --help)"
                parse_args "$name" "$value"
                shift
                ;;
            --yes | -y)
                OPT_YES=1
                shift
                ;;
            --no-pull)
                OPT_PULL=0
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) die 2 "unknown option: $1 (see --help)" ;;
        esac
    done
    if [[ -n $OPT_PORT ]]; then
        valid_port "$OPT_PORT" || die 2 "--port must be a number from 1 to 65535, got '$OPT_PORT'"
    fi
    if [[ -n $OPT_URL ]]; then
        OPT_URL=$(normalize_url "$OPT_URL") || die 2 "$(url_help)"
    fi
    if [[ -n $OPT_DIR && $OPT_DIR != /* ]]; then
        OPT_DIR=$PWD/$OPT_DIR
    fi
    if [[ -n $OPT_BACKUP_DIR && $OPT_BACKUP_DIR != /* ]]; then
        OPT_BACKUP_DIR=$PWD/$OPT_BACKUP_DIR
    fi
    if [[ -n $OPT_RESTORE && $OPT_RESTORE != /* ]]; then
        OPT_RESTORE=$PWD/$OPT_RESTORE
    fi
    return 0
}

valid_port() {
    [[ $1 =~ ^[0-9]{1,5}$ ]] && ((10#$1 >= 1 && 10#$1 <= 65535))
}

url_help() {
    printf '%s' "the public URL must start with https:// or http:// and name a host, e.g. https://term.example.net"
}

# Print the URL without trailing slashes, or fail if it is not a plain
# http(s) URL. Only characters that are safe unquoted in .env are allowed.
normalize_url() {
    local url=$1
    # Host part: name, IPv4, [IPv6], optional :port. Path: unreserved characters.
    local re='^https?://[][A-Za-z0-9._~%:-]+(/[A-Za-z0-9._~%/+-]*)?$'
    [[ $url =~ $re ]] || return 1
    local host=${url#*://}
    host=${host%%/*}
    [[ -n $host && $host != :* ]] || return 1
    while [[ $url == */ && $url != *:// ]]; do
        url=${url%/}
    done
    printf '%s\n' "$url"
}

# ------------------------------------------------------------------ prompts

# The script may itself be on stdin (curl | bash), so answers come from the
# terminal.
have_tty() { [[ -r /dev/tty && -w /dev/tty ]] && { : </dev/tty; } 2>/dev/null; }

# ask "Question" default -> answer (default when empty)
ask() {
    local prompt=$1 default=${2:-} answer
    if [[ -n $default ]]; then
        printf '%s [%s]: ' "$prompt" "$default" >/dev/tty
    else
        printf '%s: ' "$prompt" >/dev/tty
    fi
    IFS= read -r answer </dev/tty || answer=""
    printf '%s\n' "${answer:-$default}"
}

ask_url() {
    local default=$1 url
    while true; do
        url=$(ask "Public URL of this server (e.g. https://term.example.net)" "$default")
        if url=$(normalize_url "$url"); then
            printf '%s\n' "$url"
            return 0
        fi
        say "$(url_help)."
    done
}

ask_port() {
    local default=$1 port
    while true; do
        port=$(ask "Port to publish on this host" "$default")
        if valid_port "$port"; then
            printf '%s\n' "$((10#$port))"
            return 0
        fi
        say "Enter a number from 1 to 65535."
    done
}

# --------------------------------------------------------------- port check

# Ports published by running containers, one per line.
docker_ports() {
    command -v "${DOCKER[0]}" >/dev/null 2>&1 || return 0
    "${DOCKER[@]}" ps --format '{{.Ports}}' 2>/dev/null |
        grep -oE ':[0-9]+->' | tr -d ':>-' || true
    # Ranges such as 0.0.0.0:8000-8010->8000-8010/tcp.
    "${DOCKER[@]}" ps --format '{{.Ports}}' 2>/dev/null |
        grep -oE ':[0-9]+-[0-9]+->' | tr -d ':>' |
        while IFS=- read -r lo hi _; do
            seq "$lo" "$hi"
        done || true
}

# Last :-separated field of a local address ("0.0.0.0:22", "[::]:22", "*:22").
_port_of() { awk -v col="$1" '{ n = split($col, a, ":"); if (a[n] ~ /^[0-9]+$/) print a[n] }'; }

# TCP ports something on this host listens on, one per line: ss, else lsof,
# else netstat, plus ports published by Docker containers.
used_ports() {
    {
        if command -v ss >/dev/null 2>&1; then
            ss -ltn 2>/dev/null | tail -n +2 | _port_of 4
        elif command -v lsof >/dev/null 2>&1; then
            lsof -iTCP -sTCP:LISTEN -P -n 2>/dev/null | tail -n +2 | _port_of 9
        elif command -v netstat >/dev/null 2>&1; then
            netstat -ltn 2>/dev/null | awk '$1 ~ /^tcp/' | _port_of 4
        fi
        docker_ports
    } | sort -un
}

# What uses the port, when we can tell ("container web", "process nginx (pid 12)").
port_owner() {
    local port=$1 line name
    if command -v "${DOCKER[0]}" >/dev/null 2>&1; then
        name=$("${DOCKER[@]}" ps --format '{{.Names}}	{{.Ports}}' 2>/dev/null |
            awk -F '\t' -v p=":$port->" 'index($2, p) { print $1; exit }') || true
        if [[ -n ${name:-} ]]; then
            printf 'container %s\n' "$name"
            return 0
        fi
    fi
    if command -v ss >/dev/null 2>&1; then
        line=$(ss -ltnp 2>/dev/null | awk -v p="$port" '{ n = split($4, a, ":"); if (a[n] == p) { print; exit } }') || true
        if [[ ${line:-} =~ \(\(\"([^\"]+)\",pid=([0-9]+) ]]; then
            printf 'process %s (pid %s)\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}"
            return 0
        fi
    fi
    if command -v lsof >/dev/null 2>&1; then
        line=$(lsof -iTCP:"$port" -sTCP:LISTEN -P -n 2>/dev/null | awk 'NR == 2 { print $1 " (pid " $2 ")"; exit }') || true
        if [[ -n ${line:-} ]]; then
            printf 'process %s\n' "$line"
            return 0
        fi
    fi
    if command -v netstat >/dev/null 2>&1; then
        line=$(netstat -ltnp 2>/dev/null | awk -v p="$port" '$1 ~ /^tcp/ { n = split($4, a, ":"); if (a[n] == p && $7 ~ /\//) { print $7; exit } }') || true
        if [[ -n ${line:-} ]]; then
            printf 'process %s (pid %s)\n' "${line#*/}" "${line%%/*}"
            return 0
        fi
    fi
    return 0
}

# port_in_use PORT: succeeds when taken, printing what uses it (may be empty).
port_in_use() {
    local port=$1
    grep -qx "$port" <<<"$(used_ports)" || return 1
    port_owner "$port"
}

# The first free port above PORT.
next_free_port() {
    local port=$1 used p
    used=$(used_ports)
    for ((p = port + 1; p <= 65535; p++)); do
        if ! grep -qx "$p" <<<"$used"; then
            printf '%s\n' "$p"
            return 0
        fi
    done
    return 1
}

# choose_port PORT [own-port]: loop until a free port is chosen and print it.
# own-port is the port our running server already publishes (an upgrade), which
# counts as free. With --yes a taken port is an error (exit 2).
choose_port() {
    local port=$1 own=${2:-} owner next
    while true; do
        if [[ -n $own && $port == "$own" ]]; then
            break
        fi
        if ! owner=$(port_in_use "$port"); then
            break
        fi
        next=$(next_free_port "$port") || next=""
        say "Port $port is already in use${owner:+ by $owner}."
        if ((OPT_YES)); then
            die 2 "port $port is taken${next:+; the next free port is $next (re-run with --port $next)}"
        fi
        port=$(ask_port "${next:-$DEFAULT_PORT}")
    done
    printf '%s\n' "$port"
}

# ----------------------------------------------------------- docker, compose

check_docker() {
    if ! command -v docker >/dev/null 2>&1; then
        say "Docker is not installed. Install Docker Engine (with the Compose plugin) first:"
        say "  https://docs.docker.com/engine/install/"
        say "then run this script again. This script never installs Docker itself."
        exit 1
    fi
    if docker info >/dev/null 2>&1; then
        DOCKER=(docker)
    elif command -v sudo >/dev/null 2>&1 && {
        sudo -n docker info >/dev/null 2>&1 || {
            say "Your user cannot reach the Docker daemon; trying 'sudo docker' (sudo may ask for your password)."
            sudo docker info >/dev/null 2>&1
        }
    }; then
        say "Using sudo for docker."
        DOCKER=(sudo docker)
    else
        say "Cannot reach the Docker daemon. Start Docker (e.g. 'sudo systemctl start docker'),"
        say "or add your user to the docker group, then run this script again."
        exit 1
    fi
    if "${DOCKER[@]}" compose version >/dev/null 2>&1; then
        COMPOSE=("${DOCKER[@]}" compose)
    elif command -v docker-compose >/dev/null 2>&1; then
        local v
        v=$(docker-compose version --short 2>/dev/null || true)
        if [[ $v == 1.* ]]; then
            die "docker-compose $v is too old; install the Compose plugin (v2): https://docs.docker.com/compose/install/"
        fi
        COMPOSE=(docker-compose)
        [[ ${DOCKER[0]} == sudo ]] && COMPOSE=(sudo docker-compose)
    else
        say "Docker Compose is not installed. Install the Compose plugin:"
        say "  https://docs.docker.com/compose/install/"
        say "then run this script again. This script never installs it itself."
        exit 1
    fi
}

# compose DIR args...
compose() {
    local dir=$1
    shift
    # .env decides the port, image and version: ignore same-named shell variables,
    # which compose would otherwise prefer when interpolating compose.yml.
    env -u OPNTERM_PORT -u OPNTERM_IMAGE -u OPNTERM_VERSION -u OPNTERM_BACKUP_DIR \
        "${COMPOSE[@]}" --project-directory "$dir" -f "$dir/compose.yml" "$@"
}

# ------------------------------------------------------------ files, secrets

# env_get FILE KEY: the value of KEY= in an env file (last one wins), unquoted.
env_get() {
    local file=$1 key=$2 v
    [[ -r $file ]] || return 0
    v=$(sed -n "s/^${key}=//p" "$file" | tail -n 1)
    v=${v%$'\r'}
    if [[ $v == \"*\" || $v == \'*\' ]]; then
        v=${v:1:${#v}-2}
    fi
    printf '%s' "$v"
}

new_secret() {
    if command -v openssl >/dev/null 2>&1; then
        openssl rand -base64 32
    else
        head -c 32 /dev/urandom | base64 | tr -d '\n'
        printf '\n'
    fi
}

# Run as root: directly when we are root, else with sudo (after saying so).
as_root() {
    if [[ $EUID -eq 0 ]]; then
        "$@"
    elif command -v sudo >/dev/null 2>&1; then
        say "Running: sudo $*"
        sudo "$@"
    else
        die "need root to run: $* (sudo not found; run this script as root)"
    fi
}

# Make DIR exist and be owned by us, so compose.yml and .env can be written and
# read without sudo.
prepare_dir() {
    local dir=$1 f
    if [[ ! -d $dir ]]; then
        mkdir -p "$dir" 2>/dev/null || as_root mkdir -p "$dir"
    fi
    for f in "$dir" "$dir/.env" "$dir/compose.yml"; do
        if [[ -e $f && (! -w $f || ! -r $f) ]]; then
            as_root chown "$(id -u):$(id -g)" "$f"
        fi
    done
}

# write_env FILE url secret port version image [backup_dir]: write .env (0600),
# keeping any other KEY=value lines a previous .env had (e.g.
# OPNTERM_TRUSTED_PROXIES, and OPNTERM_BACKUP_DIR unless a new one is given).
write_env() {
    local file=$1 url=$2 secret=$3 port=$4 version=$5 image=$6 backup_dir=${7:-} tmp
    tmp=$(mktemp "$file.XXXXXX")
    chmod 600 "$tmp"
    {
        printf '%s\n' "# OpnTerm server settings, written by install.sh. Keep this file private."
        printf '%s\n' "# Never change OPNTERM_SECRET_KEY: it protects two-factor secrets."
        printf 'OPNTERM_PUBLIC_URL=%s\n' "$url"
        printf 'OPNTERM_SECRET_KEY=%s\n' "$secret"
        printf 'OPNTERM_PORT=%s\n' "$port"
        printf 'OPNTERM_VERSION=%s\n' "$version"
        if [[ -n $image ]]; then
            printf 'OPNTERM_IMAGE=%s\n' "$image"
        fi
        if [[ -n $backup_dir ]]; then
            printf 'OPNTERM_BACKUP_DIR=%s\n' "$backup_dir"
        fi
        if [[ -r $file ]]; then
            local skip='OPNTERM_PUBLIC_URL|OPNTERM_SECRET_KEY|OPNTERM_PORT|OPNTERM_VERSION|OPNTERM_IMAGE'
            [[ -z $backup_dir ]] || skip="$skip|OPNTERM_BACKUP_DIR"
            grep -E '^[A-Za-z_][A-Za-z0-9_]*=' "$file" |
                grep -vE "^($skip)=" || true
        fi
    } >"$tmp"
    mv -f "$tmp" "$file"
}

# ensure_sessions_key FILE: add a server sessions key to .env when it has
# none (and no OPNTERM_SESSIONS_KEY_FILE). Backups never hold it: keep a copy
# apart from them. Never replaced once there.
ensure_sessions_key() {
    local file=$1
    if [[ -n $(env_get "$file" OPNTERM_SESSIONS_KEY) || -n $(env_get "$file" OPNTERM_SESSIONS_KEY_FILE) ]]; then
        return 0
    fi
    {
        printf '%s\n' "# Server sessions key. Backups do not hold it: keep a copy apart from them."
        printf 'OPNTERM_SESSIONS_KEY=%s\n' "$(new_secret)"
    } >>"$file"
    say "Generated a server sessions key (OPNTERM_SESSIONS_KEY in $file). Keep a copy apart from your backups."
}

# The compose file; identical to deploy/compose.yml (a test checks this), so
# curl | bash works without the repository.
compose_yml() {
    cat <<'COMPOSE'
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# OpnTerm server. install.sh writes this file and .env next to it; re-run
# install.sh to upgrade. Settings live in .env (keep it private: it holds
# OPNTERM_SECRET_KEY, which must never change once the server has users).
services:
  opnterm-server:
    image: ${OPNTERM_IMAGE:-ghcr.io/stevy2191/opnterm-server:${OPNTERM_VERSION:-latest}}
    env_file: .env
    environment:
      # Inside the container the server always listens on 8740 and keeps its
      # data in /data; OPNTERM_PORT in .env is the port published on the host.
      OPNTERM_PORT: "8740"
      OPNTERM_DATA: /data
      # Backups the server keeps locally go here; OPNTERM_BACKUP_DIR in .env is
      # the folder on the host (a mounted SMB or NFS share works).
      OPNTERM_BACKUP_DIR: /backups
    ports:
      - "${OPNTERM_PORT:-8740}:8740"
    volumes:
      # Both must be writable by uid 10001 (install.sh sets this up).
      - ./data:/data
      - ${OPNTERM_BACKUP_DIR:-./backups}:/backups
    restart: unless-stopped
    read_only: true
    tmpfs:
      - /tmp
    security_opt:
      - no-new-privileges:true
    cap_drop:
      - ALL
    healthcheck:
      test: ["CMD", "/usr/local/bin/opnterm-server", "--healthcheck"]
      interval: 10s
      timeout: 5s
      start_period: 10s
      retries: 3
COMPOSE
}

# The data directory, owned by the server's uid inside the container.
prepare_data() {
    local data=$1/data owner
    [[ -d $data ]] || mkdir -p "$data" 2>/dev/null || as_root mkdir -p "$data"
    owner=$(stat -c %u "$data" 2>/dev/null || stat -f %u "$data")
    if [[ $owner != "$SERVER_UID" ]]; then
        # Private to the server (while we still own it), then hand it over.
        chmod 700 "$data" 2>/dev/null || as_root chmod 700 "$data"
        as_root chown "$SERVER_UID:$SERVER_UID" "$data"
    fi
}

# prepare_backups DIR: the local backup folder (OPNTERM_BACKUP_DIR in .env,
# else DIR/backups), owned by the server's uid. Prints its path. On a mounted
# share chown may be refused: then say how to mount it instead.
prepare_backups() {
    local dir=$1 backups owner
    backups=$(env_get "$dir/.env" OPNTERM_BACKUP_DIR)
    backups=${backups:-$dir/backups}
    [[ $backups == /* ]] || backups=$dir/${backups#./}
    [[ -d $backups ]] || mkdir -p "$backups" 2>/dev/null || as_root mkdir -p "$backups"
    owner=$(stat -c %u "$backups" 2>/dev/null || stat -f %u "$backups")
    if [[ $owner != "$SERVER_UID" ]]; then
        if ! { chmod 700 "$backups" 2>/dev/null || as_root chmod 700 "$backups"; } ||
            ! as_root chown "$SERVER_UID:$SERVER_UID" "$backups"; then
            warn "could not hand $backups to uid $SERVER_UID. If it is a mounted share, mount it so uid $SERVER_UID can write (CIFS: uid=$SERVER_UID,gid=$SERVER_UID,dir_mode=0700,file_mode=0600)."
        fi
    fi
    printf '%s\n' "$backups"
}

# restore_backup DIR FILE: put a backup back into the install in DIR.
restore_backup() {
    local dir=$1 file=$2 env=$1/.env inside=.restore-input.obak ok=0 secret_file new_secret
    [[ -f $env && -f $dir/compose.yml ]] ||
        die "no OpnTerm server installed in $dir. Install it first (install.sh), then restore into it."
    [[ -f $file ]] || as_root test -f "$file" || die "no such backup file: $file"
    say "Stopping the server..."
    compose "$dir" stop "$SERVICE"
    # The container runs as uid $SERVER_UID and can only read its data dir.
    as_root install -m 600 -o "$SERVER_UID" -g "$SERVER_UID" "$file" "$dir/data/$inside"
    local run=(run --rm --no-deps -e OPNTERM_BACKUP_KEY)
    if [[ -n ${OPNTERM_BACKUP_KEY:-} ]]; then
        compose "$dir" "${run[@]}" -T "$SERVICE" restore --force "/data/$inside" && ok=1
    elif have_tty; then
        compose "$dir" "${run[@]}" "$SERVICE" restore --force "/data/$inside" </dev/tty && ok=1
    else
        say "No terminal to ask for the backup key on: set OPNTERM_BACKUP_KEY."
    fi
    as_root rm -f "$dir/data/$inside"
    if ((!ok)); then
        say "The restore did not finish; the server's data is unchanged. Starting it again."
        compose "$dir" up -d
        exit 1
    fi
    secret_file=$dir/data/restored-secret-key
    if as_root test -f "$secret_file"; then
        new_secret=$(as_root cat "$secret_file")
        (
            umask 077
            write_env "$env" "$(env_get "$env" OPNTERM_PUBLIC_URL)" "$new_secret" \
                "$(env_get "$env" OPNTERM_PORT)" "$(env_get "$env" OPNTERM_VERSION)" \
                "$(env_get "$env" OPNTERM_IMAGE)"
        )
        as_root rm -f "$secret_file"
        say "Put the backup's secret key in $env (it replaced the previous one)."
    fi
    compose "$dir" up -d
    wait_healthy "$dir" "$(env_get "$env" OPNTERM_PORT)"
    echo
    echo "Restored. Sign in from OpnTerm as before; the previous database is kept in $dir/data."
    echo "Backups do not hold the server sessions key: if this is a new machine, put the old"
    echo "OPNTERM_SESSIONS_KEY line in $env (then docker compose up -d) to keep server sessions"
    echo "working; with a new key, people trust it again and hand their hosts over again."
}

# -------------------------------------------------------------- health, info

# GET a URL with curl or wget; fails when neither works.
http_get() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsS --max-time 3 "$1" 2>/dev/null
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- --timeout=3 "$1" 2>/dev/null
    else
        return 1
    fi
}

wait_healthy() {
    local dir=$1 port=$2 cid health state restarts deadline=$((SECONDS + HEALTH_TIMEOUT))
    say "Waiting for the server to become healthy (up to ${HEALTH_TIMEOUT}s)..."
    while ((SECONDS < deadline)); do
        cid=$(compose "$dir" ps -aq "$SERVICE" 2>/dev/null | head -n 1) || cid=""
        if [[ -n $cid ]]; then
            read -r health state restarts < <("${DOCKER[@]}" inspect \
                -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}} {{.State.Status}} {{.RestartCount}}' \
                "$cid" 2>/dev/null || true) || true
            if [[ ${health:-} == healthy ]] || http_get "http://127.0.0.1:$port/healthz" >/dev/null; then
                return 0
            fi
            # A server that refuses its configuration exits at once: stop waiting.
            if [[ ${state:-} == exited || ${state:-} == dead ]] || ((${restarts:-0} >= 2)); then
                say "The server keeps stopping. Last log lines:"
                compose "$dir" logs --no-color --tail 50 "$SERVICE" >&2 || true
                exit 1
            fi
        fi
        sleep 2
    done
    say "The server did not become healthy in ${HEALTH_TIMEOUT}s. Last log lines:"
    compose "$dir" logs --no-color --tail 50 "$SERVICE" >&2 || true
    exit 1
}

# yes / no / unknown: does the server still wait for its first admin?
setup_needed() {
    local info
    if info=$(http_get "http://127.0.0.1:$1/v1/info"); then
        if [[ $info =~ \"setup_needed\":[[:space:]]*true ]]; then
            echo yes
        else
            echo no
        fi
    else
        echo unknown
    fi
}

setup_link() {
    compose "$1" logs --no-color --no-log-prefix "$SERVICE" 2>/dev/null |
        sed -n 's/^.*setup link: //p' | tail -n 1
}

this_host() {
    hostname -f 2>/dev/null || hostname 2>/dev/null || echo "<this-host>"
}

# --------------------------------------------------------------------- main

main() {
    parse_args "$@"
    if ((!OPT_YES)) && ! have_tty; then
        die 2 "no terminal to ask questions on; run with --yes --url URL [--port N] [--dir PATH]"
    fi
    check_docker

    local dir url port secret version image env own_port="" upgrade=0
    dir=${OPT_DIR:-}
    if [[ -z $dir ]]; then
        if ((OPT_YES)); then
            dir=$DEFAULT_DIR
        else
            dir=$(ask "Install directory" "$DEFAULT_DIR")
        fi
    fi
    [[ $dir == /* ]] || dir=$PWD/$dir
    env=$dir/.env
    if [[ -d $dir ]]; then
        prepare_dir "$dir"
    fi

    if [[ -n $OPT_RESTORE ]]; then
        restore_backup "$dir" "$OPT_RESTORE"
        return 0
    fi

    if [[ -f $env ]]; then
        upgrade=1
        say "Found an existing install in $dir: upgrading it (data and secret key are kept)."
    fi

    # Public URL: --url, else the existing one, else ask.
    url=$OPT_URL
    if [[ -z $url ]]; then
        url=$(env_get "$env" OPNTERM_PUBLIC_URL)
        if [[ -n $url ]]; then
            url=$(normalize_url "$url") || url=""
        fi
        if ((OPT_YES)); then
            [[ -n $url ]] || die 2 "--yes needs --url on a first install"
        else
            url=$(ask_url "$url")
        fi
    fi
    if [[ $url == http://* ]]; then
        warn "$url is plain http://. Use it only on a trusted network; otherwise put the server behind https:// (for example Cloudflare Tunnel)."
    fi

    # Port: --port, else the existing one, else ask; then check it is free.
    port=$OPT_PORT
    if ((upgrade)); then
        own_port=$(env_get "$env" OPNTERM_PORT)
        if [[ -n $own_port && -f $dir/compose.yml ]] &&
            [[ -n $(compose "$dir" ps -q --status running "$SERVICE" 2>/dev/null) ]]; then
            : # our server is running and publishes own_port
        else
            own_port=""
        fi
    fi
    if [[ -z $port ]]; then
        port=$(env_get "$env" OPNTERM_PORT)
        valid_port "${port:-x}" || port=$DEFAULT_PORT
        ((OPT_YES)) || port=$(ask_port "$port")
    fi
    port=$(choose_port "$((10#$port))" "$own_port")

    # Secrets: never rotate an existing key (sealed TOTP secrets depend on it).
    secret=$(env_get "$env" OPNTERM_SECRET_KEY)
    if [[ -z $secret ]]; then
        secret=$(new_secret)
        say "Generated a new secret key."
    fi
    version=$(env_get "$env" OPNTERM_VERSION)
    version=${version:-${OPNTERM_VERSION:-latest}}
    image=${OPT_IMAGE:-$(env_get "$env" OPNTERM_IMAGE)}

    prepare_dir "$dir"
    (
        umask 077
        write_env "$env" "$url" "$secret" "$port" "$version" "$image" "$OPT_BACKUP_DIR"
        ensure_sessions_key "$env"
    )
    compose_yml >"$dir/compose.yml.new"
    mv -f "$dir/compose.yml.new" "$dir/compose.yml"
    prepare_data "$dir"
    local backups
    backups=$(prepare_backups "$dir")
    say "Wrote $dir/compose.yml and $dir/.env."

    if ((OPT_PULL)); then
        compose "$dir" pull "$SERVICE"
    fi
    compose "$dir" up -d --remove-orphans
    wait_healthy "$dir" "$port"

    local host link
    host=$(this_host)
    echo
    echo "OpnTerm server is running."
    echo "  Public URL: $url"
    echo "  On this host: http://$host:$port"
    case $(setup_needed "$port") in
        yes)
            link=$(setup_link "$dir")
            if [[ -n $link ]]; then
                echo "  Open this one-time link to create the admin account:"
                echo "  setup link: $link"
            else
                echo "  Find the one-time admin setup link with: ${COMPOSE[*]} --project-directory $dir logs $SERVICE | grep 'setup link'"
            fi
            ;;
        no)
            echo "  Server updated — open OpnTerm and sign in."
            ;;
        *)
            link=$(setup_link "$dir")
            if [[ -n $link ]]; then
                echo "  If no admin account exists yet, open this one-time link to create it:"
                echo "  setup link: $link"
            elif ((upgrade)); then
                echo "  Server updated — open OpnTerm and sign in."
            else
                echo "  If no admin account exists yet, find the one-time setup link with: ${COMPOSE[*]} --project-directory $dir logs $SERVICE | grep 'setup link'"
            fi
            ;;
    esac
    echo
    echo "Cloudflare Tunnel: point a public hostname at http://$host:$port"
    echo "(or http://localhost:$port when cloudflared runs on this host). WebSockets are on by default."
    echo "Backups: $backups. Turn them on in OpnTerm: Settings > Workspaces > Backups."
    echo "Re-run this script any time to upgrade; $dir/data and $dir/.env are kept."
}

if [[ ${OPNTERM_INSTALL_SOURCE_ONLY:-} == 1 ]]; then
    # Sourced by the tests: define the functions only.
    # shellcheck disable=SC2317 # the exit is reached only when executed, not sourced
    return 0 2>/dev/null || exit 0
fi
main "$@" </dev/null
