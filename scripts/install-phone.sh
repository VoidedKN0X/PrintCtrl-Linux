#!/bin/sh
# Build PrintCtrl for the phone here, then install it into the phone user's ~/.local
# (no root needed): binary, app-grid entry and icon.
#   PHONE=user@172.16.42.1 scripts/install-phone.sh
set -eu
cd "$(dirname "$0")/.."
PHONE="${PHONE:-user@172.16.42.1}"
SSH_OPTS="${SSH_OPTS:-}"
PROFILE="${PROFILE:-release}"
sh scripts/build-phone.sh --profile "$PROFILE"
tar -cf - -C target/aarch64-unknown-linux-musl/"$PROFILE" printctrl -C "$PWD/data" com.vknxworks.PrintCtrl.desktop -C "$PWD/data/icons" com.vknxworks.PrintCtrl.png |
ssh $SSH_OPTS "$PHONE" 'set -e
  d=$(mktemp -d); tar -xf - -C "$d"
  mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
  install -m 755 "$d/printctrl" ~/.local/bin/printctrl
  sed "s#^Exec=printctrl#Exec=$HOME/.local/bin/printctrl#" "$d/com.vknxworks.PrintCtrl.desktop" > ~/.local/share/applications/com.vknxworks.PrintCtrl.desktop
  install -m 644 "$d/com.vknxworks.PrintCtrl.png" ~/.local/share/icons/hicolor/256x256/apps/
  # A running background instance keeps the old binary: restart it.
  pkill -x printctrl 2>/dev/null || true
  rm -rf "$d"
  gtk4-update-icon-cache -q -t -f ~/.local/share/icons/hicolor 2>/dev/null || true
  update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
  for m in x-scheme-handler/printctrl; do xdg-mime default com.vknxworks.PrintCtrl.desktop $m 2>/dev/null || true; done
  echo "installed: ~/.local/bin/printctrl"'
