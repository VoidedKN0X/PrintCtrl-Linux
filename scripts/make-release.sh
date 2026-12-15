#!/bin/sh
# Builds the phone release tarball: PrintCtrl-Linux-<version>-aarch64-alpine.tar.gz
# (printctrl, icon, desktop entry, install.sh).
set -eu
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh scripts/build-phone.sh --release
R=target/release-pkg/PrintCtrl-Linux-$V-aarch64-alpine
rm -rf "$R"; mkdir -p "$R"
cp target/aarch64-unknown-linux-musl/release/printctrl "$R/"
cp data/com.vknxworks.PrintCtrl.desktop data/com.vknxworks.PrintCtrl.metainfo.xml data/icons/com.vknxworks.PrintCtrl.png LICENSE "$R/"
cat > "$R/install.sh" <<'INST'
#!/bin/sh
# Installs PrintCtrl for the current user (no root). Run on the phone:  sh install.sh
# Needs: gtk4.0 libadwaita gnome-keyring and GStreamer (camera for QR codes, timelapses)
#   sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good gst-plugins-rs-gtk4 gst-plugin-pipewire gst-libav
set -eu
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
install -m 755 printctrl ~/.local/bin/
sed "s#^Exec=printctrl#Exec=$HOME/.local/bin/printctrl#" com.vknxworks.PrintCtrl.desktop > ~/.local/share/applications/com.vknxworks.PrintCtrl.desktop
install -m 644 com.vknxworks.PrintCtrl.png ~/.local/share/icons/hicolor/256x256/apps/
pkill -x printctrl 2>/dev/null || true
gtk4-update-icon-cache -q -t -f ~/.local/share/icons/hicolor 2>/dev/null || true
update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
echo "PrintCtrl installed. Open it from the app grid."
INST
chmod +x "$R/install.sh"
tar -czf "$R.tar.gz" -C target/release-pkg "$(basename "$R")"
sha256sum "$R.tar.gz" | sed 's# .*/#  #' > "$R.tar.gz.sha256"
echo "$R.tar.gz"
