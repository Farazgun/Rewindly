# Rewindly

*Lightweight screen recorder and instant replay for Windows, built in Rust.*

[![Version](https://img.shields.io/badge/Version-1.0.0-blue)](../../releases)
![Platform](https://img.shields.io/badge/Platform-Windows-0078D4)
![Language](https://img.shields.io/badge/Language-Rust-orange)
[![License](https://img.shields.io/badge/License-Custom-lightgrey)](packaging/License.txt)

🎯 [Features](#features) · 🚀 [Quick Start](#quick-start) · 📸 [Screenshots](#screenshots) · 🛠️ [Build from Source](#build-from-source) · 📄 [License](#license) · 📚 [Documentation](DOCUMENTATION.md)

![Rewindly main screen with the standard logo and Hardware panel](docs/images/rewindly-default.png)

<a id="features"></a>
## ✨ Features

- [x] Screen recording and instant replay with a configurable 1–60 second replay window.
- [x] Direct NVIDIA NVENC encoding and Media Foundation with CPU/GPU options.
- [x] WGC and DXGI Desktop Duplication capture, including cursor support.
- [x] System audio, microphone input and per-application Process Loopback Audio on supported Windows builds.
- [x] Separate application audio tracks for recordings on Windows build 20348 or newer.
- [x] RAM or disk storage for compressed replay segments.
- [x] Keyboard and mouse controls, single-key hotkeys and distinct Numpad bindings.
- [x] Custom PNG/JPG/GIF logos with transparency, client themes and notification styling.
- [x] Cloud upload through Gofile, Filebin or a custom endpoint, with links copied to the clipboard.
- [x] Windows Explorer integration, tray controls and optional startup with Windows.
- [x] Recording folders grouped by detected games, a folder-based gallery and storage retention limits.
- [x] Named settings profiles and persistent configuration in `%APPDATA%\Rewindly\config.json`.
- [x] English and Russian interfaces with embedded translations.

Hardware encoding, codecs and process audio features depend on the GPU, drivers and Windows build. Cloud availability depends on the selected service.

Windows x64 and x86 (32-bit) packages are available as Portable EXE and MSI. Direct NVENC is included in x64. The x86 build uses Media Foundation with CPU/GPU acceleration. Packages are collected in `Releases/1.0.0/`.

<a id="quick-start"></a>
## 🚀 Quick Start

1. Download the Portable EXE for your Windows architecture from [Releases](../../releases).
2. Launch the downloaded EXE. No archive or additional files are required.
3. Use **Ctrl+Shift+F9** to start or stop recording, or **F10** to save an instant replay.

An **MSI installer** is available on the same Releases page, with installation folder and shortcut options. The repository also contains the current [Portable files](Releases/Portable/) and [MSI package](Releases/Setup/).

Closing the client leaves Rewindly running in the system tray. Double-click the tray icon to reopen it, or choose **Exit** from its menu to quit completely.

Settings, profiles and imported logos persist in `%APPDATA%\Rewindly\config.json`. Recordings default to `%USERPROFILE%\Videos\Rewindly`. FFmpeg is embedded in the EXE and extracted temporarily when needed.

<a id="screenshots"></a>
## 📸 Screenshots

### Custom appearance

Personalize Rewindly with your own PNG/JPG/GIF logo, background colors, gradients and text colors. Client and notification themes can be configured independently.

![Rewindly with a custom pixel-art logo and personalized theme](docs/images/rewindly-customized.png)

Screenshots show the Russian interface. English is also available in settings.

<a id="build-from-source"></a>
## 🛠️ Build from Source

Install Rust with the **MSVC toolchain**, **C++ Build Tools** and the **Windows SDK**. From the repository root, run

```powershell
cargo build --release
.\target\release\rewindly.exe
```

To rebuild the Portable and MSI packages, place WiX 3 tools in `target/wix` and run

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/build-release.ps1 -Architecture x64
```

<a id="license"></a>
## 📄 License

Rewindly currently uses custom terms. Copyright © 2026 Farazgun. All rights reserved. See the [Rewindly terms](packaging/License.txt).

The bundled FFmpeg builds are licensed under **GNU GPLv3**. Their [license](vendor/ffmpeg/LICENSE.txt), [x64 build information](vendor/ffmpeg/README.txt) and [x86 build information](vendor/ffmpeg/README-x86.txt) are included in the repository. Third-party components retain their respective licenses.

## 📚 Documentation

For full details, see [DOCUMENTATION.md](DOCUMENTATION.md).

For the 1.0 release description and download guide, see [RELEASE_NOTES.md](RELEASE_NOTES.md).

## Why I built this

I originally made Rewindly for myself. Medal and the NVIDIA App kept freezing or crashing right when I needed them, so I decided to build something of my own. The goal was simple: keep system overhead low and have a recorder I could rely on.

AI helped me along the way too. Calling it a roughly 50/50 effort would be fair.

Eventually, I decided to share the source instead of keeping it to myself. Feel free to fork it, experiment, and build your own versions. That's pretty much the story :D
