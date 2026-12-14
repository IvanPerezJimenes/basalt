#!/usr/bin/env bash
# Instala Basalt como aplicación de escritorio: binario, iconos, asociación de
# archivos .sql y entrada del menú.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="$DATA_HOME/applications"
ICON_DIR="$DATA_HOME/icons/hicolor"
MIME_DIR="$DATA_HOME/mime/packages"
DESKTOP_FILE="$APP_DIR/basalt.desktop"
BIN="$BIN_DIR/basalt"

echo "› compilando Basalt (release)…"
(cd "$ROOT" && cargo build --release)

echo "› instalando binario en $BIN"
install -Dm755 "$ROOT/target/release/basalt" "$BIN"

echo "› instalando iconos"
install -Dm644 "$ROOT/assets/basalt.svg" "$ICON_DIR/scalable/apps/basalt.svg"
for size in 512 256 128 64 48 32; do
    src="$ROOT/assets/basalt-$size.png"
    [ -f "$src" ] || continue
    install -Dm644 "$src" "$ICON_DIR/${size}x${size}/apps/basalt.png"
done

echo "› registrando tipo de archivo .sql"
install -Dm644 "$ROOT/assets/basalt-mime.xml" "$MIME_DIR/basalt.xml"
if command -v update-mime-database >/dev/null; then
    update-mime-database "$DATA_HOME/mime"
fi

echo "› creando lanzador de escritorio"
mkdir -p "$APP_DIR"
sed "s|^Exec=.*|Exec=$BIN %F|" "$ROOT/assets/basalt.desktop" > "$DESKTOP_FILE"
chmod 644 "$DESKTOP_FILE"

if command -v update-desktop-database >/dev/null; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -f -t "$ICON_DIR" >/dev/null 2>&1 || true
fi

echo "› asociando .sql con Basalt"
xdg-mime default basalt.desktop text/x-sql || true
xdg-mime default basalt.desktop application/sql || true

echo
echo "Listo. Basalt está en $BIN"
echo "  • menú de aplicaciones: Basalt"
echo "  • doble clic en .sql: abre Basalt con el archivo cargado"
echo "  • terminal: basalt archivo.sql · basalt --help"
