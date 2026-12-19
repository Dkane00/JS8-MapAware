#!/usr/bin/env bash
# Install JS8-MapAware for this user (no sudo): the program, its icon and a
# menu entry. Add --desktop for a desktop icon too.
#
#   cargo build --release
#   tools/install-linux.sh [--desktop]
#
# Also works from an unpacked release download (the program sits next to
# the tools folder there).
#
# Run it again after each new build to update. tools/install-linux.sh
# --uninstall removes everything it installed (your settings and data stay).
set -euo pipefail
cd "$(dirname "$0")/.."

BIN="$HOME/.local/bin"
ICONS="$HOME/.local/share/icons/hicolor"
APPS="$HOME/.local/share/applications"
DESK="$(xdg-user-dir DESKTOP 2>/dev/null || echo "$HOME/Desktop")"
NAME=js8-mapaware

if [[ "${1:-}" == "--uninstall" ]]; then
    command rm -f "$BIN/$NAME" "$APPS/$NAME.desktop" "$DESK/$NAME.desktop" "$ICONS/scalable/apps/$NAME.svg"
    for n in 16 22 24 32 48 64 128 256 512; do command rm -f "$ICONS/${n}x${n}/apps/$NAME.png"; done
    echo "JS8-MapAware removed (settings in ~/.config/JS8-MapAware and data in ~/.local/share/JS8-MapAware were kept)."
    exit 0
fi

if [[ -x target/release/$NAME ]]; then
    PROG="target/release/$NAME"      # built from source
elif [[ -x $NAME ]]; then
    PROG="$NAME"                     # unpacked release download
else
    echo "Build it first: cargo build --release" >&2
    exit 1
fi

install -Dm755 "$PROG" "$BIN/$NAME"
install -Dm644 "assets/icon/$NAME.svg" "$ICONS/scalable/apps/$NAME.svg"
for n in 16 22 24 32 48 64 128 256 512; do
    install -Dm644 "assets/icon/$NAME-$n.png" "$ICONS/${n}x${n}/apps/$NAME.png"
done

mkdir -p "$APPS"
cat > "$APPS/$NAME.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=JS8-MapAware
GenericName=JS8 station map
Comment=Receive-only map of the stations JS8Call hears
Exec=$BIN/$NAME
Icon=$NAME
Terminal=false
Categories=HamRadio;Network;
Keywords=JS8;JS8Call;map;ham;radio;
StartupWMClass=$NAME
DESKTOP

if [[ "${1:-}" == "--desktop" ]]; then
    mkdir -p "$DESK"
    install -m755 "$APPS/$NAME.desktop" "$DESK/$NAME.desktop"
    # Mint / GNOME desktops only start launchers marked trusted.
    gio set "$DESK/$NAME.desktop" metadata::trusted true 2>/dev/null || true
fi

command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t -f "$ICONS" 2>/dev/null || true
command -v update-desktop-database >/dev/null && update-desktop-database -q "$APPS" 2>/dev/null || true
echo "Installed: $BIN/$NAME, menu entry JS8-MapAware${1:+ and desktop icon}."
