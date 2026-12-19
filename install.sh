#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

APP_ID="io.github.eluzaridze.autoclicker"
BIN_DIR="$HOME/.local/bin"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="$DATA_DIR/applications"
ICON_DIR="$DATA_DIR/icons/hicolor/scalable/apps"
BIN_PATH="$BIN_DIR/autoclicker"
DESKTOP_PATH="$APP_DIR/$APP_ID.desktop"
ICON_PATH="$ICON_DIR/$APP_ID.svg"

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f "$BIN_PATH" "$DESKTOP_PATH" "$ICON_PATH"
    echo "Autoclicker удалён."
    exit 0
fi

echo "==> Сборка release-версии"
cargo build --release

echo "==> Установка бинарника в $BIN_PATH"
mkdir -p "$BIN_DIR"
install -m 755 target/release/autoclicker "$BIN_PATH"

echo "==> Установка .desktop и иконки"
mkdir -p "$APP_DIR" "$ICON_DIR"
sed "s|^Exec=.*|Exec=$BIN_PATH|" autoclicker.desktop > "$DESKTOP_PATH"
install -m 644 assets/autoclicker.svg "$ICON_PATH"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$DATA_DIR/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "==> Готово. Запуск: $BIN_PATH или «Auto Clicker» в меню приложений."

if ! id -nG "$USER" | tr ' ' '\n' | grep -qx "input"; then
    echo
    echo "ВНИМАНИЕ: пользователь $USER пока не состоит в группе input."
    echo "Глобальные горячие клавиши не будут работать, пока вы не выполните:"
    echo "    sudo usermod -aG input $USER"
    echo "и не перелогинитесь (или не перезагрузите компьютер)."
    echo "Кнопки «Старт»/«Стоп» в окне работают и без этого."
fi
