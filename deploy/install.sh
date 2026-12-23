#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# OpnTerm server installer.
#
#   curl -fsSL https://raw.githubusercontent.com/stevy2191/opnterm/main/deploy/install.sh | bash
#
# Checks for Docker and Compose (never installs them), asks where to install
# (opnterm/ in the current folder offered), how people will reach the server
# (your own reverse proxy, Caddy set up here with automatic HTTPS, or only your
# local network), the port, and only the follow-up questions that answer
# needs; shows what it will do and asks before writing anything. Then it
# writes compose.yml, .env and the opnterm-server helper (publishing tunnel
# ports, upgrades), starts the server, waits for its health check and prints
# the one-time admin setup link. Safe to re-run: it finds the existing install
# and upgrades it in place, keeps the data directory, .env with the secret
# keys and the published tunnel ports, and asks nothing unless --reconfigure.
# Everything else is set up in the app. Run with --help for the options.
#
# The whole script is functions until the last line, so a download cut short
# runs nothing.

set -euo pipefail

DEFAULT_DIR=/opt/opnterm # not readonly: the tests point it elsewhere
readonly DEFAULT_PORT=8740
readonly SERVER_UID=10001
readonly SERVICE=opnterm-server
readonly HEALTH_TIMEOUT=60

# Options (set by parse_args).
OPT_DIR=""
OPT_URL=""
OPT_PORT=""
OPT_IMAGE=""
OPT_VERSION=""
OPT_YES=0
OPT_PULL=1
OPT_BACKUP_DIR=""
OPT_BACKUP=1
OPT_RESTORE=""
OPT_PROXY=""
OPT_DOMAIN=""
OPT_PUBLISH=""
OPT_ADVANCED=0
OPT_RECONFIGURE=0
OPT_TRUSTED=""
OPT_DISCOVERY=""
OPT_CAPTURE=""
OPT_ADMIN_USER=""
OPT_ADMIN_EMAIL=""

# The ports the server's tunnels listen on inside the container when
# OPNTERM_TUNNELS_PORTS is not set (never published on this host).
readonly DEFAULT_TUNNEL_PORTS=20000-20999
readonly DEFAULT_PUBLISH_PORTS=21100-21109

# The helper written next to compose.yml, and where it is linked so that
# "opnterm-server publish 5432" works from anywhere (the desktop app owns the
# name "opnterm").
readonly HELPER=opnterm-server
HELPER_LINK=${OPNTERM_HELPER_LINK:-/usr/local/bin/opnterm-server}

# Docker and Compose commands (set by check_docker; may be prefixed by sudo).
DOCKER=(docker)
COMPOSE=(docker compose)

usage() {
    cat <<'USAGE'
Install or upgrade the OpnTerm server (Docker).

Usage: install.sh [options]

Asked on a first install unless given (nothing is written before you confirm):
  --dir PATH    install folder (offered: opnterm/ in the current folder; with
                --yes the default is /opt/opnterm). An existing install is
                found by itself: its folder is used and upgraded
  --proxy own|caddy|local
                how people reach the server: own = through your own reverse
                proxy (Nginx Proxy Manager, Traefik, Cloudflare Tunnel, ...),
                which does HTTPS (the default with --yes); caddy = run Caddy
                here with automatic HTTPS for --domain (needs ports 80 and 443
                and the domain's DNS pointing here); local = plain HTTP on
                your local network only (http is the same)
  --url URL     public address of the server, e.g. https://term.example.net
  --domain NAME domain for --proxy caddy, e.g. term.example.net
  --port N      port for the server on this machine (default 8740, or the
                next free one; with Caddy asked only with --advanced)
  --discovery-network host|bridge
                host = let network discovery see this network fully: the
                server runs with host networking (Linux), so scans find MAC
                addresses, manufacturers and Bonjour names, but server
                tunnels can not be published on this machine; bridge =
                Docker's own network (the default): scans find addresses,
                ports and some names
  --capture yes|no
                (never asked, default no) with host networking: also listen
                for ARP and DHCP between scans. It only adds to devices a
                scan already found. Its small capture helper needs the
                NET_RAW right, and the container loses no-new-privileges
  --admin-user NAME, --admin-email ADDRESS
                the admin account, made once the server runs: you sign in on
                its web page with the user name (letters, digits, . _ -) or
                the email and a temporary password shown at the end, then
                choose your master password. Without them (and with --yes)
                the installer prints a one-time setup link instead

Defaults, asked only with --advanced:
  --trusted-proxies LIST|docker|private
                with your own proxy: which addresses the server takes a
                visitor's address from (X-Forwarded-For), for its per-visitor
                sign-in limits. private (the default) trusts any private
                address: fine when your proxy is on your own network. LIST
                is the proxy's IP or CIDR (comma-separated), so that nobody
                else on your network can claim another address; docker finds
                the gateway of the server's Docker network (a proxy in Docker
                on this machine). Written as OPNTERM_TRUSTED_PROXIES
  --advanced    also ask which proxy addresses to trust (and the port on
                upgrades and with Caddy)

Other options:
  --yes         non-interactive: take the options above, ask nothing
                (needs --url on a first install with your own proxy)
  --reconfigure on an existing install, ask the questions again (the current
                answers are the defaults)
  --image REF   run this image instead of ghcr.io/stevy2191/opnterm-server
  --version X.Y.Z|latest
                the release to run. Without it a first install runs the
                newest release, and an upgrade moves to the newest release
                (never back to an older one)
  --no-pull     do not pull the image (use one that is already local)
  --no-backup   upgrade without the backup made first (data/, .env and
                compose.yml in <install dir>/backups; "opnterm-server
                rollback" goes back to it)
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
  --publish-ports RANGE|none
                (older installs) ports of this host for published tunnels;
                use "opnterm-server publish" instead
  -h, --help    show this help

Re-running upgrades in place: data/, .env (with the secret keys) and the
published tunnel ports are kept, and settings not given on the command line
keep their values. Publishing a tunnel on a port of this machine:
"opnterm-server publish PORT" (run "opnterm-server help"). Everything else is
set up as the admin on its web page or in the OpnTerm app (Settings).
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
            --dir | --url | --port | --image | --version | --backup-dir | --restore | --proxy | --domain | --publish-ports | --trusted-proxies | --discovery-network | --capture | --admin-user | --admin-email)
                [[ $# -ge 2 && -n $2 ]] || die 2 "$1 needs a value (see --help)"
                case $1 in
                    --dir) OPT_DIR=$2 ;;
                    --url) OPT_URL=$2 ;;
                    --port) OPT_PORT=$2 ;;
                    --image) OPT_IMAGE=$2 ;;
                    --version) OPT_VERSION=${2#v} ;;
                    --backup-dir) OPT_BACKUP_DIR=$2 ;;
                    --restore) OPT_RESTORE=$2 ;;
                    --proxy) OPT_PROXY=$2 ;;
                    --domain) OPT_DOMAIN=$2 ;;
                    --publish-ports) OPT_PUBLISH=$2 ;;
                    --trusted-proxies) OPT_TRUSTED=$2 ;;
                    --discovery-network) OPT_DISCOVERY=$2 ;;
                    --capture) OPT_CAPTURE=$2 ;;
                    --admin-user) OPT_ADMIN_USER=$2 ;;
                    --admin-email) OPT_ADMIN_EMAIL=$2 ;;
                esac
                shift 2
                ;;
            --dir=* | --url=* | --port=* | --image=* | --version=* | --backup-dir=* | --restore=* | --proxy=* | --domain=* | --publish-ports=* | --trusted-proxies=* | --discovery-network=* | --capture=* | --admin-user=* | --admin-email=*)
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
            --no-backup)
                OPT_BACKUP=0
                shift
                ;;
            --advanced)
                OPT_ADVANCED=1
                shift
                ;;
            --reconfigure)
                OPT_RECONFIGURE=1
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) die 2 "unknown option: $1 (see --help)" ;;
        esac
    done
    if [[ -n $OPT_VERSION && $OPT_VERSION != latest && ! $OPT_VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
        die 2 "--version must be a release like 0.6.2 (or latest), got '$OPT_VERSION'"
    fi
    if [[ -n $OPT_PORT ]]; then
        valid_port "$OPT_PORT" || die 2 "--port must be a number from 1 to 65535, got '$OPT_PORT'"
    fi
    if [[ -n $OPT_URL ]]; then
        OPT_URL=$(normalize_url "$OPT_URL") || die 2 "$(url_help)"
    fi
    case $OPT_PROXY in
        "" | own | caddy | http) ;;
        local) OPT_PROXY=http ;;
        *) die 2 "--proxy must be own, caddy or local, got '$OPT_PROXY'" ;;
    esac
    case $OPT_DISCOVERY in
        "" | host | bridge) ;;
        *) die 2 "--discovery-network must be host or bridge, got '$OPT_DISCOVERY'" ;;
    esac
    case $OPT_CAPTURE in
        "" | yes | no) ;;
        *) die 2 "--capture must be yes or no, got '$OPT_CAPTURE'" ;;
    esac
    if [[ $OPT_CAPTURE == yes && $OPT_DISCOVERY == bridge ]]; then
        die 2 "--capture yes needs --discovery-network host"
    fi
    case $OPT_TRUSTED in
        "" | docker | private) ;;
        *)
            OPT_TRUSTED=$(normalize_cidrs "$OPT_TRUSTED") ||
                die 2 "--trusted-proxies must be IPs or CIDRs separated by commas (e.g. 192.168.1.20 or 172.18.0.0/16), docker or private"
            ;;
    esac
    if [[ -n $OPT_DOMAIN ]]; then
        valid_domain "$OPT_DOMAIN" || die 2 "--domain must be a domain name like term.example.net, got '$OPT_DOMAIN'"
    fi
    if [[ -n $OPT_PUBLISH && $OPT_PUBLISH != none ]]; then
        valid_range "$OPT_PUBLISH" ||
            die 2 "--publish-ports must be none or a range like $DEFAULT_PUBLISH_PORTS (1024 or above, at most 100 ports), got '$OPT_PUBLISH'"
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

# A domain name with at least one dot (what Caddy gets a certificate for).
valid_domain() {
    local label='[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?'
    [[ ${#1} -le 253 && $1 =~ ^$label(\.$label)+$ ]]
}

# A port range "A-B" or one port, 1024 or above, at most 100 ports.
valid_range() {
    [[ $1 =~ ^([0-9]{4,5})(-([0-9]{4,5}))?$ ]] || return 1
    local lo=$((10#${BASH_REMATCH[1]})) hi=$((10#${BASH_REMATCH[3]:-${BASH_REMATCH[1]}}))
    ((lo >= 1024 && hi <= 65535 && lo <= hi && hi - lo < 100))
}

# ranges_overlap A B: two ranges ("A-B" or one port) share a port.
ranges_overlap() {
    local a=$1 b=$2
    [[ $a == *-* ]] || a=$a-$a
    [[ $b == *-* ]] || b=$b-$b
    ((10#${a%-*} <= 10#${b#*-} && 10#${b%-*} <= 10#${a#*-}))
}

# One IPv4 or IPv6 address, optionally with a /prefix.
valid_cidr() {
    local ip=${1%/*} bits="" o
    if [[ $1 == */* ]]; then
        bits=${1#*/}
        [[ $bits =~ ^[0-9]{1,3}$ ]] || return 1
    fi
    if [[ $ip =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]]; then
        for o in "${BASH_REMATCH[@]:1}"; do
            ((10#$o <= 255)) || return 1
        done
        [[ -z $bits ]] || ((10#$bits <= 32))
    elif [[ $ip == *:* && $ip =~ ^[0-9A-Fa-f:.]{2,45}$ ]]; then
        [[ -z $bits ]] || ((10#$bits <= 128))
    else
        return 1
    fi
}

# Print a comma/space-separated list of IPs or CIDRs as "a,b", or fail.
normalize_cidrs() {
    local item out=() items
    read -r -a items <<<"${1//,/ }"
    ((${#items[@]} > 0)) || return 1
    for item in "${items[@]}"; do
        valid_cidr "$item" || return 1
        out+=("$item")
    done
    local IFS=,
    printf '%s\n' "${out[*]}"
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

# confirm "Question": yes unless the answer starts with n.
confirm() {
    local answer
    answer=$(ask "$1 [Y/n]" "")
    [[ $answer != [nN]* ]]
}

# ask_https_url default: the public https:// address behind your own proxy.
ask_https_url() {
    local default=$1 url
    [[ $default == https://* ]] || default=""
    while true; do
        url=$(ask "Public address people will open (e.g. https://term.example.net)" "$default")
        if url=$(normalize_url "$url") && [[ $url == https://* ]]; then
            printf '%s\n' "$url"
            return 0
        fi
        say "Enter the https:// address your proxy serves, e.g. https://term.example.net."
        say "(For plain HTTP on your own network, run the installer again and choose 3.)"
    done
}

# abs_dir PATH: PATH made absolute (relative to the current folder; ~ is
# the home folder), without a trailing slash.
abs_dir() {
    local d=$1
    # shellcheck disable=SC2088 # a literal ~ typed at the prompt
    if [[ $d == "~" || $d == "~/"* ]]; then
        d=$HOME${d:1}
    fi
    [[ $d == /* ]] || d=$PWD/$d
    # Drop "." and empty parts, and ".." with the part before it.
    local part parts out=() IFS=/
    read -ra parts <<<"$d"
    for part in "${parts[@]}"; do
        case $part in
            "" | .) ;;
            ..) ((${#out[@]} == 0)) || unset 'out[${#out[@]}-1]' ;;
            *) out+=("$part") ;;
        esac
    done
    printf '/%s\n' "${out[*]}"
}

# is_install DIR: DIR holds an OpnTerm server install (its .env has our keys).
is_install() {
    [[ -f $1/.env ]] && grep -q '^OPNTERM_' "$1/.env" 2>/dev/null
}

# dir_problem DIR: why DIR can't take the install, or nothing. An OpnTerm
# install there is fine (it is upgraded); another app's compose file or .env
# is not, since ours would replace them.
dir_problem() {
    local dir=$1 f
    if [[ $dir == / ]]; then
        echo "/ is not a folder to install into; use a folder of its own, e.g. /opt/opnterm"
        return 0
    fi
    is_install "$dir" && return 0
    for f in compose.yml compose.yaml docker-compose.yml docker-compose.yaml .env; do
        if [[ -e $dir/$f ]]; then
            echo "$dir already has a $f of another app, which the install would replace; use a folder of its own, e.g. $dir/opnterm"
            return 0
        fi
    done
}

# find_install: the folder of an existing install, if one is found: the
# folder Docker Compose ran our server from, the default folder, the current
# folder or its opnterm/ subfolder.
find_install() {
    local d
    while IFS= read -r d; do
        if [[ -n $d ]] && is_install "$d"; then
            printf '%s\n' "$d"
            return 0
        fi
    done < <(
        "${DOCKER[@]}" ps -a --filter "label=com.docker.compose.service=$SERVICE" \
            --format '{{.Label "com.docker.compose.project.working_dir"}}' 2>/dev/null || true
        printf '%s\n' "$DEFAULT_DIR" "$PWD" "$PWD/opnterm"
    )
    return 1
}

# suggest_dir: the folder offered on a first install: opnterm/ in the
# current folder (the current folder itself when it is named opnterm), or
# the default folder when run from / .
suggest_dir() {
    if [[ $PWD == / ]]; then
        printf '%s\n' "$DEFAULT_DIR"
    elif [[ ${PWD##*/} == opnterm ]]; then
        printf '%s\n' "$PWD"
    else
        printf '%s\n' "$PWD/opnterm"
    fi
}

# ask_dir default: the install folder, absolute, one that can take it.
ask_dir() {
    local default=$1 dir problem
    while true; do
        dir=$(ask "Install folder" "$default")
        dir=$(abs_dir "$dir")
        problem=$(dir_problem "$dir")
        if [[ -z $problem ]]; then
            printf '%s\n' "$dir"
            return 0
        fi
        say "$problem."
    done
}

# ask_proxy current: how people reach the server (own, caddy or http).
ask_proxy() {
    local answer default=1
    case ${1:-} in
        caddy) default=2 ;;
        http) default=3 ;;
    esac
    say ""
    say "How will people reach this server?"
    say "  1) Through my own reverse proxy (Nginx Proxy Manager, Traefik, Cloudflare Tunnel, ...)"
    say "  2) Set up HTTPS for me (Caddy; needs a domain pointing here and ports 80 and 443)"
    say "  3) Only on my local network (plain HTTP)"
    while true; do
        answer=$(ask "Choice" "$default")
        case $answer in
            1) echo own && return 0 ;;
            2) echo caddy && return 0 ;;
            3) echo http && return 0 ;;
        esac
        say "Enter 1, 2 or 3."
    done
}

# ask_discovery DEFAULT(host|bridge) -> host or bridge
ask_discovery() {
    local answer default=2
    [[ ${1:-} != host ]] || default=1
    say ""
    say "Let discovery see this network fully?"
    say "  1) Yes: run the server with host networking (Linux), so scans find MAC addresses,"
    say "     manufacturers and Bonjour names. This machine's firewall then applies to the"
    say "     server's port, and tunnels can then not be published"
    say "  2) No: keep it on Docker's own network (scans find addresses, ports and some names)"
    while true; do
        answer=$(ask "Choice" "$default") || return 1
        case $answer in
            1) echo host && return 0 ;;
            2) echo bridge && return 0 ;;
        esac
        say "Enter 1 or 2."
    done
}

ask_domain() {
    local default=$1 domain
    while true; do
        domain=$(ask "Domain for this server (its DNS must point here), e.g. term.example.net" "$default")
        if valid_domain "$domain"; then
            printf '%s\n' "$domain"
            return 0
        fi
        say "Enter a domain name like term.example.net."
    done
}

# ask_trusted current: where your proxy connects from. Prints a CIDR list,
# docker (find the Docker network's gateway) or private (the server's default).
ask_trusted() {
    local current=$1 answer default=1 cidrs
    [[ -z $current ]] || default=2
    say ""
    say "The server limits sign-in attempts per visitor address. Behind a proxy every request"
    say "comes from the proxy, so the server takes the visitor's address from the proxy's"
    say "headers, but only from the addresses you trust here. Where does your proxy run?"
    say "  1) In Docker on this machine (trust the gateway of the server's Docker network)"
    say "  2) Somewhere else: I'll enter its IP address${current:+ (now: $current)}"
    say "  3) Don't know: trust any private address (anyone on your network could fake theirs)"
    while true; do
        answer=$(ask "Choice" "$default")
        case $answer in
            1) echo docker && return 0 ;;
            3) echo private && return 0 ;;
            2)
                while true; do
                    cidrs=$(ask "Proxy's IP address or CIDR (several: comma-separated)" "$current")
                    if cidrs=$(normalize_cidrs "$cidrs"); then
                        printf '%s\n' "$cidrs"
                        return 0
                    fi
                    say "Enter an IP address like 192.168.1.20, or a CIDR like 192.168.1.0/24."
                done
                ;;
        esac
        say "Enter 1, 2 or 3."
    done
}

ask_port() {
    local default=$1 port
    while true; do
        port=$(ask "Port for the server on this machine" "$default")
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

# range_in_use RANGE: succeeds when a port of it is taken, printing which.
range_in_use() {
    local range=$1 used p
    [[ $range == *-* ]] || range=$range-$range
    used=$(used_ports)
    for ((p = 10#${range%-*}; p <= 10#${range#*-}; p++)); do
        if grep -qx "$p" <<<"$used"; then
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
    env -u OPNTERM_PORT -u OPNTERM_IMAGE -u OPNTERM_PINNED -u OPNTERM_VERSION -u OPNTERM_BACKUP_DIR \
        -u OPNTERM_HTTP_BIND -u COMPOSE_PROFILES \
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

# env_has FILE KEY: the file has a KEY= line (even with an empty value).
env_has() {
    [[ -r $1 ]] && grep -qE "^$2=" "$1"
}

# env_set FILE KEY VALUE: set KEY=VALUE in an env file (0600), replacing any
# KEY= lines.
env_set() {
    local file=$1 key=$2 value=$3 tmp
    tmp=$(mktemp "$file.XXXXXX")
    chmod 600 "$tmp"
    {
        grep -vE "^$key=" "$file" 2>/dev/null || true
        printf '%s=%s\n' "$key" "$value"
    } >"$tmp"
    mv -f "$tmp" "$file"
}

# env_unset FILE KEY: remove KEY= lines (an empty value is not the same: an
# empty OPNTERM_TRUSTED_PROXIES trusts no proxy at all).
env_unset() {
    local file=$1 key=$2 tmp
    env_has "$file" "$key" || return 0
    tmp=$(mktemp "$file.XXXXXX")
    chmod 600 "$tmp"
    grep -vE "^$key=" "$file" >"$tmp" || true
    mv -f "$tmp" "$file"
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

# The release signing key (packaging/release-signing.pub; a test checks it).
RELEASE_PUBKEY=RWT7zTzCeDI2lrmdBvKX+EhIRoCP8zyHivcaZ+pRyGZYNYj9wxlnbOIg
RELEASE_FILES=https://github.com/stevy2191/opnterm/releases/download
IMAGE_REPO=ghcr.io/stevy2191/opnterm-server

# release_digest VERSION|latest: the image digest (sha256:...) from the
# release's signed server-image.json (#120), checked with minisign against the
# release key; prints it. Fails, printing nothing, when minisign or curl is
# missing, the release has no signed manifest (releases before 0.6.2), or the
# signature, release or digest does not check out: the caller then runs the
# tag as before and says so.
# latest_release: the newest release's version (X.Y.Z), from GitHub.
latest_release() {
    local v
    command -v curl >/dev/null 2>&1 || return 1
    v=$(curl -fsSL --proto '=https' --max-time 15 -o /dev/null -w '%{url_effective}' \
        https://github.com/stevy2191/opnterm/releases/latest 2>/dev/null) || return 1
    v=${v##*/v}
    [[ $v =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || return 1
    printf '%s' "$v"
}

# newer_version A B: A is a newer X.Y.Z than B.
newer_version() {
    [[ $1 != "$2" ]] && [[ $(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1) == "$1" ]]
}

release_digest() {
    local v=$1 tmp f out d
    command -v minisign >/dev/null 2>&1 && command -v curl >/dev/null 2>&1 || return 1
    if [[ $v == latest ]]; then
        v=$(latest_release) || return 1
    fi
    [[ $v =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || return 1
    tmp=$(mktemp -d) || return 1
    for f in server-image.json server-image.json.minisig; do
        curl -fsSL --proto '=https' --max-time 30 --max-filesize 65536 -o "$tmp/$f" "$RELEASE_FILES/v$v/$f" 2>/dev/null || {
            rm -rf "$tmp"
            return 1
        }
    done
    # The signature covers the manifest and its trusted comment, which names
    # this release: another release's signed manifest does not pass.
    if ! out=$(minisign -V -P "$RELEASE_PUBKEY" -m "$tmp/server-image.json" -x "$tmp/server-image.json.minisig" 2>/dev/null) ||
        ! printf '%s\n' "$out" | grep -qx "Trusted comment: opnterm-release v$v"; then
        rm -rf "$tmp"
        return 1
    fi
    d=$(sed -n 's/^ *"digest": *"\(sha256:[0-9a-f]\{64\}\)",\{0,1\}$/\1/p' "$tmp/server-image.json" | head -n 1)
    grep -qE "^ *\"version\": *\"$v\"" "$tmp/server-image.json" || d=""
    rm -rf "$tmp"
    [[ -n $d ]] || return 1
    printf '%s' "$d"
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
            local skip='OPNTERM_PUBLIC_URL|OPNTERM_SECRET_KEY|OPNTERM_PORT|OPNTERM_VERSION|OPNTERM_IMAGE|OPNTERM_PINNED'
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

# compose_yml [RANGE [NETWORK [CAPTURE]]]: the compose file. Without RANGE,
# with NETWORK bridge (or none) and no CAPTURE identical to
# deploy/compose.yml (a test checks this), so curl | bash works without the
# repository; with RANGE it also publishes those ports for tunnels (the
# helper writes the same lines; a test checks that too). NETWORK host runs
# the server (and Caddy) with host networking for network discovery: no
# ports are published, the server listens on OPNTERM_PORT of this machine
# (on OPNTERM_HTTP_BIND) and tunnels on 127.0.0.1 only; published tunnels
# need Docker's network. CAPTURE yes adds NET_RAW for the capture helper,
# whose file capability no-new-privileges would refuse.
compose_yml() {
    compose_base | awk -v r="${1:-}" -v host="${2:-}" -v cap="${3:-}" '
        /^  [a-z]/ { svc = $1 }
        host == "host" && /^    ports:$/ {
            skip = 1
            if (svc == "opnterm-server:") {
                print "    # Host networking (install.sh: \"Let discovery see this network fully\"):"
                print "    # the server listens on OPNTERM_PORT of this machine itself."
            } else {
                print "    # Host networking, as the server: Caddy reaches it on 127.0.0.1."
            }
            print "    network_mode: host"
            next
        }
        skip && /^      / { next }
        { skip = 0 }
        host == "host" && index($0, "# Inside the container the server always listens on 8740") { next }
        host == "host" && index($0, "# data in /data; OPNTERM_PORT in .env is the port published") {
            print "      # The server keeps its data in /data and listens on OPNTERM_PORT, on"
            print "      # OPNTERM_HTTP_BIND (127.0.0.1 behind the bundled Caddy)."
            next
        }
        host == "host" && index($0, "OPNTERM_PORT: \"8740\"") {
            print "      OPNTERM_PORT: \"${OPNTERM_PORT:-8740}\""
            print "      OPNTERM_BIND: \"${OPNTERM_HTTP_BIND:-0.0.0.0}\""
            print "      OPNTERM_DISCOVERY_NETWORK: host"
            print "      # Tunnels listen on this machine itself: on 127.0.0.1 only."
            print "      OPNTERM_TUNNELS_LOOPBACK_ONLY: \"true\""
            next
        }
        cap == "yes" && svc == "opnterm-server:" && /^    security_opt:$/ {
            getline
            print "    # Passive capture (install.sh): the capture helper gets NET_RAW from a file"
            print "    # capability, which no-new-privileges would refuse. The server has none."
            next
        }
        cap == "yes" && svc == "opnterm-server:" && /^      - ALL$/ {
            print
            print "    cap_add:"
            print "      - NET_RAW"
            next
        }
        cap == "yes" && index($0, "OPNTERM_BACKUP_DIR: /backups") {
            print
            print "      OPNTERM_DISCOVERY_CAPTURE: \"true\""
            next
        }
        { print }
        r != "" && host != "host" && index($0, "OPNTERM_PORT:-8740}:8740") {
            print "      # Tunnels an admin publishes (OPNTERM_TUNNELS_PUBLISHED_PORTS in .env;"
            print "      # \"opnterm-server publish\" writes this line). Nothing listens until then."
            print "      - \"" r ":" r "\""
        }'
}

compose_base() {
    cat <<'COMPOSE'
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# OpnTerm server. install.sh writes this file and .env next to it; re-run
# install.sh to upgrade (edits here are lost then). Settings live in .env (keep
# it private: it holds OPNTERM_SECRET_KEY, which must never change once the
# server has users); most are set in its Settings instead.
services:
  opnterm-server:
    image: ${OPNTERM_IMAGE:-${OPNTERM_PINNED:-ghcr.io/stevy2191/opnterm-server:${OPNTERM_VERSION:-latest}}}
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
      # OPNTERM_HTTP_BIND is 127.0.0.1 behind the bundled Caddy, so the server
      # is reached only through Caddy's HTTPS.
      - "${OPNTERM_HTTP_BIND:-0.0.0.0}:${OPNTERM_PORT:-8740}:8740"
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

  # HTTPS in front of the server, with a Let's Encrypt certificate for the
  # domain in ./Caddyfile. Runs only with COMPOSE_PROFILES=caddy in .env
  # (install.sh: "Set up Caddy here"). WebSockets pass through by themselves.
  caddy:
    image: caddy:2-alpine
    profiles: ["caddy"]
    depends_on:
      opnterm-server:
        condition: service_healthy
    ports:
      - "80:80"
      - "443:443"
      - "443:443/udp"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy_data:/data
      - caddy_config:/config
    restart: unless-stopped
    security_opt:
      - no-new-privileges:true
    cap_drop:
      - ALL
    cap_add:
      - NET_BIND_SERVICE

volumes:
  # Caddy's certificates and state.
  caddy_data:
  caddy_config:
COMPOSE
}

# caddyfile DOMAIN [UPSTREAM]: the Caddyfile for the bundled Caddy; UPSTREAM
# is 127.0.0.1:PORT with host networking.
caddyfile() {
    cat <<CADDY
# Written by install.sh (re-run it to change the domain). Caddy gets and renews
# a Let's Encrypt certificate for this domain by itself.
$1 {
    reverse_proxy ${2:-opnterm-server:8740}
}
CADDY
}

# helper_script: the opnterm-server helper written next to compose.yml. It
# publishes server tunnels on ports of this machine (Docker can't from inside
# the container), lists them, shows the status and upgrades.
helper_script() {
    cat <<'HELPER'
#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# opnterm-server: manage the OpnTerm server installed in this folder. Written
# by install.sh next to compose.yml and .env (re-running install.sh rewrites
# it). Docker can publish a port of this machine only from outside the
# container, so publishing server tunnels on ports is done here.
# Run "opnterm-server help".

set -euo pipefail

INSTALLER_URL=https://raw.githubusercontent.com/stevy2191/opnterm/main/deploy/install.sh
DEFAULT_TUNNEL_PORTS=20000-20999
MAX_PORTS=100
SERVICE=opnterm-server

SELF=$(readlink -f "${BASH_SOURCE[0]}" 2>/dev/null || printf '%s' "${BASH_SOURCE[0]}")
DIR=$(cd "$(dirname "$SELF")" && pwd)
ENV=$DIR/.env
YML=$DIR/compose.yml
DOCKER=(docker)
COMPOSE=(docker compose)
LO=0
HI=0

usage() {
    cat <<USAGE
Manage the OpnTerm server in $DIR.

Usage: opnterm-server COMMAND

  publish PORT|A-B   let server tunnels be published on these ports of this
                     machine (1024 or above, at most $MAX_PORTS), then restart
                     the server
  unpublish PORT|A-B|all
                     stop publishing these ports, then restart the server
  ports              list the published ports
  status             show the server's state, address and ports
  reset-admin-password
                     a new temporary password for the admin account the
                     installer made, while it waits for its first sign-in
  upgrade [OPTIONS]  back up, then upgrade the server: runs the installer again
                     with --yes
                     (OPTIONS go to it, e.g. --reconfigure without --yes)
  apply-update       carry out an update an admin asked for on the web page
                     (run by the opnterm-update systemd unit): backup, pull,
                     restart
  rollback [FILE] [--yes]
                     go back to before the last update: its version and its
                     data (or FILE, an opnterm-pre-update-*.tar.gz in the
                     backups folder)
  help               show this help

The server takes one range of published ports, so publishing a port away from
the range widens it: the ports between are mapped too, and nothing listens on
a port until a tunnel is published on it in OpnTerm (Settings > Workspaces,
Tunnels on the server). Restarting the server takes a few seconds.
USAGE
}

say() { printf '%s\n' "$*" >&2; }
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

# env_set FILE KEY VALUE: set KEY=VALUE (the file stays 0600).
env_set() {
    local file=$1 key=$2 value=$3 tmp
    tmp=$(mktemp "$file.XXXXXX")
    chmod 600 "$tmp"
    {
        grep -vE "^$key=" "$file" 2>/dev/null || true
        printf '%s=%s\n' "$key" "$value"
    } >"$tmp"
    mv -f "$tmp" "$file"
}

# need_access r|w command args...: re-run with sudo when the server's files
# belong to another user.
need_access() {
    local mode=$1
    shift
    if [[ $mode == w ]] && [[ -w $ENV && -w $YML && -w $DIR ]]; then
        return 0
    fi
    if [[ $mode == r && -r $ENV ]]; then
        return 0
    fi
    if ((EUID != 0)) && command -v sudo >/dev/null 2>&1; then
        say "Running with sudo (the server's files in $DIR belong to another user)."
        exec sudo "$SELF" "$@"
    fi
    die "cannot $([[ $mode == w ]] && echo write || echo read) $ENV; run this as the user who installed the server, or as root"
}

setup_docker() {
    command -v docker >/dev/null 2>&1 || die "Docker is not installed"
    if docker info >/dev/null 2>&1; then
        DOCKER=(docker)
    elif command -v sudo >/dev/null 2>&1 && sudo docker info >/dev/null 2>&1; then
        DOCKER=(sudo docker)
    else
        die "cannot reach the Docker daemon (start Docker, or run this with sudo)"
    fi
    if "${DOCKER[@]}" compose version >/dev/null 2>&1; then
        COMPOSE=("${DOCKER[@]}" compose)
    elif command -v docker-compose >/dev/null 2>&1; then
        COMPOSE=(docker-compose)
        [[ ${DOCKER[0]} != sudo ]] || COMPOSE=(sudo docker-compose)
    else
        die "Docker Compose is not installed"
    fi
}

# .env decides the port, image and version, not same-named shell variables.
compose() {
    env -u OPNTERM_PORT -u OPNTERM_IMAGE -u OPNTERM_PINNED -u OPNTERM_VERSION -u OPNTERM_BACKUP_DIR \
        -u OPNTERM_HTTP_BIND -u COMPOSE_PROFILES \
        "${COMPOSE[@]}" --project-directory "$DIR" -f "$YML" "$@"
}

# TCP ports something on this machine listens on, or Docker publishes.
used_ports() {
    {
        if command -v ss >/dev/null 2>&1; then
            ss -ltn 2>/dev/null | tail -n +2 | awk '{ n = split($4, a, ":"); print a[n] }'
        elif command -v lsof >/dev/null 2>&1; then
            lsof -iTCP -sTCP:LISTEN -P -n 2>/dev/null | tail -n +2 | awk '{ n = split($9, a, ":"); print a[n] }'
        elif command -v netstat >/dev/null 2>&1; then
            netstat -ltn 2>/dev/null | awk '$1 ~ /^tcp/ { n = split($4, a, ":"); print a[n] }'
        fi
        "${DOCKER[@]}" ps --format '{{.Ports}}' 2>/dev/null | grep -oE ':[0-9]+->' | tr -d ':>-' || true
        "${DOCKER[@]}" ps --format '{{.Ports}}' 2>/dev/null | grep -oE ':[0-9]+-[0-9]+->' | tr -d ':>' |
            while IFS=- read -r lo hi _; do seq "$lo" "$hi"; done || true
    } | { grep -E '^[0-9]+$' || true; } | sort -un
}

# parse_ports "P" or "A-B": sets LO and HI, or fails.
parse_ports() {
    [[ $1 =~ ^([0-9]{1,5})(-([0-9]{1,5}))?$ ]] || return 1
    LO=$((10#${BASH_REMATCH[1]}))
    HI=$((10#${BASH_REMATCH[3]:-${BASH_REMATCH[1]}}))
    ((LO >= 1024 && HI <= 65535 && LO <= HI))
}

# fmt LO HI: "LO" or "LO-HI".
fmt() {
    if (($1 == $2)); then
        printf '%s\n' "$1"
    else
        printf '%s-%s\n' "$1" "$2"
    fi
}

# compose_with RANGE: compose.yml mapping RANGE (none when empty), as
# install.sh writes it.
compose_with() {
    awk -v r="$1" '
        skip > 0 { skip--; next }
        index($0, "# Tunnels an admin publishes (") { skip = 2; next }
        { print }
        r != "" && index($0, "OPNTERM_PORT:-8740}:8740") {
            print "      # Tunnels an admin publishes (OPNTERM_TUNNELS_PUBLISHED_PORTS in .env;"
            print "      # \"opnterm-server publish\" writes this line). Nothing listens until then."
            print "      - \"" r ":" r "\""
        }' "$YML"
}

mapped() { [[ -n $1 ]] && grep -qF -- "- \"$1:$1\"" "$YML"; }

# apply RANGE: record and map RANGE (or nothing), then restart the server.
apply() {
    local range=$1
    compose_with "$range" >"$YML.new"
    mv -f "$YML.new" "$YML"
    env_set "$ENV" OPNTERM_TUNNELS_PUBLISHED_PORTS "$range"
    say "Restarting the server..."
    compose up -d >&2
}

published() {
    local cur
    cur=$(env_get "$ENV" OPNTERM_TUNNELS_PUBLISHED_PORTS)
    if [[ -n $cur ]] && ! parse_ports "$cur"; then
        die "OPNTERM_TUNNELS_PUBLISHED_PORTS in $ENV is not a port or a range: '$cur'"
    fi
    printf '%s\n' "$cur"
}

cmd_publish() {
    [[ $# -eq 1 ]] || die 2 "usage: opnterm-server publish PORT|A-B"
    if grep -q '^    network_mode: host$' "$YML"; then
        die 2 "the server runs with host networking (for network discovery), so tunnels listen on 127.0.0.1 of this machine and are not published. To publish them, re-run install.sh --reconfigure and keep discovery on Docker's network."
    fi
    parse_ports "$1" || die 2 "'$1' is not a port or a range like 21100-21109 (1024 to 65535)"
    local lo=$LO hi=$HI cur clo=0 chi=-1 nlo nhi range p port tunnels used
    cur=$(published)
    if [[ -n $cur ]]; then
        parse_ports "$cur"
        clo=$LO chi=$HI
        nlo=$((lo < clo ? lo : clo))
        nhi=$((hi > chi ? hi : chi))
    else
        nlo=$lo nhi=$hi
    fi
    range=$(fmt "$nlo" "$nhi")
    if [[ $range == "$cur" ]] && mapped "$cur"; then
        say "Ports $(fmt "$lo" "$hi") are already published (published: $cur)."
        return 0
    fi
    if ((nhi - nlo + 1 > MAX_PORTS)); then
        die 2 "that would publish $range, $((nhi - nlo + 1)) ports; at most $MAX_PORTS. The server takes one range, so choose ports${cur:+ near $cur}."
    fi
    tunnels=$(env_get "$ENV" OPNTERM_TUNNELS_PORTS)
    tunnels=${tunnels:-$DEFAULT_TUNNEL_PORTS}
    if parse_ports "$tunnels" && ((nlo <= HI && LO <= nhi)); then
        die 2 "$range overlaps $tunnels, the ports the server's tunnels use inside Docker; choose ports outside them"
    fi
    port=$(env_get "$ENV" OPNTERM_PORT)
    for p in ${port:-8740} 8740; do
        if ((nlo <= p && p <= nhi)); then
            die 2 "$range includes port $p, which the server itself uses; choose other ports"
        fi
    done
    used=$(used_ports)
    mapped "$cur" || chi=-1 # not mapped yet: its ports must be free too
    for ((p = nlo; p <= nhi; p++)); do
        if ((p >= clo && p <= chi)); then
            continue
        fi
        if grep -qx "$p" <<<"$used"; then
            die 2 "port $p is already in use on this machine; choose another"
        fi
    done
    apply "$range"
    say ""
    say "Published: server tunnels can use ports $range of this machine."
    if [[ $range != "$(fmt "$lo" "$hi")" ]]; then
        say "(The server takes one range, so all of $range is mapped; nothing listens on a port"
        say "until a tunnel is published on it.)"
    fi
    say "Anyone who can reach these ports can use a published tunnel: firewall them unless"
    say "the service behind it has its own sign-in."
}

cmd_unpublish() {
    [[ $# -eq 1 ]] || die 2 "usage: opnterm-server unpublish PORT|A-B|all"
    local cur clo chi lo hi new
    cur=$(published)
    if [[ -z $cur ]]; then
        say "No ports are published."
        return 0
    fi
    parse_ports "$cur"
    clo=$LO chi=$HI
    if [[ $1 == all ]]; then
        new=""
    else
        parse_ports "$1" || die 2 "'$1' is not a port, a range like 21100-21109, or all"
        lo=$LO hi=$HI
        if ((hi < clo || lo > chi)); then
            say "$1 is not published (published: $cur)."
            return 0
        fi
        if ((lo <= clo && hi >= chi)); then
            new=""
        elif ((lo <= clo)); then
            new=$(fmt $((hi + 1)) "$chi")
        elif ((hi >= chi)); then
            new=$(fmt "$clo" $((lo - 1)))
        else
            die 2 "the server takes one range of published ports ($cur), so ports can only be taken off its ends: e.g. 'opnterm-server unpublish $(fmt "$lo" "$chi")', or 'opnterm-server unpublish all'"
        fi
    fi
    apply "$new"
    say ""
    if [[ -n $new ]]; then
        say "Unpublished. Still published: $new."
    else
        say "Unpublished. No ports are published now."
    fi
    say "A tunnel that was published on those ports is no longer reachable from outside."
}

cmd_ports() {
    local cur tunnels
    cur=$(published)
    tunnels=$(env_get "$ENV" OPNTERM_TUNNELS_PORTS)
    if [[ -n $cur ]]; then
        parse_ports "$cur"
        printf 'Published for server tunnels: %s (%s ports)\n' "$cur" $((HI - LO + 1))
        mapped "$cur" || say "Warning: compose.yml does not map them yet; run 'opnterm-server publish $cur'."
    else
        printf '%s\n' "No ports are published for server tunnels. Publish some with: opnterm-server publish PORT"
    fi
    printf 'Server: port %s\n' "$(env_get "$ENV" OPNTERM_PORT)"
    printf 'Tunnels not published listen on %s, inside Docker only.\n' "${tunnels:-$DEFAULT_TUNNEL_PORTS}"
}

cmd_status() {
    printf 'OpnTerm server in %s\n' "$DIR"
    printf 'Address: %s\n' "$(env_get "$ENV" OPNTERM_PUBLIC_URL)"
    cmd_ports
    echo
    compose ps
}

# ----- updates asked for on the web page -----

UPDATE_DIR=$DIR/data/update
RECORD=$DIR/.before-update
KEEP_PRE_UPDATE=5

# Where backups from before an update go: DIR/backups on this machine, even
# when OPNTERM_BACKUP_DIR points the server's own backups at a share. They are
# not encrypted (they hold .env with the secret key), so they stay local and
# private (0600, in a 0700 folder).
backups_dir() {
    printf '%s' "$DIR/backups"
}

# update_status STATE VERSION [MESSAGE]: what the web page shows.
update_status() {
    local msg=${3:-} tmp
    msg=$(printf '%s' "$msg" | tr -d "\"\\\\")
    mkdir -p "$UPDATE_DIR"
    tmp=$(mktemp "$UPDATE_DIR/.status.XXXXXX")
    if [[ -n $msg ]]; then
        printf '{"state":"%s","version":"%s","at":%s,"message":"%s"}\n' "$1" "$2" "$(date +%s)" "$msg" >"$tmp"
    else
        printf '{"state":"%s","version":"%s","at":%s}\n' "$1" "$2" "$(date +%s)" >"$tmp"
    fi
    chmod 644 "$tmp"
    mv -f "$tmp" "$UPDATE_DIR/status"
}

# newest_backup: the newest backup from before an update, or nothing.
newest_backup() {
    # shellcheck disable=SC2012 # our own file names: no spaces or newlines
    ls -1t "$(backups_dir)"/opnterm-pre-update-*.tar.gz 2>/dev/null | head -n 1
}

# backup_version FILE: the version it goes back to, from its name.
backup_version() {
    basename "$1" | sed -n 's/^opnterm-pre-update-\([0-9.]*\)-to-.*/\1/p'
}

# The server's container can write to data/ and backups/, so a backup there
# could be planted or changed. RECORD, which it cannot reach, holds the
# checksum and path of the last one made before an update.
sha256_of() {
    { sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -d' ' -f1
}
record_backup() {
    printf '%s  %s\n' "$(sha256_of "$1")" "$1" >"$RECORD.new"
    mv -f "$RECORD.new" "$RECORD"
}
# recorded_backup: the path of that backup, or nothing.
recorded_backup() {
    [[ ! -f $RECORD ]] || sed -n '1s/^[0-9a-f]\{64\}  //p' "$RECORD"
}
# as_made FILE: FILE is that backup, as it was made.
as_made() {
    [[ -f $1 && ! -L $1 && $(cat "$RECORD" 2>/dev/null) == "$(sha256_of "$1")  $1" ]]
}

# note_rollback: tell the server's web page what "Go back" goes back to.
note_rollback() {
    local file v tmp
    file=$(recorded_backup)
    v=""
    [[ -z $file ]] || v=$(backup_version "$file")
    if [[ -z $v ]]; then
        rm -f "$UPDATE_DIR/rollback"
        return 0
    fi
    mkdir -p "$UPDATE_DIR"
    tmp=$(mktemp "$UPDATE_DIR/.rollback.XXXXXX")
    printf '{"version":"%s","at":%s}\n' "$v" "$(stat -c %Y "$file" 2>/dev/null || stat -f %m "$file")" >"$tmp"
    chmod 644 "$tmp"
    mv -f "$tmp" "$UPDATE_DIR/rollback"
}

# go_back FILE: put back what FILE holds (data/, .env, compose.yml) and start
# the version it was made with. The data there is now is set aside in ASIDE.
# Fails, with nothing changed, when FILE cannot be read.
go_back() {
    local file=$1 from stamp tmp key
    from=$(backup_version "$file")
    tar -tzf "$file" data .env compose.yml >/dev/null 2>&1 || return 1
    compose stop "$SERVICE" >/dev/null 2>&1 || true
    # Again now that the container, which could change it, is stopped.
    if [[ $file == "$(recorded_backup)" ]] && ! as_made "$file"; then
        compose up -d >/dev/null 2>&1 || true
        return 1
    fi
    stamp=$(date -u +%Y%m%d-%H%M%SZ)
    ASIDE=$DIR/data.before-rollback-$stamp
    mv "$DIR/data" "$ASIDE"
    cp -p "$ENV" "$ENV.before-rollback-$stamp"
    cp -p "$YML" "$YML.before-rollback-$stamp"
    if ! tar -xzf "$file" -C "$DIR" data .env compose.yml; then
        rm -rf "$DIR/data"
        mv "$ASIDE" "$DIR/data"
        cp -p "$ENV.before-rollback-$stamp" "$ENV"
        cp -p "$YML.before-rollback-$stamp" "$YML"
        compose up -d >/dev/null 2>&1 || true
        return 1
    fi
    [[ -z $from ]] || env_set "$ENV" OPNTERM_VERSION "$from"
    # Devices know the server by its sessions key: one made since stays.
    if [[ -z $(env_get "$ENV" OPNTERM_SESSIONS_KEY)$(env_get "$ENV" OPNTERM_SESSIONS_KEY_FILE) ]]; then
        key=$(env_get "$ENV.before-rollback-$stamp" OPNTERM_SESSIONS_KEY)
        [[ -z $key ]] || env_set "$ENV" OPNTERM_SESSIONS_KEY "$key"
    fi
    # Whether this machine has the updater is not part of the backup.
    if [[ -f $ASIDE/update/updater && ! -L $ASIDE/update/updater && -d $DIR/data/update ]]; then
        cp -p "$ASIDE/update/updater" "$DIR/data/update/updater"
    fi
    # The apps learn from this that the server went back (its data is older
    # than what they have), and ask before they follow it. A version that never
    # answered gave them nothing (and they see it if the data is older).
    if [[ ${2:-} != never-ran ]]; then
        tmp=$(mktemp "$DIR/data/.rolled-back.XXXXXX")
        printf '{"id":"%s","at":%s}\n' "$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')" "$(date +%s)" >"$tmp"
        chmod 644 "$tmp"
        mv -f "$tmp" "$DIR/data/rolled-back"
    fi
    note_rollback
    compose pull "$SERVICE" >/dev/null 2>&1 || true
    compose up -d --remove-orphans
}

# ensure_sessions_key: the server does not start without one (from 0.7.0).
ensure_sessions_key() {
    [[ -z $(env_get "$ENV" OPNTERM_SESSIONS_KEY)$(env_get "$ENV" OPNTERM_SESSIONS_KEY_FILE) ]] || return 0
    env_set "$ENV" OPNTERM_SESSIONS_KEY "$(head -c 32 /dev/urandom | base64 | tr -d '\n')"
    say "Generated a server sessions key (OPNTERM_SESSIONS_KEY in $ENV). Keep a copy apart from your backups."
}

# The version the running server reports, or nothing.
running_version() {
    local port info
    port=$(env_get "$ENV" OPNTERM_PORT)
    command -v curl >/dev/null 2>&1 || return 0
    info=$(curl -fsS --max-time 5 "http://127.0.0.1:${port:-8740}/v1/info" 2>/dev/null) || return 0
    printf '%s' "$info" | sed -n 's/.*"server_version" *: *"v\{0,1\}\([0-9][0-9.]*\)".*/\1/p'
}

# verified_image VERSION: prints the image digest of release VERSION (#120),
# or prints why not (and fails). The release's signed server-image.json is checked by
# the running server's own `opnterm-server verify-release` (the release key is
# built into it), in a throwaway container with no network: nothing the server
# container wrote to update/request is trusted, and no mutable tag is. With
# minisign on this machine, it checks the signature instead (so a server too
# old to verify, from before 0.6.2, can still be updated safely).
RELEASE_FILES=https://github.com/stevy2191/opnterm/releases/download
IMAGE_REPO=ghcr.io/stevy2191/opnterm-server
RELEASE_PUBKEY=RWT7zTzCeDI2lrmdBvKX+EhIRoCP8zyHivcaZ+pRyGZYNYj9wxlnbOIg
verified_image() {
    local v=$1 tmp cid img f out
    command -v curl >/dev/null 2>&1 || { printf '%s' "curl is needed to download the release's signed image manifest"; return 1; }
    cid=$(compose ps -q "$SERVICE" 2>/dev/null | head -n 1) || cid=""
    img=""
    [[ -z $cid ]] || img=$("${DOCKER[@]}" inspect --format '{{.Image}}' "$cid" 2>/dev/null) || img=""
    [[ -n $img ]] || { printf '%s' "the running server's image could not be found"; return 1; }
    tmp=$(mktemp -d) || { printf '%s' "no temporary folder"; return 1; }
    chmod 755 "$tmp"
    for f in server-image.json server-image.json.minisig; do
        if ! curl -fsSL --proto '=https' --max-time 30 --max-filesize 65536 -o "$tmp/$f" "$RELEASE_FILES/v$v/$f"; then
            rm -rf "$tmp"
            printf '%s' "release $v has no signed image manifest ($f); updating only to a release whose image digest is signed"
            return 1
        fi
        chmod 644 "$tmp/$f"
    done
    if command -v minisign >/dev/null 2>&1; then
        if ! out=$(minisign -V -P "$RELEASE_PUBKEY" -m "$tmp/server-image.json" -x "$tmp/server-image.json.minisig" 2>&1) ||
            ! printf '%s\n' "$out" | grep -qx "Trusted comment: opnterm-release v$v"; then
            rm -rf "$tmp"
            printf '%s' "the image manifest of release $v did not verify against the release key"
            return 1
        fi
        out=$(sed -n 's/^ *"digest": *"\(sha256:[0-9a-f]\{64\}\)",\{0,1\}$/\1/p' "$tmp/server-image.json" | head -n 1)
        grep -qE "^ *\"version\": *\"$v\"" "$tmp/server-image.json" || out=""
    elif ! out=$("${DOCKER[@]}" run --rm --network none --read-only --cap-drop ALL \
        --security-opt no-new-privileges -v "$tmp:/in:ro" \
        --entrypoint /usr/local/bin/opnterm-server "$img" \
        verify-release "v$v" /in/server-image.json /in/server-image.json.minisig 2>"$tmp/err"); then
        printf '%s' "the image manifest of release $v did not verify: $(tr -d '\n' <"$tmp/err" | cut -c1-200)"
        rm -rf "$tmp"
        return 1
    fi
    rm -rf "$tmp"
    if [[ ! $out =~ ^sha256:[0-9a-f]{64}$ ]]; then
        printf '%s' "the image manifest of release $v gave no digest"
        return 1
    fi
    printf '%s' "$out"
}

# set_pin REF: pin the image to REF (an image@sha256:...), or, with nothing,
# go back to following OPNTERM_VERSION.
set_pin() {
    local tmp
    if [[ -n $1 ]]; then
        env_set "$ENV" OPNTERM_PINNED "$1"
        return 0
    fi
    tmp=$(mktemp "$ENV.XXXXXX")
    chmod 600 "$tmp"
    grep -vE '^OPNTERM_PINNED=' "$ENV" >"$tmp" || true
    mv -f "$tmp" "$ENV"
}

# version_newer A B: A is a newer X.Y.Z than B.
version_newer() {
    [[ $1 != "$2" ]] && [[ $(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1) == "$1" ]]
}

# wait_up PORT VERSION [SECONDS]: the server answers with VERSION in time.
wait_up() {
    local deadline=$((SECONDS + ${3:-${OPNTERM_WAIT_UP:-120}}))
    while ((SECONDS < deadline)); do
        [[ $(running_version) == "$2" ]] && return 0
        sleep 3
    done
    return 1
}

# asked_rollback VERSION: "Go back" on the web page. Only ever to the last
# backup this machine made before an update, which the page showed as VERSION.
asked_rollback() {
    local file
    file=$(recorded_backup)
    if [[ -z $file || $(backup_version "$file") != "$1" ]]; then
        update_status failed "$1" "the last backup from before an update is not from $1; nothing was changed"
        die "the last backup from before an update is not from $1"
    fi
    if ! as_made "$file"; then
        update_status failed "$1" "the backup from before the update is gone or was changed since it was made; nothing was changed"
        die "$file is gone or was changed since it was made"
    fi
    setup_docker
    update_status going_back "$1"
    if ! go_back "$file"; then
        update_status failed "$1" "the backup from before the update could not be read; nothing was changed"
        die "could not read $file; nothing changed"
    fi
    update_status rolled_back "$1"
    say "Back on $1. The data from before that is in $ASIDE."
}

cmd_apply_update() {
    local req=$UPDATE_DIR/request want back cur backups file image digest pin old_pin
    if [[ ! -f $req ]]; then
        say "No update was asked for."
        return 0
    fi
    # Only an X.Y.Z, whatever else the file holds (the server's container
    # wrote it: nothing in it is trusted).
    want=$(sed -n 's/.*"version" *: *"\([0-9]\{1,4\}\.[0-9]\{1,4\}\.[0-9]\{1,4\}\)".*/\1/p' "$req" | head -n 1)
    back=$(sed -n 's/.*"rollback" *: *"\([0-9]\{1,4\}\.[0-9]\{1,4\}\.[0-9]\{1,4\}\)".*/\1/p' "$req" | head -n 1)
    rm -f "$req"
    if [[ -n $back ]]; then
        asked_rollback "$back"
        return 0
    fi
    if [[ -z $want ]]; then
        update_status failed "?" "the request did not name a release"
        die "the update request did not name a release"
    fi
    image=$(env_get "$ENV" OPNTERM_IMAGE)
    if [[ -n $image ]]; then
        update_status failed "$want" "this server runs its own image ($image): update it with opnterm-server upgrade"
        die "OPNTERM_IMAGE is set; not updating a custom image"
    fi
    setup_docker
    cur=$(running_version)
    if [[ -z $cur ]]; then
        update_status failed "$want" "the running server did not say its version"
        die "the running server did not say its version"
    fi
    if ! version_newer "$want" "$cur"; then
        update_status failed "$want" "$want is not newer than the running $cur"
        die "$want is not newer than the running $cur"
    fi
    # Only an image whose digest the release signed (#120), before anything
    # is stopped or changed. An install from before this has a compose.yml
    # that cannot take a pin: it is refused, not run from a tag.
    if ! grep -q OPNTERM_PINNED "$YML"; then
        update_status failed "$want" "this install's compose.yml cannot pin the image: run opnterm-server upgrade once"
        die "compose.yml predates pinned updates; run: opnterm-server upgrade"
    fi
    update_status running "$want"
    if ! digest=$(verified_image "$want"); then
        update_status failed "$want" "$digest; nothing was changed"
        die "$digest; nothing was changed"
    fi
    pin=$IMAGE_REPO@$digest
    say "Updating the OpnTerm server from $cur to $want ($pin)."

    # A backup first, with the server stopped so the database is consistent.
    backups=$(backups_dir)
    file=$backups/opnterm-pre-update-$cur-to-$want-$(date -u +%Y%m%d-%H%M%SZ).tar.gz
    compose stop "$SERVICE" >/dev/null 2>&1 || true
    mkdir -p "$backups"
    chmod 700 "$backups"
    if ! (umask 077 && tar -czf "$file.part" -C "$DIR" data .env compose.yml) ||
        ! mv -f "$file.part" "$file"; then
        rm -f "$file.part"
        compose start "$SERVICE" >/dev/null 2>&1 || compose up -d >/dev/null 2>&1 || true
        update_status failed "$want" "the backup before the update could not be written to $backups; nothing was changed"
        die "could not write the backup to $backups; nothing was changed"
    fi
    chmod 600 "$file"
    say "Backup: $file"
    record_backup "$file"
    note_rollback
    ensure_sessions_key

    old_pin=$(env_get "$ENV" OPNTERM_PINNED)
    env_set "$ENV" OPNTERM_VERSION "$want"
    set_pin "$pin"
    if ! compose pull "$SERVICE"; then
        env_set "$ENV" OPNTERM_VERSION "$cur"
        set_pin "$old_pin"
        compose up -d >/dev/null 2>&1 || true
        update_status failed "$want" "the release image could not be downloaded; the server runs $cur again"
        die "could not pull the $want image; back on $cur"
    fi
    # A failed start shows in wait_up.
    compose up -d --remove-orphans || true
    if ! wait_up "$(env_get "$ENV" OPNTERM_PORT)" "$want"; then
        say "The server did not come up on $want: going back to $cur."
        if go_back "$file" never-ran; then
            if ! wait_up "$(env_get "$ENV" OPNTERM_PORT)" "$cur" "${OPNTERM_WAIT_BACK:-120}"; then
                update_status failed "$want" "the new server did not start, and after going back $cur does not answer either: see its log on the host"
                die "the server did not come up on $want, and after going back $cur does not answer either; see: opnterm-server status"
            fi
            update_status failed "$want" "the new server did not start, so it went back to $cur"
            die "the server did not come up on $want; it is back on $cur"
        fi
        update_status failed "$want" "the new server did not start, and going back failed: see opnterm-server rollback"
        die "the server did not come up on $want, and going back to $cur failed; try: opnterm-server rollback"
    fi
    # Keep the newest pre-update backups only.
    # shellcheck disable=SC2012 # our own file names: no spaces or newlines
    ls -1t "$backups"/opnterm-pre-update-*.tar.gz 2>/dev/null |
        tail -n +$((KEEP_PRE_UPDATE + 1)) | while read -r old; do
        rm -f -- "$old"
    done
    update_status "done" "$want"
    say "Updated to $want."
}

cmd_rollback() {
    local file="" yes=0 a from
    for a in "$@"; do
        case $a in
            --yes | -y) yes=1 ;;
            -*) die 2 "unknown option $a" ;;
            *) file=$a ;;
        esac
    done
    if [[ -z $file ]]; then
        file=$(recorded_backup)
        [[ -n $file ]] || file=$(newest_backup) || file=""
        [[ -n $file ]] || die "no backup from before an update in $(backups_dir)"
    fi
    [[ -f $file ]] || die "no such file: $file"
    if [[ $file == "$(recorded_backup)" ]] && ! as_made "$file"; then
        die "$file was changed since it was made: not going back to it"
    fi
    from=$(backup_version "$file")
    say "This puts back the server as it was before an update:"
    say "  $file"
    say "  version ${from:-as in the backup}; changes made since (accounts, synced items) are undone."
    if ((!yes)); then
        local ans=""
        { read -r -p "Go back? [y/N] " ans </dev/tty; } 2>/dev/null || ans=""
        [[ $ans == [yY]* ]] || die "nothing changed"
    fi
    setup_docker
    go_back "$file" || die "could not read $file; nothing changed"
    update_status rolled_back "${from:-?}"
    say "Back on ${from:-the version in the backup}. The data from before the rollback is in $ASIDE (delete it once all is well)."
}

cmd_upgrade() {
    local args=(--dir "$DIR" "$@") a yes=1
    for a in "$@"; do
        [[ $a != --reconfigure && $a != --advanced ]] || yes=0
    done
    ((yes)) && args=(--yes "${args[@]}")
    if [[ -n ${OPNTERM_INSTALLER:-} ]]; then
        bash "$OPNTERM_INSTALLER" "${args[@]}"
    elif command -v curl >/dev/null 2>&1; then
        curl -fsSL "$INSTALLER_URL" | bash -s -- "${args[@]}"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- "$INSTALLER_URL" | bash -s -- "${args[@]}"
    else
        die "need curl or wget to download the installer"
    fi
}

main() {
    local cmd=${1:-help}
    [[ $# -eq 0 ]] || shift
    case $cmd in
        help | -h | --help)
            usage
            return 0
            ;;
        upgrade)
            cmd_upgrade "$@"
            return
            ;;
        publish | unpublish | ports | status | apply-update | rollback | reset-admin-password) ;;
        *) die 2 "unknown command: $cmd (run 'opnterm-server help')" ;;
    esac
    [[ -f $ENV && -f $YML ]] || die "no OpnTerm server is installed in $DIR"
    case $cmd in
        publish | unpublish)
            need_access w "$cmd" "$@"
            setup_docker
            "cmd_$cmd" "$@"
            ;;
        ports)
            need_access r "$cmd" "$@"
            cmd_ports
            ;;
        status)
            need_access r "$cmd" "$@"
            setup_docker
            cmd_status
            ;;
        reset-admin-password)
            need_access r "$cmd" "$@"
            setup_docker
            # Printed here only: the server never logs it.
            compose exec -T "$SERVICE" /usr/local/bin/opnterm-server reset-admin-password
            ;;
        apply-update | rollback)
            # data/ belongs to the server's uid: usually root only.
            if [[ ! -w $DIR/data || ! -w $DIR ]] && ((EUID != 0)); then
                command -v sudo >/dev/null 2>&1 || die "run this as root"
                exec sudo "$SELF" "$cmd" "$@"
            fi
            "cmd_${cmd//-/_}" "$@"
            ;;
    esac
}

main "$@"
HELPER
}

# install_helper DIR: write DIR/opnterm-server and link it on PATH. Prints the
# command to run it by ("opnterm-server", or its full path when not linked).
install_helper() {
    local dir=$1 target=$1/$HELPER
    helper_script >"$target.new"
    chmod 755 "$target.new"
    mv -f "$target.new" "$target"
    if [[ -L $HELPER_LINK && $(readlink "$HELPER_LINK") == "$target" ]]; then
        printf '%s\n' "$HELPER"
        return 0
    fi
    if [[ -d ${HELPER_LINK%/*} ]] && [[ ! -e $HELPER_LINK || -L $HELPER_LINK ]] &&
        { [[ $EUID -eq 0 ]] || command -v sudo >/dev/null 2>&1; } &&
        as_root ln -sfn "$target" "$HELPER_LINK" 2>/dev/null; then
        printf '%s\n' "$HELPER"
    else
        printf '%s\n' "$target"
    fi
}

# install_updater DIR: lets an admin update from the web page. The server
# only writes data/update/request; a systemd path unit on this machine sees it
# and runs "opnterm-server apply-update" (backup, pull, restart). Skipped
# without systemd (the page then shows the command to run), or with
# OPNTERM_NO_UPDATER=1.
install_updater() {
    local dir=$1 unit=${OPNTERM_UNIT_DIR:-/etc/systemd/system}/opnterm-update
    if [[ ${OPNTERM_NO_UPDATER:-} == 1 ]] || ! command -v systemctl >/dev/null 2>&1 ||
        [[ ! -d ${OPNTERM_SYSTEMD_RUN:-/run/systemd/system} ]]; then
        as_root rm -f "$dir/data/update/updater" 2>/dev/null || true
        return 0
    fi
    as_root mkdir -p "$dir/data/update"
    as_root chown "$SERVER_UID:$SERVER_UID" "$dir/data/update"
    as_root chmod 700 "$dir/data/update"
    printf '%s\n' \
        "# Written by the OpnTerm installer (install.sh)." \
        "[Unit]" \
        "Description=OpnTerm server: an update asked for on the web page" \
        "" \
        "[Path]" \
        "PathExists=$dir/data/update/request" \
        "" \
        "[Install]" \
        "WantedBy=multi-user.target" | as_root tee "$unit.path" >/dev/null
    printf '%s\n' \
        "# Written by the OpnTerm installer (install.sh)." \
        "[Unit]" \
        "Description=OpnTerm server: back up, pull the new release, restart" \
        "After=docker.service" \
        "" \
        "[Service]" \
        "Type=oneshot" \
        "ExecStart=$dir/$HELPER apply-update" | as_root tee "$unit.service" >/dev/null
    as_root systemctl daemon-reload
    if as_root systemctl enable --now opnterm-update.path >/dev/null 2>&1; then
        printf 'systemd\n' | as_root tee "$dir/data/update/updater" >/dev/null
        as_root chmod 644 "$dir/data/update/updater"
        say "Admins can update the server from the web page (Settings > Server & updates), and go back to before the update there."
    else
        warn "could not start the updater (systemctl enable --now opnterm-update.path); update with: opnterm-server upgrade"
    fi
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
    echo "working; with a new key, each person trusts it again at their next unlock."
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

# ---------------------------------------------- the backup before an upgrade

# The pre-update backups kept, by an upgrade here and by the helper's
# apply-update alike.
readonly KEEP_PRE_UPDATE_BACKUPS=5

# as_owner PATH CMD...: run CMD, as root when PATH is not ours to use (data/
# and backups/ belong to the server's uid).
as_owner() {
    local path=$1
    shift
    if [[ -r $path && -w $path && -x $path ]]; then
        "$@"
    else
        as_root "$@"
    fi
}

# The version an install runs, as X.Y.Z: what its server says, else what its
# .env names. Nothing when neither tells.
installed_version() {
    local dir=$1 port v=""
    port=$(env_get "$dir/.env" OPNTERM_PORT)
    v=$(http_get "http://127.0.0.1:${port:-$DEFAULT_PORT}/v1/info" |
        sed -n 's/.*"server_version" *: *"v\{0,1\}\([0-9][0-9.]*\)".*/\1/p') || v=""
    [[ -n $v ]] || v=$(env_get "$dir/.env" OPNTERM_VERSION)
    [[ ! $v =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || printf '%s' "$v"
}

# hold_config DIR: put .env and compose.yml as they are now aside, before the
# upgrade changes them.
hold_config() {
    local held=$1/.before-upgrade
    rm -rf "$held"
    (
        umask 077
        mkdir "$held"
        cp -p "$1/.env" "$held/.env"
        [[ ! -f $1/compose.yml ]] || cp -p "$1/compose.yml" "$held/compose.yml"
    )
}

# backup_before_upgrade DIR FROM TO: stop the server and put data/ with the
# .env and compose.yml held aside in one archive that "opnterm-server
# rollback" reads. When that fails, all is put back and the server started.
backup_before_upgrade() {
    local dir=$1 from=$2 to=$3 held=$1/.before-upgrade backups=$1/backups file sum
    file=$backups/opnterm-pre-update-$from-to-$to-$(date -u +%Y%m%d-%H%M%SZ).tar.gz
    say "Backing up to $file (the server stops for a moment)..."
    compose "$dir" stop "$SERVICE" >/dev/null 2>&1 || true
    [[ -d $backups ]] || mkdir -p "$backups"
    # Not encrypted, and it holds the server's keys: for its owner only.
    # shellcheck disable=SC2016 # expanded by that shell
    if ! as_owner "$dir/data" bash -c 'umask 077
        tar -czf "$1.part" -C "$2" .env compose.yml -C "$3" data && mv -f "$1.part" "$1" && chmod 600 "$1"' \
        _ "$file" "$held" "$dir"; then
        as_owner "$backups" rm -f "$file.part"
        cp -p "$held/.env" "$dir/.env"
        [[ ! -f $held/compose.yml ]] || cp -p "$held/compose.yml" "$dir/compose.yml"
        rm -rf "$held"
        compose "$dir" start "$SERVICE" >/dev/null 2>&1 || true
        die "could not write the backup to $backups, so nothing was upgraded. Free some space there, or upgrade without it: --no-backup"
    fi
    rm -rf "$held"
    # Its checksum, out of the container's reach (see RECORD in the helper).
    # shellcheck disable=SC2016 # expanded by that shell
    sum=$(as_owner "$backups" bash -c '{ sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -d" " -f1' _ "$file")
    printf '%s  %s\n' "$sum" "$file" >"$dir/.before-update"
    # What the web page's "Go back" goes back to.
    if [[ -n $from ]]; then
        # shellcheck disable=SC2016 # expanded by that shell
        as_owner "$dir/data" bash -c 'mkdir -p "$1/data/update" && chown --reference="$1/data" "$1/data/update"
            printf "{\"version\":\"%s\",\"at\":%s}\n" "$2" "$(date +%s)" >"$1/data/update/rollback"
            chmod 644 "$1/data/update/rollback"' _ "$dir" "$from" || true
    fi
    # shellcheck disable=SC2016 # expanded by that shell
    as_owner "$backups" bash -c 'ls -1t "$1"/opnterm-pre-update-*.tar.gz 2>/dev/null |
        tail -n +"$2" | while read -r old; do rm -f -- "$old"; done' _ "$backups" "$((KEEP_PRE_UPDATE_BACKUPS + 1))"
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

# firewall_hint PROXY PORT: with host networking this machine's firewall
# applies to the server (Docker's published ports skip ufw): a proxy it does
# not let through hangs until it times out. Only said, never changed.
firewall_hint() {
    local conf=${OPNTERM_UFW_CONF:-/etc/ufw/ufw.conf}
    grep -qsi '^ENABLED=yes' "$conf" || return 0
    echo
    echo "This machine's firewall (ufw) is on, and with host networking it applies to the server."
    echo "Until it lets people through, the page hangs and times out. Allow it with:"
    case $1 in
        caddy) echo "  sudo ufw allow 80,443/tcp" ;;
        http) echo "  sudo ufw allow $2/tcp" ;;
        *)
            echo "  sudo ufw allow from PROXY-IP to any port $2 proto tcp"
            echo "(PROXY-IP: the address of the machine your proxy runs on, as this machine sees it.)"
            ;;
    esac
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

# valid_username NAME: what the server takes as a user name (it lowercases it).
valid_username() { [[ ${#1} -le 32 && $1 =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]]; }

valid_email() { [[ ${#1} -le 254 && $1 =~ ^[^@[:space:]]+@[^@[:space:]]+\.[^@[:space:]]+$ ]]; }

# ask_admin: "USER EMAIL" for the admin account, from --admin-user and
# --admin-email or asked; nothing with --yes (or no terminal) and no
# options, and then the setup link is shown instead.
ask_admin() {
    local user=$OPT_ADMIN_USER email=$OPT_ADMIN_EMAIL
    if [[ -n $user || -n $email ]]; then
        valid_username "$user" || die 2 "--admin-user must be 1 to 32 letters, digits, dots, dashes or underscores, starting with a letter or a digit, got '$user'"
        valid_email "$email" || die 2 "--admin-email must be an email address, got '$email'"
        printf '%s %s\n' "$user" "$email"
        return 0
    fi
    ((OPT_YES)) && return 0
    have_tty || return 0
    say ""
    say "Now the admin account. You sign in on the web page with its user name or email and"
    say "a temporary password shown next, then choose your master password there."
    user=$(ask "Admin user name" "admin") || return 0
    until valid_username "$user"; do
        say "A user name is 1 to 32 letters, digits, dots, dashes or underscores, starting with a letter or a digit."
        user=$(ask "Admin user name" "admin") || return 0
    done
    email=$(ask "Admin email" "") || return 0
    until valid_email "$email"; do
        say "That is not an email address."
        email=$(ask "Admin email" "") || return 0
    done
    printf '%s %s\n' "$user" "$email"
}

# admin_command DIR ARGS...: runs opnterm-server ARGS in the server's
# container and prints what it printed; fails unless that has a temporary
# password. The password is never logged.
admin_command() {
    local dir=$1 printed
    shift
    printed=$(compose "$dir" exec -T "$SERVICE" /usr/local/bin/opnterm-server "$@") || return 1
    grep -q '^temporary password: ' <<<"$printed" || return 1
    printf '%s\n' "$printed"
}

# show_admin URL HELPER LINES: how to sign in with the temporary password.
show_admin() {
    local url=$1 helper=$2 printed=$3 account password until
    account=$(sed -n 's/^admin account: //p' <<<"$printed")
    password=$(sed -n 's/^temporary password: //p' <<<"$printed")
    until=$(sed -n 's/^good until: //p' <<<"$printed")
    echo "  Sign in at $url as $account with this temporary password:"
    echo
    echo "      $password"
    echo
    echo "  It works until $until; you choose your master password at that first sign-in."
    echo "  A new one, until then: $helper reset-admin-password"
}

setup_link() {
    compose "$1" logs --no-color --no-log-prefix "$SERVICE" 2>/dev/null |
        sed -n 's/^.*setup link: //p' | tail -n 1
}

this_host() {
    hostname -f 2>/dev/null || hostname 2>/dev/null || echo "<this-host>"
}

# This machine's address on the local network (the source address of its
# default route), else its host name.
lan_address() {
    local a=""
    if command -v ip >/dev/null 2>&1; then
        a=$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1) || a=""
    fi
    if [[ -z $a ]]; then
        a=$(hostname -I 2>/dev/null | awk '{ print $1 }') || a=""
    fi
    printf '%s\n' "${a:-$(this_host)}"
}

# Addresses of this machine's interfaces, one per line.
local_addresses() {
    if command -v ip >/dev/null 2>&1; then
        ip -o addr show 2>/dev/null | awk '{ split($4, a, "/"); print a[1] }'
    else
        hostname -I 2>/dev/null | tr ' ' '\n'
    fi
}

# Addresses a name resolves to, one per line; fails when nothing can resolve.
resolve_host() {
    if command -v getent >/dev/null 2>&1; then
        { getent ahosts "$1" 2>/dev/null || true; } | awk '{ print $1 }' | sort -u
    elif command -v dig >/dev/null 2>&1; then
        { dig +short A "$1"; dig +short AAAA "$1"; } 2>/dev/null | { grep -E '^[0-9a-fA-F.:]+$' || true; } | sort -u
    elif command -v host >/dev/null 2>&1; then
        { host "$1" 2>/dev/null || true; } | awk '/has (IPv6 )?address/ { print $NF }' | sort -u
    else
        return 1
    fi
}

# check_dns DOMAIN: say whether DOMAIN points at this machine. Only warns:
# behind a router the public address is not on any of its interfaces.
check_dns() {
    local domain=$1 resolved mine a
    if ! resolved=$(resolve_host "$domain"); then
        warn "could not check $domain's DNS (no getent, dig or host here)."
        return 0
    fi
    if [[ -z $resolved ]]; then
        warn "$domain does not resolve yet. Point it (an A or AAAA record) at this machine's public address: Caddy can't get a certificate until it does."
        return 0
    fi
    mine=$(local_addresses)
    for a in $resolved; do
        if grep -qxF "$a" <<<"$mine"; then
            say "DNS: $domain points at this machine ($a)."
            return 0
        fi
    done
    warn "$domain points at $(tr '\n' ' ' <<<"$resolved" | sed 's/ $//'), which is not an address of this machine. That is fine behind a router that forwards ports 80 and 443 here (it is then your public address); otherwise fix the DNS record first."
}

# compose's project name for DIR (its network is <name>_default).
project_name() {
    local name=${1%/}
    name=${name##*/}
    name=$(printf '%s' "$name" | tr '[:upper:]' '[:lower:]' | tr -cd 'a-z0-9_-')
    printf '%s\n' "${name#[_-]}"
}

# docker_gateway DIR: the IPv4 gateway of the server's Docker network, which
# a proxy in Docker on this machine connects from. Fails when there is none
# (yet).
docker_gateway() {
    local gw
    gw=$("${DOCKER[@]}" network inspect "$(project_name "$1")_default" \
        -f '{{range .IPAM.Config}}{{.Gateway}} {{end}}' 2>/dev/null) || return 1
    gw=$(tr ' ' '\n' <<<"$gw" | grep -E '^[0-9]+(\.[0-9]+){3}$' | head -n 1) || return 1
    [[ -n $gw ]] && printf '%s\n' "$gw"
}

# --------------------------------------------------------------------- main

# describe_trusted VALUE: what OPNTERM_TRUSTED_PROXIES will be, in words.
describe_trusted() {
    case $1 in
        docker) echo "the gateway of the server's Docker network (found once it exists)" ;;
        private | "") echo "any private address (the server's default)" ;;
        *) echo "$1 only" ;;
    esac
}

main() {
    parse_args "$@"
    local interactive=1
    ((!OPT_YES)) || interactive=0
    if ((interactive)) && ! have_tty; then
        die 2 "no terminal to ask questions on; run with --yes --url URL [--proxy own|caddy|local] (see --help)"
    fi
    check_docker

    # Install folder: --dir, else an existing install, else asked (opnterm/
    # in the current folder offered), else (--yes) the default.
    local dir env upgrade=0 ask_all=0 problem found=0
    dir=$OPT_DIR
    if [[ -z $dir ]]; then
        if dir=$(find_install); then
            found=1
        elif ((interactive)); then
            say ""
            say "Where should the server be installed? Its compose.yml, .env and data/ go there."
            dir=$(ask_dir "$(suggest_dir)")
        else
            dir=$DEFAULT_DIR
        fi
    fi
    dir=$(abs_dir "$dir")
    problem=$(dir_problem "$dir")
    [[ -z $problem ]] || die 2 "$problem (--dir)"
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
        say "Found an existing install in $dir: upgrading it (data/, .env and its secret keys are kept)."
        if ((found)); then
            say "To install somewhere else instead, re-run with --dir PATH."
        fi
    fi
    if ((interactive && (!upgrade || OPT_RECONFIGURE))); then
        ask_all=1
    fi

    # What the install has now (nothing on a first install). Installs from
    # before the proxy question recorded no OPNTERM_PROXY.
    local cur_url cur_proxy cur_port cur_trusted
    cur_url=$(env_get "$env" OPNTERM_PUBLIC_URL)
    if [[ -n $cur_url ]]; then
        cur_url=$(normalize_url "$cur_url") || cur_url=""
    fi
    cur_proxy=$(env_get "$env" OPNTERM_PROXY)
    if [[ -z $cur_proxy && -n $cur_url ]]; then
        cur_proxy=own
        [[ $cur_url != http://* ]] || cur_proxy=http
    fi
    cur_port=$(env_get "$env" OPNTERM_PORT)
    valid_port "${cur_port:-x}" || cur_port=""
    cur_trusted=$(env_get "$env" OPNTERM_TRUSTED_PROXIES)

    # 1. How people reach it: --proxy, else asked, else kept (with --yes on a
    # first install: your own proxy).
    local proxy=$OPT_PROXY keep_url=""
    if [[ -z $proxy ]]; then
        if ((ask_all)); then
            proxy=$(ask_proxy "$cur_proxy")
        elif ((upgrade)); then
            proxy=${cur_proxy:-own}
        else
            proxy=own
        fi
    fi
    [[ $proxy != "$cur_proxy" ]] || keep_url=$cur_url

    # 2. Port: --port, else kept, else 8740 or the next free one. Asked on a
    # first install and with --reconfigure (with Caddy, which keeps the
    # server on 127.0.0.1, only with --advanced), and on any run with
    # --advanced. The port our running server publishes counts as free.
    local port port_from own_port="" owner next
    if ((upgrade)); then
        own_port=$cur_port
        if [[ -n $own_port && -f $dir/compose.yml ]] &&
            [[ -n $(compose "$dir" ps -q --status running "$SERVICE" 2>/dev/null) ]]; then
            : # our server is running and publishes own_port
        else
            own_port=""
        fi
    fi
    if [[ -n $OPT_PORT ]]; then
        port=$OPT_PORT port_from=flag
    elif [[ -n $cur_port ]]; then
        port=$cur_port port_from=kept
    else
        port=$DEFAULT_PORT port_from=default
    fi
    if ((interactive)) && [[ $port_from != flag ]] &&
        { ((OPT_ADVANCED)) || { ((ask_all)) && [[ $proxy != caddy ]]; }; }; then
        # Offer a free port: the default one may be taken.
        if [[ $port_from == default && $port != "$own_port" ]] && port_in_use "$port" >/dev/null; then
            port=$(next_free_port "$port") || port=$DEFAULT_PORT
        fi
        say ""
        if [[ $proxy == own ]]; then
            say "The server listens on a port of this machine; your proxy forwards to it."
        else
            say "The server listens on a port of this machine."
        fi
        port=$(ask_port "$port")
        port_from=asked
    fi
    port=$((10#$port))
    if [[ $port_from == default ]]; then
        if [[ $port != "$own_port" ]] && owner=$(port_in_use "$port"); then
            next=$(next_free_port "$port") || die 2 "no free port above $port"
            say "Port $port is in use${owner:+ by $owner}; using $next."
            port=$next
        fi
    else
        port=$(choose_port "$port" "$own_port")
    fi

    # 3. The questions that follow the answer.
    local url domain="" trusted=$OPT_TRUSTED
    case $proxy in
        caddy)
            domain=$OPT_DOMAIN
            if [[ -z $domain ]]; then
                local was=${OPT_URL:-$cur_url}
                was=${was#https://}
                was=${was%%[:/]*}
                valid_domain "$was" || was=""
                if ((ask_all)); then
                    domain=$(ask_domain "$was")
                else
                    domain=$was
                    [[ -n $domain ]] || die 2 "--proxy caddy needs --domain"
                fi
            fi
            url=https://$domain
            # Caddy needs 80 and 443 (unless it is ours, already running).
            if ! { ((upgrade)) && [[ -n $(compose "$dir" ps -q --status running caddy 2>/dev/null) ]]; }; then
                local taken
                for taken in 80 443; do
                    if owner=$(port_in_use "$taken"); then
                        die 2 "port $taken is already in use${owner:+ by $owner}; Caddy needs 80 and 443. Free them, or use your own reverse proxy (--proxy own)."
                    fi
                done
            fi
            # On a new install or a new domain only.
            if ((!upgrade)) || [[ $url != "$cur_url" ]]; then
                check_dns "$domain"
            fi
            ;;
        own)
            if [[ -n $OPT_URL ]]; then
                url=$OPT_URL
            elif ((ask_all)); then
                url=$(ask_https_url "$keep_url")
            elif [[ -n $keep_url ]]; then
                url=$keep_url
            else
                die 2 "--yes needs --url on a first install"
            fi
            # Which proxy addresses the server takes visitor addresses from:
            # only with --advanced. Otherwise the server's default (any
            # private address) or what the install has.
            if [[ -z $trusted ]] && ((ask_all && OPT_ADVANCED)); then
                trusted=$(ask_trusted "$cur_trusted")
            fi
            ;;
        http)
            if [[ -n $OPT_URL ]]; then
                url=$OPT_URL
            elif [[ -n $keep_url ]]; then
                url=$keep_url
                # The port changed: so does the address.
                if [[ -n $cur_port && $port != "$cur_port" && $url == *":$cur_port" ]]; then
                    url=${url%:*}:$port
                fi
            else
                url="http://$(lan_address):$port"
            fi
            ;;
    esac
    if [[ $url == http://* && $proxy != http ]]; then
        warn "$url is plain http://. Use it only on a trusted network."
    fi
    if [[ $trusted == docker ]] && docker_gateway "$dir" >/dev/null; then
        trusted=$(docker_gateway "$dir")
    fi

    # 4. Network discovery: host networking (asked; kept on upgrades), and
    # with it passive capture (asked; off by default).
    local network=$OPT_DISCOVERY capture=$OPT_CAPTURE cur_network cur_capture
    cur_network=$(env_get "$env" OPNTERM_DISCOVERY_NETWORK)
    [[ $cur_network == host ]] || cur_network=bridge
    cur_capture=no
    [[ $(env_get "$env" OPNTERM_DISCOVERY_CAPTURE) != true ]] || cur_capture=yes
    if [[ -z $network ]]; then
        if ((ask_all)); then
            network=$(ask_discovery "$cur_network")
        else
            network=$cur_network
        fi
    fi
    if [[ $network == host ]]; then
        capture=${capture:-$cur_capture}
    else
        capture=no
    fi

    # Ports for published tunnels: kept (set by "opnterm-server publish"), or
    # --publish-ports from older installs' scripts. Never asked.
    local publish tunnels
    if [[ -n $OPT_PUBLISH ]]; then
        publish=$OPT_PUBLISH
        [[ $publish != none ]] || publish=""
    else
        publish=$(env_get "$env" OPNTERM_TUNNELS_PUBLISHED_PORTS)
    fi
    if [[ -n $publish && $network == host ]]; then
        die 2 "published tunnel ports ($publish) need Docker's network, and discovery was given host networking. Unpublish them first ($dir/$HELPER unpublish), or keep discovery on Docker's network (--discovery-network bridge)."
    fi
    if [[ -n $publish ]]; then
        valid_range "$publish" ||
            die 2 "OPNTERM_TUNNELS_PUBLISHED_PORTS in $env must be a range like $DEFAULT_PUBLISH_PORTS (1024 or above, at most 100 ports), got '$publish'"
        tunnels=$(env_get "$env" OPNTERM_TUNNELS_PORTS)
        tunnels=${tunnels:-$DEFAULT_TUNNEL_PORTS}
        if ranges_overlap "$publish" "$tunnels"; then
            die 2 "published tunnel ports $publish overlap the server's own tunnel ports $tunnels; choose another range"
        fi
        if ranges_overlap "$publish" "$port"; then
            die 2 "published tunnel ports $publish include the server's port $port; choose another range"
        fi
        # Ours, if the running server already publishes them.
        local mapped="" taken
        if ((upgrade)) && [[ -f $dir/compose.yml ]] && grep -qF "\"$publish:$publish\"" "$dir/compose.yml" &&
            [[ -n $(compose "$dir" ps -q --status running "$SERVICE" 2>/dev/null) ]]; then
            mapped=1
        fi
        if [[ -z $mapped ]] && taken=$(range_in_use "$publish"); then
            die 2 "port $taken (in the published tunnel ports $publish) is already in use; free it, or unpublish it with $dir/$HELPER unpublish"
        fi
    fi

    local secret version image
    secret=$(env_get "$env" OPNTERM_SECRET_KEY)
    version=$(env_get "$env" OPNTERM_VERSION)
    version=${version:-${OPNTERM_VERSION:-latest}}
    image=${OPT_IMAGE:-$(env_get "$env" OPNTERM_IMAGE)}
    # The release to run: --version, else on an upgrade the newest release
    # when it is newer than the one in .env (an upgrade used to keep the
    # version .env had, so it never moved on).
    if [[ -n $OPT_VERSION ]]; then
        version=$OPT_VERSION
    elif ((upgrade)) && [[ -z $image ]]; then
        local newest
        if newest=$(latest_release) && { [[ $version == latest ]] || newer_version "$newest" "$version"; }; then
            version=$newest
        fi
    fi

    # A backup first, unless the server stays on the version it runs.
    local from="" backup=0
    if ((upgrade && OPT_BACKUP)) && [[ -d $dir/data ]]; then
        from=$(installed_version "$dir")
        if [[ -n $image || $version != "$from" ]]; then
            backup=1
        fi
    fi

    # What will happen, before anything is written.
    local reach
    case $proxy in
        caddy) reach="$url, with HTTPS by Caddy here (ports 80 and 443; the server itself listens on 127.0.0.1:$port only)" ;;
        http) reach="$url, on your local network only (plain HTTP)" ;;
        *) reach="$url, through your reverse proxy" ;;
    esac
    say ""
    if ((upgrade)); then
        say "This will upgrade the OpnTerm server in $dir:"
        if ((backup)); then
            say "  - back up data/, .env and compose.yml first, to $dir/backups"
        fi
        say "  - keep data/, .env with the secret and sessions keys, and the backups"
        if [[ -n $publish ]]; then
            say "  - keep the published tunnel ports $publish"
        fi
    else
        say "This will:"
        say "  - create $dir with compose.yml, .env (new secret keys, private) and data/"
    fi
    say "  - $( ((OPT_PULL)) && echo "pull and run" || echo run) ${image:-ghcr.io/stevy2191/opnterm-server:$version} on port $port"
    say "  - make it reachable at $reach"
    if [[ $proxy == own && -n $trusted ]]; then
        say "  - trust forwarded visitor addresses from $(describe_trusted "$trusted")"
    fi
    if [[ $network == host ]]; then
        say "  - run it with host networking, so network discovery sees this network fully"
        if [[ $capture == yes ]]; then
            say "  - let its capture helper listen for ARP and DHCP (the NET_RAW right; --capture no turns it off)"
        fi
    fi
    if ((!upgrade)); then
        say "  - add the $HELPER command (publishing tunnel ports, status, upgrades)"
    fi
    if ((interactive)); then
        if ! confirm "Continue?"; then
            say "Cancelled; nothing was changed."
            exit 1
        fi
    fi

    # Secrets: never rotate an existing key (sealed TOTP secrets depend on it).
    if [[ -z $secret ]]; then
        secret=$(new_secret)
    fi
    prepare_dir "$dir"
    ((!backup)) || hold_config "$dir"
    (
        umask 077
        write_env "$env" "$url" "$secret" "$port" "$version" "$image" "$OPT_BACKUP_DIR"
        ensure_sessions_key "$env"
        env_set "$env" OPNTERM_PROXY "$proxy"
        env_set "$env" OPNTERM_TUNNELS_PUBLISHED_PORTS "$publish"
        env_set "$env" OPNTERM_DISCOVERY_NETWORK "$network"
        if [[ $capture == yes ]]; then
            env_set "$env" OPNTERM_DISCOVERY_CAPTURE true
        else
            env_set "$env" OPNTERM_DISCOVERY_CAPTURE false
        fi
        if [[ $proxy == caddy ]]; then
            env_set "$env" COMPOSE_PROFILES caddy
            env_set "$env" OPNTERM_HTTP_BIND 127.0.0.1
        else
            env_set "$env" COMPOSE_PROFILES ""
            env_set "$env" OPNTERM_HTTP_BIND 0.0.0.0
        fi
        case $trusted in
            "" | docker) ;;
            private) env_unset "$env" OPNTERM_TRUSTED_PROXIES ;;
            *) env_set "$env" OPNTERM_TRUSTED_PROXIES "$trusted" ;;
        esac
    )
    compose_yml "$publish" "$network" "$capture" >"$dir/compose.yml.new"
    mv -f "$dir/compose.yml.new" "$dir/compose.yml"
    if [[ $proxy == caddy ]]; then
        local upstream=""
        [[ $network != host ]] || upstream=127.0.0.1:$port
        caddyfile "$domain" "$upstream" >"$dir/Caddyfile.new"
        mv -f "$dir/Caddyfile.new" "$dir/Caddyfile"
    elif ((upgrade)); then
        # Caddy chosen before, not now: stop it.
        compose "$dir" --profile caddy rm -sf caddy >/dev/null 2>&1 || true
    fi
    local helper
    helper=$(install_helper "$dir")
    prepare_data "$dir"
    local backups
    backups=$(prepare_backups "$dir")
    install_updater "$dir"
    say "Wrote $dir/compose.yml and $dir/.env."

    # Run the release's image by its signed digest, not by a tag that could be
    # moved (#120). Needs minisign here; without it, or for a release without
    # a signed manifest, the tag is used as before (web updates always verify).
    if ((OPT_PULL)) && [[ -z $image ]]; then
        local digest
        if digest=$(release_digest "$version"); then
            (
                umask 077
                env_set "$env" OPNTERM_PINNED "$IMAGE_REPO@$digest"
            )
            say "Pinned the image to $IMAGE_REPO@$digest (verified against the release key)."
        else
            warn "could not verify a signed image digest for $version (needs minisign and a release from 0.6.2 on): running the tag $version, which is not pinned."
        fi
    fi

    if ((OPT_PULL)); then
        compose "$dir" pull "$SERVICE"
    fi
    if [[ $trusted == docker ]]; then
        # The network exists once compose has created the container.
        compose "$dir" up --no-start "$SERVICE" >/dev/null 2>&1 || true
        if trusted=$(docker_gateway "$dir"); then
            (
                umask 077
                env_set "$env" OPNTERM_TRUSTED_PROXIES "$trusted"
            )
            say "Trusting forwarded addresses from $trusted (the server's Docker network gateway)."
        else
            warn "could not find the server's Docker network gateway; any private address stays trusted. Set OPNTERM_TRUSTED_PROXIES in $env later (see docs/SERVER.md)."
        fi
    fi
    if ((backup)); then
        backup_before_upgrade "$dir" "$from" "$([[ -n $image ]] && echo image || echo "$version")"
    fi
    compose "$dir" up -d --remove-orphans
    if ! (wait_healthy "$dir" "$port"); then
        ((!backup)) || say "Go back to ${from:-the version before} with: $helper rollback"
        exit 1
    fi
    if [[ $proxy == caddy ]]; then
        # Caddy reads its Caddyfile only when it starts.
        compose "$dir" restart caddy >/dev/null 2>&1 || true
    fi

    local link lan
    lan=$(lan_address)
    echo
    echo "OpnTerm server is running: $url"
    case $proxy in
        caddy)
            echo "  Caddy gets its certificate on the first visit: the domain's DNS must point here"
            echo "  and ports 80 and 443 must reach this machine."
            ;;
        http)
            echo "  Plain HTTP: use it only on a trusted network. For HTTPS, re-run with --reconfigure."
            ;;
        *)
            echo "  Point your proxy at http://$lan:$port with WebSockets on"
            echo "  (http://localhost:$port when the proxy runs on this machine outside Docker)."
            if [[ $network == host ]]; then
                echo "  A proxy in Docker, on this machine too, uses that address, not opnterm-server or localhost."
            fi
            ;;
    esac
    [[ $network != host ]] || firewall_hint "$proxy" "$port"
    local admin="" made=""
    case $(setup_needed "$port") in
        yes)
            admin=$(ask_admin)
            if [[ -n $admin ]] && made=$(admin_command "$dir" create-admin --username "${admin%% *}" --email "${admin#* }"); then
                show_admin "$url" "$helper" "$made"
            else
                [[ -z $admin ]] || warn "could not create the admin account; use the setup link instead."
                link=$(setup_link "$dir")
                if [[ -n $link ]]; then
                    echo "  Open this one-time link to create the admin account:"
                    echo "  setup link: $link"
                else
                    echo "  Find the one-time admin setup link with: ${COMPOSE[*]} --project-directory $dir logs $SERVICE | grep 'setup link'"
                fi
            fi
            ;;
        no)
            # An admin account the installer made that is not set up yet
            # gets a new temporary password.
            if made=$(admin_command "$dir" reset-admin-password 2>/dev/null); then
                echo "  The admin account still waits for its first sign-in."
                show_admin "$url" "$helper" "$made"
            else
                echo "  Server updated — open OpnTerm and sign in."
            fi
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
    if [[ -n $publish ]]; then
        echo "  Published tunnel ports: $publish."
    fi
    echo
    echo "Set up the rest as the admin, on its web page or in the OpnTerm app (Settings);"
    echo "backups go to $backups or a share."
    echo "Publish a tunnel on a port of this machine with: $helper publish PORT"
    echo "Upgrade any time with: $helper upgrade (backs up first; keeps data/, .env and published ports)."
    if ((backup)); then
        echo "Go back to ${from:-the version before} with: $helper rollback"
    fi
}

if [[ ${OPNTERM_INSTALL_SOURCE_ONLY:-} == 1 ]]; then
    # Sourced by the tests: define the functions only.
    # shellcheck disable=SC2317 # the exit is reached only when executed, not sourced
    return 0 2>/dev/null || exit 0
fi
main "$@" </dev/null
