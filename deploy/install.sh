#!/usr/bin/env bash
#
# Installs igsave on a Debian or Ubuntu server, or updates it.
#
#   deploy/install.sh path/to/igsave              install or update, then start
#   deploy/install.sh --prepare path/to/igsave    install, but don't start
#
# An update keeps the old program and a copy of the database. If the new
# version isn't healthy within a minute, both are put back.

set -euo pipefail

SERVICE=igsave
PROGRAM=/usr/local/bin/igsave
PREVIOUS=/usr/local/lib/igsave/igsave.previous
ENV_FILE=/etc/igsave/igsave.env
KEEP_BACKUPS=10
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

say() { printf '==> %s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

START=yes
if [ "${1:-}" = --prepare ]; then
    START=no
    shift
fi
NEW=${1:-}
[ "$(id -u)" = 0 ] || die "run this as root"
[ -n "$NEW" ] && [ -f "$NEW" ] || die "usage: install.sh [--prepare] path/to/igsave"
VERSION=$("$NEW" version | awk '{print $2}') || die "$NEW doesn't run on this machine"
[ -n "$VERSION" ] || die "$NEW doesn't look like igsave"

setting() { sed -n "s/^$1=//p" "$ENV_FILE" | tail -n 1 | tr -d "\"'"; }

install_tools() {
    local missing=()
    command -v ffmpeg >/dev/null && command -v ffprobe >/dev/null || missing+=(ffmpeg)
    command -v curl >/dev/null || missing+=(curl)
    command -v unzip >/dev/null || missing+=(unzip)
    command -v nft >/dev/null || missing+=(nftables)
    if [ ${#missing[@]} -gt 0 ]; then
        say "Installing ${missing[*]}"
        apt-get update -qq
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends "${missing[@]}" >/dev/null
    fi
    # yt-dlp needs a JavaScript runtime for YouTube.
    if ! command -v deno >/dev/null; then
        say "Installing deno"
        local dir file url
        dir=$(mktemp -d)
        file=deno-$(uname -m)-unknown-linux-gnu.zip
        url=https://github.com/denoland/deno/releases/latest/download/$file
        curl -fsSL -o "$dir/$file" "$url"
        curl -fsSL -o "$dir/sum" "$url.sha256sum"
        (cd "$dir" && [ "$(grep -oiE '[0-9a-f]{64}' sum | head -n 1 | tr 'A-F' 'a-f')" = "$(sha256sum "$file" | cut -d' ' -f1)" ]) \
            || die "the deno download is damaged"
        unzip -q "$dir/$file" -d "$dir"
        install -m 0755 "$dir/deno" /usr/local/bin/deno
        rm -rf "$dir"
    fi
}

prepare_system() {
    getent group igsave >/dev/null || groupadd --system igsave
    id igsave >/dev/null 2>&1 \
        || useradd --system --gid igsave --home-dir /var/lib/igsave --no-create-home --shell /usr/sbin/nologin igsave
    install -d -o igsave -g igsave -m 0750 /var/lib/igsave
    install -d -o igsave -g igsave -m 0700 /var/lib/igsave/backups
    install -d -o root -g igsave -m 0750 /etc/igsave
    install -d -m 0755 /usr/local/lib/igsave
    if [ ! -f "$ENV_FILE" ]; then
        install -o root -g igsave -m 0640 "$HERE/igsave.env.example" "$ENV_FILE"
        say "Created $ENV_FILE. Fill in the bot token and the channel."
    fi
    nft --check -f "$HERE/firewall.nft" || die "the firewall rules in firewall.nft don't load here"
    install -o root -g root -m 0644 "$HERE/firewall.nft" /etc/igsave/firewall.nft
    if ! cmp -s "$HERE/igsave.service" /etc/systemd/system/$SERVICE.service; then
        install -m 0644 "$HERE/igsave.service" /etc/systemd/system/$SERVICE.service
        systemctl daemon-reload
    fi
}

# Only while the service is stopped: then the database is a single file.
backup_database() {
    local data db
    data=$(setting DATA_DIR)
    db=${data:-/var/lib/igsave}/igsave.db
    BACKUP=
    [ -f "$db" ] || return 0
    BACKUP=/var/lib/igsave/backups/igsave-$(date +%Y%m%d-%H%M%S).db
    cp --preserve=mode,ownership "$db" "$BACKUP"
    if [ -s "$db-wal" ]; then
        cp --preserve=mode,ownership "$db-wal" "$BACKUP-wal"
    fi
    DATABASE=$db
    find /var/lib/igsave/backups -maxdepth 1 -name 'igsave-*.db' | sort | head -n "-$KEEP_BACKUPS" \
        | while read -r old; do rm -f "$old" "$old-wal"; done
}

restore_database() {
    [ -n "$BACKUP" ] || return 0
    rm -f "$DATABASE" "$DATABASE-wal" "$DATABASE-shm"
    cp --preserve=mode,ownership "$BACKUP" "$DATABASE"
    if [ -f "$BACKUP-wal" ]; then
        cp --preserve=mode,ownership "$BACKUP-wal" "$DATABASE-wal"
    fi
}

# Waits up to a minute for version $1 to report that it's healthy.
healthy() {
    local listen answer deadline
    listen=$(setting LISTEN)
    deadline=$((SECONDS + 60))
    while [ $SECONDS -lt $deadline ]; do
        answer=$(curl -fsS --max-time 3 "http://${listen:-127.0.0.1:8090}/healthz" 2>/dev/null || true)
        case "$answer" in *'"status":"ok"'*"\"version\":\"$1\""*) return 0 ;; esac
        # systemd keeps restarting it: no need to wait any longer.
        [ "$(systemctl show --property=NRestarts --value $SERVICE)" -lt 3 ] || return 1
        sleep 1
    done
    return 1
}

install_tools
prepare_system

if [ "$START" = no ]; then
    install -m 0755 "$NEW" "$PROGRAM"
    say "igsave $VERSION is installed but not started."
    echo "    1. Edit $ENV_FILE"
    echo "    2. runuser -u igsave -- igsave admin set-password admin    (type the password, then Ctrl+D)"
    echo "    3. systemctl enable --now $SERVICE"
    exit 0
fi

[ -n "$(setting PUBLIC_URL)" ] || die "PUBLIC_URL is missing in $ENV_FILE"

OLD_VERSION=
if [ -x "$PROGRAM" ]; then
    OLD_VERSION=$("$PROGRAM" version | awk '{print $2}' || true)
    install -m 0755 "$PROGRAM" "$PREVIOUS"
fi
say "Stopping igsave; running downloads go back into the queue"
systemctl stop $SERVICE 2>/dev/null || true
backup_database
install -m 0755 "$NEW" "$PROGRAM.new"
mv -f "$PROGRAM.new" "$PROGRAM"
say "Starting igsave $VERSION"
systemctl enable --quiet $SERVICE
systemctl restart $SERVICE
if healthy "$VERSION"; then
    say "igsave $VERSION is up and healthy."
    exit 0
fi

printf 'install.sh: version %s is not healthy. Its last words:\n' "$VERSION" >&2
journalctl -u $SERVICE -n 20 --no-pager -o cat >&2 || true
systemctl stop $SERVICE || true
[ -n "$OLD_VERSION" ] || die "there is no earlier version to go back to"
say "Going back to $OLD_VERSION"
restore_database
install -m 0755 "$PREVIOUS" "$PROGRAM.new"
mv -f "$PROGRAM.new" "$PROGRAM"
systemctl reset-failed $SERVICE 2>/dev/null || true
systemctl restart $SERVICE
if healthy "$OLD_VERSION"; then
    die "the update failed; version $OLD_VERSION is running again with its database"
fi
die "the update failed, and version $OLD_VERSION doesn't start either"
