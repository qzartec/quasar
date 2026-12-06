#!/bin/sh
# Install QUASAR Terminal into the user profile (or /usr with --system).
# Build first with: cargo build --release --locked
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
BINARY="$ROOT/target/release/quasar-terminal"
PREFIX="${PREFIX:-$HOME/.local}"
SYSTEM=0

for argument in "$@"; do
    case "$argument" in
        --system) SYSTEM=1 ;;
        --prefix=*) PREFIX="${argument#--prefix=}" ;;
        -h|--help)
            printf 'Usage: %s [--system] [--prefix=PATH]\n' "$0"
            exit 0
            ;;
        *)
            printf 'Unknown argument: %s\n' "$argument" >&2
            exit 2
            ;;
    esac
done

if [ "$SYSTEM" = 1 ]; then
    PREFIX=/usr
    SUDO="sudo"
else
    SUDO=""
fi

if [ ! -x "$BINARY" ]; then
    printf 'Binary not found: %s. Build first with: cargo build --release --locked\n' "$BINARY" >&2
    exit 1
fi

BIN_DIR="$PREFIX/bin"
APP_DIR="$PREFIX/share/applications"
ICON_DIR="$PREFIX/share/icons/hicolor/256x256/apps"

$SUDO install -d "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
$SUDO install -m 0755 "$BINARY" "$BIN_DIR/quasar-terminal"
$SUDO install -m 0644 "$ROOT/packaging/linux/quasar-terminal.desktop" "$APP_DIR/quasar-terminal.desktop"
$SUDO install -m 0644 "$ROOT/assets/codebase-256.png" "$ICON_DIR/codebase.png"

if command -v update-desktop-database >/dev/null 2>&1; then
    $SUDO update-desktop-database "$APP_DIR" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    $SUDO gtk-update-icon-cache -q "$PREFIX/share/icons/hicolor" || true
fi

printf 'QUASAR Terminal installed to %s\n' "$BIN_DIR/quasar-terminal"
printf 'You can enable the ssh:// URL handler in Settings -> SSH URL Handler.\n'
