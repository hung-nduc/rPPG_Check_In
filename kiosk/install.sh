#!/bin/sh
# Install the heart/home mode switch on the kiosk PC. Run there as root:
#   sudo sh install.sh [--mode heart|home]
# Idempotent. Adds files only; the home-server repo's own kiosk files are not overwritten
# (the existing kiosk.service is changed through a drop-in). Without --mode it does not
# switch anything now; what it does change is what the NEXT boot (or next `kiosk-mode`)
# starts, see "first install" below. Undo with uninstall.sh.
set -eu
PATH=/usr/sbin:/usr/bin:/sbin:/bin
cd "$(dirname "$0")"

OWNER=plutonium
STATE_DIR=/var/lib/rppg
MARKER=$STATE_DIR/home-mode
HUB_BIN=/opt/rppg-hub/rppg-hub

[ "$(id -u)" -eq 0 ] || { echo "run with sudo" >&2; exit 1; }

want=
case "${1:-}" in
"") ;;
--mode)
    want=${2:-}
    case "$want" in
    heart | home) ;;
    *)
        echo "usage: sh install.sh [--mode heart|home]" >&2
        exit 2
        ;;
    esac
    ;;
*)
    echo "usage: sh install.sh [--mode heart|home]" >&2
    exit 2
    ;;
esac

id "$OWNER" >/dev/null 2>&1 || { echo "user $OWNER not found" >&2; exit 1; }
[ -f /etc/systemd/system/kiosk.service ] || {
    echo "/etc/systemd/system/kiosk.service is missing: install the home-server kiosk first" >&2
    exit 1
}
[ -x /usr/local/bin/kiosk-session ] || {
    echo "/usr/local/bin/kiosk-session is missing: install the home-server kiosk first" >&2
    exit 1
}
for f in curl runuser visudo; do
    command -v "$f" >/dev/null 2>&1 || { echo "needed command not found: $f" >&2; exit 1; }
done

home=$(getent passwd "$OWNER" | cut -d: -f6)
uid=$(id -u "$OWNER")

# Create a directory owned by plutonium, with each missing parent owned by plutonium too
# (install -d would make the parents root-owned).
mkdir_owner() {
    if [ "$1" = "$home" ] || [ -d "$1" ]; then return 0; fi
    mkdir_owner "$(dirname "$1")"
    install -d -m 755 -o "$OWNER" -g "$OWNER" "$1"
}

# --- system side -------------------------------------------------------------------
first_install=0
[ -d "$STATE_DIR" ] || first_install=1
install -d -m 755 -o root -g root "$STATE_DIR"

install -m 755 -o root -g root kiosk-mode /usr/local/bin/kiosk-mode
install -m 755 -o root -g root rppg-kiosk-session /usr/local/bin/rppg-kiosk-session
visudo -cf sudoers-kiosk-mode >/dev/null
install -m 440 -o root -g root sudoers-kiosk-mode /etc/sudoers.d/kiosk-mode
install -d -m 755 -o root -g root /etc/systemd/system/kiosk.service.d
install -m 644 -o root -g root kiosk.service.d/rppg.conf /etc/systemd/system/kiosk.service.d/rppg.conf
# PC speaker for the hub's buzzer (PROTOCOL section 14): plutonium may write to that one device.
install -m 644 -o root -g root 99-rppg-pcspkr.rules /etc/udev/rules.d/99-rppg-pcspkr.rules
udevadm control --reload-rules
udevadm trigger --subsystem-match=input --attr-match=name='PC Speaker' || true

# --- plutonium's side --------------------------------------------------------------
unit_dir=$home/.config/systemd/user
mkdir_owner "$unit_dir/magicmirror.service.d"
mkdir_owner "$unit_dir/gamepad.service.d"
install -m 644 -o "$OWNER" -g "$OWNER" rppg-hub.service "$unit_dir/rppg-hub.service"
install -m 644 -o "$OWNER" -g "$OWNER" magicmirror-rppg.conf "$unit_dir/magicmirror.service.d/rppg.conf"
install -m 644 -o "$OWNER" -g "$OWNER" gamepad-rppg.conf "$unit_dir/gamepad.service.d/rppg.conf"

mkdir_owner "$home/.config/rppg-hub"
if [ ! -e "$home/.config/rppg-hub/env" ]; then
    install -m 600 -o "$OWNER" -g "$OWNER" rppg-hub.env.example "$home/.config/rppg-hub/env"
    echo "created $home/.config/rppg-hub/env: put the MQTT password in it"
fi
mkdir_owner "$home/rppg-hub-data"
install -d -m 755 -o "$OWNER" -g "$OWNER" /opt/rppg-hub # where the hub binary goes
install -d -m 755 -o "$OWNER" -g "$OWNER" /opt/rppg-display # where the Display app goes

# --- first install: do not leave the screen without a program -------------------------
# A missing marker means heart mode. If the hub binary is not there yet, heart mode would
# boot into an empty page, so start in home mode until the owner has put the binary in
# place and run `kiosk-mode heart`. (Today's behaviour either way until then.)
if [ "$first_install" -eq 1 ] && [ ! -x "$HUB_BIN" ] && [ -z "$want" ]; then
    : >"$MARKER"
    chmod 644 "$MARKER"
    echo "hub binary $HUB_BIN not found: starting in home mode; run 'kiosk-mode heart' once it is installed"
fi

# --- reload systemd -----------------------------------------------------------------
systemctl daemon-reload
if [ -d "/run/user/$uid" ]; then
    uctl() {
        runuser -u "$OWNER" -- env "XDG_RUNTIME_DIR=/run/user/$uid" \
            "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$uid/bus" systemctl --user "$@"
    }
    uctl daemon-reload
    # Starts at boot in heart mode (the unit's condition skips it in home mode).
    uctl enable rppg-hub.service
else
    echo "warning: no user manager for $OWNER running (is linger on?). Then run as $OWNER:" >&2
    echo "  systemctl --user daemon-reload && systemctl --user enable rppg-hub.service" >&2
fi

if [ -e "$MARKER" ]; then cur=home; else cur=heart; fi
echo "installed. Mode on record: $cur (applies at next boot or next kiosk-mode switch)"
[ -x "$HUB_BIN" ] || echo "note: $HUB_BIN is not installed yet (see kiosk/README.md, building the hub)"
[ -x /opt/rppg-display/rppg-display ] ||
    echo "note: /opt/rppg-display/rppg-display is not installed: the screen falls back to Chromium (see kiosk/README.md, building the Display app)"

if [ -n "$want" ]; then
    /usr/local/bin/kiosk-mode "$want"
fi
