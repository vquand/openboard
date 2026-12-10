#!/bin/sh
# Installs OpenBoard for this user: the `openboard` executable (the app, and the agent command when
# given arguments), a desktop entry, and the icon. Nothing needs root.
#
# From a release download: run ./install.sh in the unpacked folder; it installs the binary beside it.
# From the source: it builds first. Needs Rust (rustup) and the GTK 4 headers:
#   sudo apt install build-essential libgtk-4-dev
# The font and the other app icons are inside the binary.
set -eu
cd "$(dirname "$0")"

if [ -x ./openboard ] && [ -f ./openboard.png ]; then
  binary=./openboard icon=./openboard.png
else
  cargo build --release
  binary=target/release/openboard icon=../site/shared/icons/columns-dark.png
fi

bin="${XDG_BIN_HOME:-$HOME/.local/bin}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
id=io.github.igorsyrbu.OpenBoard

install -Dm755 "$binary" "$bin/openboard"
# An icon already chosen in Settings stays.
[ -f "$data/icons/hicolor/256x256/apps/$id.png" ] || install -Dm644 "$icon" "$data/icons/hicolor/256x256/apps/$id.png"
mkdir -p "$data/applications"
# The full path: launchers don't always have ~/.local/bin on their PATH.
cat > "$data/applications/$id.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=OpenBoard
Comment=Plan. Organize. Execute.
Exec=$bin/openboard
Icon=$id
Categories=Office;ProjectManagement;
StartupWMClass=$id
DESKTOP

# GNOME finds icons through hicolor's icon-theme.cache when there is one; a cache written before
# the icon was added hides it, and the launcher shows the generic icon. Rebuild an existing cache
# only: a new one would hide icons other apps add later without rebuilding it, and without a cache
# GTK reads the folders directly.
if [ -f "$data/icons/hicolor/icon-theme.cache" ]; then
  for tool in gtk-update-icon-cache gtk4-update-icon-cache; do
    if command -v "$tool" >/dev/null 2>&1; then
      "$tool" -f -t -q "$data/icons/hicolor" || true
      break
    fi
  done
fi
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true

echo "installed $bin/openboard"
