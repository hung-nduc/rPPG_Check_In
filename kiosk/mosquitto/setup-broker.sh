#!/bin/sh
# Sets up or refreshes the project broker, as plutonium (no sudo). Run from this folder after
# the hub has started once (it makes <data>/mqtt.secrets and <data>/tls/). Safe to re-run:
# it rebuilds the hashed password file from mqtt.secrets and restarts the broker.
set -eu
DATA="${RPPG_DATA:-$HOME/rppg-hub-data}"
DIR="$HOME/rppg/mosquitto"
IMAGE=docker.io/library/eclipse-mosquitto:2
for f in "$DATA/mqtt.secrets" "$DATA/tls/hub.crt" "$DATA/tls/hub.key"; do
    [ -r "$f" ] || { echo "missing $f: start the hub once first" >&2; exit 1; }
done
mkdir -p "$DIR/data" "$HOME/.config/containers/systemd"
install -m 644 mosquitto.conf "$DIR/mosquitto.conf"
install -m 644 rppg.acl "$DIR/rppg.acl"
# Hash the plaintext user:password lines (mosquitto_passwd -U), never printing them.
umask 077
grep -E '^[a-z0-9]+:' "$DATA/mqtt.secrets" > "$DIR/passwd.new"
podman run --rm -v "$DIR:/w" "$IMAGE" mosquitto_passwd -U /w/passwd.new
mv "$DIR/passwd.new" "$DIR/passwd"
chmod 600 "$DIR/passwd"
install -m 644 rppg-mosquitto.container "$HOME/.config/containers/systemd/rppg-mosquitto.container"
systemctl --user daemon-reload
systemctl --user restart rppg-mosquitto.service
sleep 2
systemctl --user is-active rppg-mosquitto.service
