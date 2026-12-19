# Auto Clicker

[Русская версия](README.ru.md)

A native auto clicker for **Linux (Wayland/X11)** and **Windows**, built with Rust, GTK4 and libadwaita. It supports global hotkeys, random delays, and has a bilingual interface (English/Russian) with a dark theme by default.

## Features

- Click interval in milliseconds.
- Three delay modes:
  - **Fixed** — always the base interval;
  - **± Jitter** — random value in the `base ± jitter` range;
  - **Range** — random value between minimum and maximum.
- Mouse button selection: left, right, middle.
- Global hotkeys that work in any application:
  - separate **Start** binding;
  - separate **Stop** binding;
  - separate **Toggle** binding.
- Record shortcuts directly in the window: click **Record** and press the keys; `Esc` cancels recording.
- Modifier support: `Ctrl`, `Alt`, `Shift`, `Super` (Windows key on Windows).
- Clicks are performed at the current cursor position (the cursor does not move).
- Click counter, running status, and manual **Start**/**Stop** buttons.
- Two interface languages: Russian and English. The default is chosen from the system locale (`LANG` on Linux), and can be changed under **Interface**.
- Theme: system, dark, or light. Dark is the default.
- Settings are saved to `~/.config/autoclicker/config.json` on Linux and `%APPDATA%\autoclicker\config.json` on Windows.

Default hotkeys: `F6` — start, `F7` — stop, `F8` — toggle.

## Requirements

### Linux

- Linux with GTK4 and libadwaita installed.
- Rust and Cargo for building from source.
- Access to `/dev/uinput` for mouse emulation. Usually already allowed via the active session's `uaccess` ACL.
- Read access to `/dev/input/event*` for keyboard input. This is provided either by membership in the `input` group or by an ACL that the app requests via sudo at startup.

On the first launch, if keyboard access is unavailable, the app shows a dialog asking for your sudo password. The password is used only to run the following one-time command:

```bash
sudo sh -c 'setfacl -m "u:$USER":r /dev/input/event*'
```

Global hotkeys then work immediately without logging out. Alternatively, add yourself to the `input` group and log in again:

```bash
sudo usermod -aG input $USER
```

Without keyboard access the app still starts: clicking and the **Start**/**Stop** buttons work, but global hotkeys are unavailable (a warning with an **Enter password** button is shown).

### Windows

- Windows 10/11 (64-bit).
- No administrator rights or sudo are required: clicks use `SendInput`, and global hotkeys use a low-level keyboard hook (`WH_KEYBOARD_LL`).
- Prebuilt Windows builds are published on the [Releases](https://github.com/Eluzaridze/AutoClicker-for-Linux/releases) page and as CI artifacts. The archive contains `autoclicker.exe`, required DLLs, and runtime data. Extract the whole folder and run `autoclicker.bat` (it sets the required runtime paths before launching `autoclicker.exe`).

## Installation

### AUR (Arch Linux)

The `autoclicker` package is being prepared for AUR publication. Once published:

```bash
yay -S autoclicker
```

The package is built from the sources in this repository: <https://github.com/Eluzaridze/AutoClicker-for-Linux>.

### Build and install from source on Linux

```bash
git clone https://github.com/Eluzaridze/AutoClicker-for-Linux.git
cd AutoClicker-for-Linux
./install.sh
```

The script builds the release binary and installs:

- `~/.local/bin/autoclicker` — executable;
- `~/.local/share/applications/io.github.eluzaridze.autoclicker.desktop` — menu entry;
- `~/.local/share/icons/hicolor/scalable/apps/io.github.eluzaridze.autoclicker.svg` — icon.

Run it with `~/.local/bin/autoclicker` or the **Auto Clicker** menu entry.

Uninstall:

```bash
./install.sh --uninstall
```

Run without installing:

```bash
cargo run --release
```

### Build from source on Windows (MSYS2 UCRT64)

Install [MSYS2](https://www.msys2.org/), open the **UCRT64** shell, and run:

```bash
pacman -S --needed mingw-w64-ucrt-x86_64-rust mingw-w64-ucrt-x86_64-gcc \
  mingw-w64-ucrt-x86_64-pkgconf mingw-w64-ucrt-x86_64-gtk4 \
  mingw-w64-ucrt-x86_64-libadwaita mingw-w64-ucrt-x86_64-adwaita-icon-theme
git clone https://github.com/Eluzaridze/AutoClicker-for-Linux.git
cd AutoClicker-for-Linux
cargo build --release
```

The executable is `target/release/autoclicker.exe`. The GitHub Actions workflow in `.github/workflows/windows.yml` shows how to bundle the DLLs and runtime files into a portable ZIP archive.

## Usage

1. Launch the app.
2. Set the interval and delay mode.
3. Optionally rebind hotkeys with the **Record** button, and choose the language and theme under **Interface**.
4. Press **Start** in the window or the global start hotkey — the clicker starts clicking at the current cursor position.
5. Stop with the **Stop** button or the global stop/toggle hotkey.

Clicks never get stuck: when stopping or closing the window, the mouse button is always released.

## Configuration

The file `~/.config/autoclicker/config.json` (on Windows `%APPDATA%\autoclicker\config.json`) is created and updated automatically. Example:

```json
{
  "base_ms": 100,
  "mode": "jitter",
  "jitter_ms": 20,
  "min_ms": 80,
  "max_ms": 150,
  "button": "left",
  "start_hotkey": { "mods": [], "key": "KEY_F6" },
  "stop_hotkey": { "mods": [], "key": "KEY_F7" },
  "toggle_hotkey": { "mods": ["ctrl", "shift"], "key": "KEY_F8" },
  "language": "ru",
  "theme": "dark"
}
```

- `mode`: `fixed`, `jitter`, `range`.
- `button`: `left`, `right`, `middle`.
- `key`: key name in evdev-style notation (for example `KEY_F6`, `KEY_A`, `KEY_SPACE`); the same names are used on both platforms.
- `mods`: list of modifiers (`ctrl`, `alt`, `shift`, `super`).
- `language`: `ru` or `en`.
- `theme`: `system`, `dark`, or `light` (default `dark`).

## How it works

- **Clicks (Linux).** A virtual mouse is created via `/dev/uinput` (device name `autoclicker-virtual-mouse`) with relative axes and mouse buttons. Button press/release events are sent through evdev, so the cursor coordinates do not change.
- **Hotkeys (Linux).** A separate thread enumerates keyboards in `/dev/input` and reads events through `evdev`. The `autoclicker-virtual-mouse` device is ignored so the clicker does not react to its own events. Key auto-repeat is ignored — only physical presses trigger actions.
- **Wayland.** The approach does not depend on X11: input emulation goes through the kernel (`uinput`), so it works in COSMIC, GNOME, KDE, and other Wayland compositors.
- **Windows.** Clicks are sent via `SendInput`, and global hotkeys are intercepted with a low-level keyboard hook (`WH_KEYBOARD_LL`). No administrator rights are needed.

## Tests

```bash
cargo test
```

Unit tests cover interval sampling (including bounds and the 1 ms minimum), config serialization, and hotkey labels.

On Linux there is an integration test that creates a virtual mouse and virtual keyboard and checks clicks, hotkeys, and shortcut recording. It requires access to `/dev/input` (the `input` group):

```bash
cargo test -- --ignored --nocapture
```

## Project structure

```
src/
├── main.rs      — GTK application entry point, Linux integration test
├── config.rs    — settings model, JSON, hotkeys
├── clicker.rs   — clicker thread, uinput/SendInput mouse, delay sampling
├── hotkeys.rs   — global hotkey capture (evdev / WH_KEYBOARD_LL)
├── i18n.rs      — Russian and English UI strings
└── ui.rs        — GTK4/libadwaita window, theme and language switching
assets/
└── autoclicker.svg
autoclicker.desktop
LICENSE            — Apache-2.0
install.sh
.github/workflows/ — CI and Windows build
```
