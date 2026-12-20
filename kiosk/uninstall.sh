#!/bin/sh
# Remove the mode switch and restore today's behaviour: kiosk.service runs
# /usr/local/bin/kiosk-session again, MagicMirror starts at boot, the hub does not.
#   sudo sh uninstall.sh
# Leaves the hub binary (/opt/rppg-hub), its data (~plutonium/rppg-hub-data) and its env
# file alone; delete them by hand if you want them gone.
set -eu
PATH=/usr/sbin:/usr/bin:/sbin:/bin

OWNER=plutonium
[ "$(id -u)" -eq 0 ] || { echo "run with sudo" >&2; exit 1; }
home=$(getent passwd "$OWNER" | cut -d: -f6)
uid=$(id -u "$OWNER")
unit_dir=$home/.config/systemd/user

uctl() {
    runuser -u "$OWNER" -- env "XDG_RUNTIME_DIR=/run/user/$uid" \
        "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$uid/bus" systemctl --user "$@"
}
have_user_manager=0
[ -d "/run/user/$uid" ] && have_user_manager=1

# The hub must be stopped before MagicMirror comes back (both want port 8080).
if [ "$have_user_manager" -eq 1 ]; then
    uctl disable --now rppg-hub.service 2>/dev/null || true
fi
rm -f "$unit_dir/rppg-hub.service" "$unit_dir/magicmirror.service.d/rppg.conf" "$unit_dir/gamepad.service.d/rppg.conf"
rmdir "$unit_dir/gamepad.service.d" 2>/dev/null || true
rmdir "$unit_dir/magicmirror.service.d" 2>/dev/null || true
rm -f /etc/systemd/system/kiosk.service.d/rppg.conf
rm -f /etc/udev/rules.d/99-rppg-pcspkr.rules
udevadm control --reload-rules
udevadm trigger --subsystem-match=input --attr-match=name='PC Speaker' || true
rmdir /etc/systemd/system/kiosk.service.d 2>/dev/null || true
rm -f /etc/sudoers.d/kiosk-mode /usr/local/bin/kiosk-mode /usr/local/bin/rppg-kiosk-session
rm -f /var/lib/rppg/home-mode
rmdir /var/lib/rppg 2>/dev/null || true

systemctl daemon-reload
if [ "$have_user_manager" -eq 1 ]; then
    uctl daemon-reload
    uctl start magicmirror.service || true
    uctl start gamepad.service || true
    # heart mode removed the Tailscale forward of 8080 to MagicMirror: put it back.
    command -v tailscale >/dev/null 2>&1 && tailscale serve --bg --https=8080 http://127.0.0.1:8080 >/dev/null 2>&1 || true
else
    echo "warning: no user manager for $OWNER; start MagicMirror yourself" >&2
fi
systemctl try-restart --no-block kiosk.service
echo "removed. MagicMirror and the original kiosk-session are back."
