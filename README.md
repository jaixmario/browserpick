<div align="center">

# BrowserPick

**A native Windows 11 browser selector built with Rust and WinUI 3.**

Set BrowserPick as your Windows default browser so every link opened from chat apps, terminals, or shortcuts pops up a Windows 11 **Open with**–style chooser to pick the browser or profile you want.

[![CI](https://github.com/jaixmario/browserpick/actions/workflows/ci.yml/badge.svg)](https://github.com/jaixmario/browserpick/actions/workflows/ci.yml)
[![Windows 11](https://img.shields.io/badge/Windows-11%20%2F%20WinUI%203-0078D4?logo=windows&logoColor=white)](https://github.com/jaixmario/browserpick/releases)
[![Rust](https://img.shields.io/badge/Built%20with-Rust-orange?logo=rust)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

<br />

<img src="assets/picker.png" alt="BrowserPick WinUI 3 Link Picker" width="420" />

</div>

---

## Why BrowserPick?

Most link routers wrap Chromium/WebView or draw custom UIs that feel out of place on Windows 11. **BrowserPick** renders directly with **Microsoft WinUI 3** (`DesktopAcrylicBackdrop`, `MicaBackdrop`, Fluent controls, native `AppWindow`, and `PerMonitorV2` DPI scaling) into two small standalone Rust binaries (~1 MB) with zero Electron or WebView2 runtime overhead.

## Features

- **Native Windows 11 "Open with" popup**:
  - Borderless rounded Acrylic dialog that stays out of your taskbar/Alt-Tab switcher and dismisses immediately when you click outside or press `Esc`.
  - Grouped **Default browser**, **Suggested apps**, and **More options** rows with native extracted app icons.
  - **Always** / **Just once** split actions to remember domain rules (`github.com` or wildcard `*.domain.com`) or open once.
  - **Open in Private** toggle (Incognito / InPrivate / Private Window per browser engine).
- **Automatic browser & profile detection**:
  - Discovers installed browsers via `StartMenuInternet` registry keys and common install paths (Chrome, Firefox, Edge, Brave, Arc, Zen, Vivaldi, Opera, LibreWolf, Waterfox, Floorp, Chromium, and custom paths).
  - Detects multiple profiles for **Chromium** (`Local State`) and **Firefox / Gecko** (`profiles.ini`).
  - Automatically excludes itself so you never hit redirect loops.
- **Keyboard-first workflow**:
  - `1`–`9` (or Numpad): Launch that row immediately
  - `↑` / `↓` + `Enter` (or double-click): Navigate and launch
  - `P` or hold `Shift`: Toggle Private / Incognito mode
  - `Ctrl+C` (or `C`): Copy URL to clipboard
  - `Esc` or click anywhere outside: Close without launching
  - Hold `Shift` while clicking a link in another app to bypass a saved domain rule and force the picker.
- **WinUI 3 Setup, Settings & Installer**:
  - Standalone `browserpick-setup.exe` wizard with custom install location picker, Start Menu / Desktop shortcuts, Windows Installed Apps uninstaller, and silent CLI support.
  - Launching `browserpick.exe` with no arguments opens the **Setup & Settings** window (`MicaBackdrop`) to register `HKCU` Default Apps entries (no admin required), jump straight into Windows Default Apps, test the picker, manage detected browsers, switch themes (`System` / `Dark` / `Light`), and edit domain rules.

<details>
<summary>Preview: Native WinUI 3 Installer</summary>
<br />
<img src="assets/installer.png" alt="BrowserPick WinUI 3 Setup Wizard" width="540" />
</details>

---

## Installation

### Option 1: Windows Installer (Recommended)

1. Download **`browserpick-setup.exe`** from the [latest release](https://github.com/jaixmario/browserpick/releases/latest).
2. Run the setup wizard, choose your install location (`%LOCALAPPDATA%\Programs\BrowserPick` or `C:\Program Files\BrowserPick`), and click **Install BrowserPick**.
3. When Windows **Settings → Default apps → BrowserPick** opens, click **Set default** (or assign `HTTP` / `HTTPS` to **BrowserPick**).

Silent install is also supported:

```powershell
.\browserpick-setup.exe --silent --dir "D:\Apps\BrowserPick" --desktop-shortcut
```

### Option 2: Portable Executable

Download **`browserpick.exe`** from [Releases](https://github.com/jaixmario/browserpick/releases/latest), place it in a permanent folder, and run it once with no arguments to click **Register & Open Default Apps**.

### Uninstalling

Remove BrowserPick cleanly from **Windows Settings → Apps → Installed apps → BrowserPick → Uninstall**, or run:

```powershell
browserpick.exe --uninstall
```

---

## CLI Reference

```text
browserpick.exe <url-or-html-file>   Open the browser picker for a link or HTML file
browserpick.exe                      Open Setup & Settings
browserpick.exe --picker <url>       Force picker UI (ignore saved domain rules)
browserpick.exe --register           Register BrowserPick in HKCU for Default Apps
browserpick.exe --unregister         Remove BrowserPick registry keys
browserpick.exe --uninstall          Uninstall app, shortcuts, and registry entries
browserpick.exe --default-settings   Register and open Windows Default Apps
browserpick.exe --status             Print registration and default browser status
browserpick.exe --list               List discovered browsers and profiles
browserpick.exe --help               Show help
```

---

## Configuration

Settings and domain rules live at `%APPDATA%\BrowserPick\config.json`. You can also add portable or non-registered browsers under `custom_browsers`:

```json
{
  "custom_browsers": [
    {
      "name": "My Portable Browser",
      "exe_path": "C:\\Tools\\Browser\\browser.exe",
      "extra_args": []
    }
  ]
}
```

---

## Building from Source

Requirements:
- Windows 10 / 11 (`x86_64-pc-windows-msvc`)
- Rust toolchain (`edition = "2024"`)

Run tests and build both `dist\browserpick.exe` and `dist\browserpick-setup.exe`:

```powershell
.\build-installer.ps1
```

Or build manually with Cargo:

```powershell
cargo test
cargo build --release
cargo build --release --manifest-path installer\Cargo.toml
```

---

## Author & License

Created by **jaideep** ([@jaixmario](https://github.com/jaixmario)).
Licensed under the [MIT License](LICENSE).
