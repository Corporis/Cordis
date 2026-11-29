#!/bin/sh
# Tether: keep a Cloudflare Tunnel connector running for this account, with
# no root (Decisions/0025). Run detached by Tether over SSH; re-running it is
# safe. `uninstall` as the first argument takes everything away again.
#
# What it touches, and nothing else:
#   ~/.local/share/tether/cloudflared       the connector, from GitHub
#   ~/.local/share/tether/run-tunnel.sh     the loop cron starts at boot
#   ~/.config/tether/tunnel.env             TUNNEL_TOKEN=…, mode 0600
#   ~/.config/systemd/user/tether-tunnel.service
#   ~/.local/state/tether/install.status    progress, one line, for Tether
#   ~/.local/state/tether/tunnel.log        the connector's own output
#   a `# tether-tunnel` line in the crontab, when there is no systemd
#
# The token is read from tunnel.env, never from an argument: an argument is
# in every other account's `ps`.
set -u
umask 077

SHARE="$HOME/.local/share/tether"
CONF="$HOME/.config/tether"
STATE="$HOME/.local/state/tether"
BIN="$SHARE/cloudflared"
RUN="$SHARE/run-tunnel.sh"
ENVF="$CONF/tunnel.env"
UNIT_DIR="$HOME/.config/systemd/user"
UNIT="$UNIT_DIR/tether-tunnel.service"
STATUS="$STATE/install.status"
LOG="$STATE/tunnel.log"
REPO="cloudflare/cloudflared"

mkdir -p "$SHARE" "$CONF" "$STATE"

# One line Tether reads: `<step> <detail>`. The last one wins.
status() { printf '%s\n' "$*" >"$STATUS.part" && mv -f "$STATUS.part" "$STATUS"; }
fail() { status "failed $*"; exit 1; }

fetch() { # url destination
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 --connect-timeout 20 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -T 20 -O "$2" "$1"
    else
        return 127
    fi
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d' ' -f1
    else
        return 127
    fi
}

has_systemd() {
    command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1
}

stop_loop() {
    if [ -f "$STATE/run-tunnel.pid" ]; then
        kill "$(cat "$STATE/run-tunnel.pid")" 2>/dev/null
        rm -f "$STATE/run-tunnel.pid"
    fi
    pkill -u "$(id -u)" -f "$BIN tunnel" 2>/dev/null
}

without_cron_line() {
    crontab -l 2>/dev/null | grep -v '# tether-tunnel$'
}

if [ "${1:-}" = "uninstall" ]; then
    status "removing"
    if has_systemd; then
        systemctl --user disable --now tether-tunnel.service >/dev/null 2>&1
        rm -f "$UNIT"
        systemctl --user daemon-reload >/dev/null 2>&1
    fi
    if command -v crontab >/dev/null 2>&1; then
        without_cron_line | crontab - 2>/dev/null
    fi
    stop_loop
    rm -f "$BIN" "$RUN" "$ENVF"
    status "removed"
    exit 0
fi

[ -s "$ENVF" ] || fail "no-token"
chmod 600 "$ENVF"

case "$(uname -s)" in
    Linux) ;;
    *) fail "unsupported-system $(uname -s)" ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) ARCH=amd64 ;;
    aarch64 | arm64) ARCH=arm64 ;;
    armv7l | armv6l | arm) ARCH=arm ;;
    i386 | i686) ARCH=386 ;;
    *) fail "unsupported-arch $(uname -m)" ;;
esac

# The release, and the checksum its notes publish for this build. A proxy in
# the environment is used: curl and wget read `https_proxy` themselves.
status "downloading"
RELEASE="$STATE/release.json"
fetch "https://api.github.com/repos/$REPO/releases/latest" "$RELEASE" || fail "no-github"
TAG=$(grep -o '"tag_name": *"[^"]*"' "$RELEASE" | head -n1 | sed 's/.*"\([^"]*\)"$/\1/')
WANT=$(grep -o "cloudflared-linux-$ARCH: *[0-9a-f]\{64\}" "$RELEASE" | head -n1 | grep -o '[0-9a-f]\{64\}$')
[ -n "$TAG" ] || fail "no-release"
[ -n "$WANT" ] || fail "no-checksum"

if [ -x "$BIN" ] && [ "$(sha256 "$BIN" 2>/dev/null)" = "$WANT" ]; then
    : # this release is already here
else
    fetch "https://github.com/$REPO/releases/download/$TAG/cloudflared-linux-$ARCH" "$BIN.part" ||
        fail "download"
    GOT=$(sha256 "$BIN.part") || fail "no-sha256"
    if [ "$GOT" != "$WANT" ]; then
        rm -f "$BIN.part"
        fail "checksum"
    fi
    chmod 700 "$BIN.part" && mv -f "$BIN.part" "$BIN"
fi
rm -f "$RELEASE"

cat >"$RUN" <<EOF
#!/bin/sh
# Started by cron at boot when this account has no systemd (Tether).
umask 077
echo \$\$ >"$STATE/run-tunnel.pid"
while :; do
    set -a; . "$ENVF"; set +a
    "$BIN" tunnel --no-autoupdate run >>"$LOG" 2>&1
    sleep 5
done
EOF
chmod 700 "$RUN"

status "starting"
if has_systemd; then
    mkdir -p "$UNIT_DIR"
    cat >"$UNIT" <<EOF
[Unit]
Description=Tether tunnel (cloudflared)
After=network-online.target

[Service]
EnvironmentFile=%h/.config/tether/tunnel.env
ExecStart=%h/.local/share/tether/cloudflared tunnel --no-autoupdate run
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
EOF
    systemctl --user daemon-reload || fail "systemd"
    systemctl --user enable tether-tunnel.service >/dev/null 2>&1 || fail "systemd"
    systemctl --user restart tether-tunnel.service || fail "systemd"
    # Without lingering the service stops when the last login ends. Allowed
    # for oneself on most systems; refused on some, and then said.
    if loginctl enable-linger "$(id -un)" >/dev/null 2>&1; then
        status "running systemd"
    else
        status "running systemd-no-linger"
    fi
else
    command -v crontab >/dev/null 2>&1 || fail "no-supervisor"
    stop_loop
    { without_cron_line; echo "@reboot sh $RUN # tether-tunnel"; } | crontab - || fail "cron"
    nohup sh "$RUN" >/dev/null 2>&1 </dev/null &
    status "running cron"
fi
