#!/usr/bin/env bash
# Build tr-pad on a Linux host from this checkout and run it there as a
# systemd user service.
#
#   scripts/pad-install.sh <ssh-host>
#
# Copies the source (no target/, no .git) to ~/.cache/tailremote-client-src
# on the host, builds it there with the host's cargo, installs the binary to
# ~/.local/bin/tr-pad and the unit to ~/.config/systemd/user, then enables
# and restarts it.
set -euo pipefail
cd "$(dirname "$0")/.."

host=${1:?usage: scripts/pad-install.sh <ssh-host>}
src=.cache/tailremote-client-src

rsync -az --delete --exclude target --exclude .git ./ "$host:$src/"
ssh "$host" bash -s <<REMOTE
set -euo pipefail
cd ~/$src
cargo build --release -p tr-pad
install -Dm755 target/release/tr-pad ~/.local/bin/tr-pad
install -Dm644 contrib/tr-pad.service ~/.config/systemd/user/tr-pad.service
systemctl --user daemon-reload
systemctl --user enable tr-pad.service >/dev/null
systemctl --user restart tr-pad.service
sleep 1
systemctl --user --no-pager --lines=3 status tr-pad.service
REMOTE
