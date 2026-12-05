# Rewindly — Complete Guide

This guide describes Rewindly 1.0.0 for Windows as of December 5, 2026. The version is recorded in `Cargo.toml`, the client title, EXE properties and MSI installer.

Both x86 (32-bit) and x64 (64-bit) builds are available as standalone Portable EXEs and MSI installers. The four release files are collected in `Releases/1.0.0/`. Direct NVENC is included in x64. The x86 build uses Media Foundation with CPU/GPU acceleration. x86 is another name for the 32-bit build; there is no 86-bit build.

Rewindly records the primary Windows monitor to MP4, captures system audio and microphone input, saves recent gameplay and runs in the system tray. The terminal interface uses `ratatui` and `crossterm`. In the native console window, the logo also uses a WinAPI bitmap renderer.

## Contents

1. [Launch and installation](#1-launch-and-installation)
2. [Data locations](#2-data-locations)
3. [Client layout and controls](#3-client-layout-and-controls)
4. [Tray, background operation and startup](#4-tray-background-operation-and-startup)
5. [Recording](#5-recording)
6. [Video and encoding](#6-video-and-encoding)
7. [WGC and DXGI](#7-wgc-and-dxgi)
8. [Instant replay and buffers](#8-instant-replay-and-buffers)
9. [Audio and microphones](#9-audio-and-microphones)
10. [Separate audio tracks](#10-separate-audio-tracks)
11. [Hotkeys and quick actions](#11-hotkeys-and-quick-actions)
12. [Game folders and Desktop](#12-game-folders-and-desktop)
13. [Gallery](#13-gallery)
14. [Storage management](#14-storage-management)
15. [Profiles](#15-profiles)
16. [Appearance and languages](#16-appearance-and-languages)
17. [PNG, JPG and GIF logos](#17-png-jpg-and-gif-logos)
18. [Notifications, timer and sound cues](#18-notifications-timer-and-sound-cues)
19. [Cloud upload and Explorer integration](#19-cloud-upload-and-explorer-integration)
20. [Hardware panel and diagnostics](#20-hardware-panel-and-diagnostics)
21. [First-run defaults](#21-first-run-defaults)
22. [Project structure](#22-project-structure)
23. [Building and verification](#23-building-and-verification)
24. [Generated files and cleanup](#24-generated-files-and-cleanup)

## 1. Launch and installation

| Architecture | Portable | Installer |
| --- | --- | --- |
| x86 / 32-bit | `Rewindly-1.0.0-windows-x86-portable.exe` | `Rewindly-1.0.0-windows-x86.msi` |
| x64 / 64-bit | `Rewindly-1.0.0-windows-x64-portable.exe` | `Rewindly-1.0.0-windows-x64.msi` |

Download the appropriate files from [GitHub Releases](https://github.com/Farazgun/Rewindly/releases). A Portable build needs only its EXE. No archive extraction or installation is required. The canonical x64 copies also reside in `Releases/Portable/rewindly.exe` and `Releases/Setup/Rewindly.msi` in the working project.

The standard Windows installer offers an installation directory and optional Start menu and desktop shortcuts. Uninstall through the Windows application list. User configuration is stored separately from the installation directory.

FFmpeg is embedded in each EXE: the x86 build contains a 32-bit FFmpeg executable and x64 contains a 64-bit executable. Separate audio tracks do not require a separate `ffmpeg.exe` next to Rewindly. The tool is extracted into a private temporary directory when needed and removed afterward.

Distribution materials include the Rewindly terms, FFmpeg license and build details. The bundled FFmpeg builds use GPLv3; see [the license](vendor/ffmpeg/LICENSE.txt), [x64 build details](vendor/ffmpeg/README.txt) and [x86 build details](vendor/ffmpeg/README-x86.txt). Keep third-party licensing materials when redistributing a complete distribution.

Capture capabilities depend on the Windows build, drivers, GPU and codecs. Older Windows 10 builds have a separate system-audio fallback. There is no Linux distribution.

## 2. Data locations

| Data | Location |
| --- | --- |
| Settings, profiles, colors and imported logos | `%APPDATA%\Rewindly\config.json` |
| Default recordings folder | `%USERPROFILE%\Videos\Rewindly` |
| File index used for automatic deletion | `%LOCALAPPDATA%\Rewindly\library` |
| Application log | `rewindly.log` next to the running EXE |
| Temporary recording and export MP4 files | `%TEMP%\Rewindly\<PID>` |
| Disk replay segments | `%TEMP%\rewindly_buffer` |
| Extracted FFmpeg | A directory with the `rewindly-tools-` prefix in TEMP |

If the persistent configuration is missing, Rewindly attempts to import the old `%TEMP%\rewindly_config.json` into AppData. An existing persistent configuration takes precedence. If neither exists, the application creates default settings.

Settings are written through a temporary file in the same persistent directory before replacing `config.json`. Ordinary TEMP cleanup does not remove this configuration. Imported images and GIF frames are included in the configuration, so their original files are not needed on the next launch.

Custom WAV cues remain external files. The configuration stores their paths, so the selected WAV files must remain accessible.

If configuration data is corrupt or inaccessible, the application reports an error. It does not silently replace damaged user settings with defaults.

## 3. Client layout and controls

The logo, application name and theme dots occupy the left column. The right column has two panels: the upper panel contains menus, settings or the gallery; the lower **Hardware** panel shows Rewindly resource usage.

The main screen provides recording, instant replay, settings and gallery actions. The recording action changes to stop when recording is active.

| Control | Action |
| --- | --- |
| Up / Down | Move between items |
| Enter | Open an item, apply a choice or save input |
| Esc / Back | Cancel input or return one level |
| Home button | Discard unsaved input and return to the main screen |
| Left mouse click | Select an item or activate a button |
| Menu numbers | Select the corresponding item |
| 9 within a section | Go back |
| S outside an input field | Open settings |
| G on the main screen | Open the gallery |
| Q outside an input field | Close the client window and keep running in the tray |
| Ctrl+C in the client | Close the window while background work continues |
| Del in the gallery | Request confirmation before deleting the selected video |

Predefined choices open a separate selection screen. Microphones, toggles, services, FPS, resolution and encoders use this picker. Arbitrary numbers, HEX colors, API URLs and profile names use text fields. File and folder paths use native Windows dialogs.

An arrow marks the active item. While editing, the input row is highlighted. Sections remember their last selected item during the current session. Gallery tabs and selection screens maintain their own positions.

Pasting supports `Paste` events, Bracketed Paste and direct clipboard access when Ctrl+V reaches the application. Backspace removes the entered character.

File and folder dialogs use the Rewindly window as their owner and open above it. Canceling leaves the previous setting unchanged.

The native console uses Consolas at approximately 20 px and a window of about 100×28 characters, adjusted for available screen space. Minimizing is allowed. Maximizing, manual resizing and Ctrl+wheel zoom are restricted. F11 and Alt+Enter handling respects user hotkey bindings.

## 4. Tray, background operation and startup

Closing the client leaves Rewindly in the system tray. Double-click the tray icon with the left mouse button to reopen it.

The tray menu provides **Open Rewindly**, start/stop recording and **Exit**. Use **Exit** to stop the application completely, terminate background tasks and release temporary files.

The main application enforces a single instance. Starting another main process reports that Rewindly is already running. Background `--upload` processes perform a separate task.

The startup option in settings launches Rewindly in the tray when the current user signs in. It stores the path in the current user's `HKCU Run` registry key. After moving a Portable EXE, launch it from its new location to update the startup path.

## 5. Recording

Start recording from the main screen, tray menu or global hotkey. A configurable countdown runs for 0–60 seconds. A value of 0 starts immediately.

Rewindly captures the primary monitor. Settings determine output height; width follows the display aspect ratio and is rounded to an even value. Enabled system audio and microphone signals participate in the recording.

Stopping finalizes the encoder and publishes the MP4 in the save directory. A normal recording filename starts with `Desktop` and includes its date and time, even when stored inside a game's folder.

Capture and saving run in worker threads. Finalizing long recordings, adding audio tracks and moving large files can take time. A save notification confirms completion.

## 6. Video and encoding

Video settings include capture method, encoding, buffer settings and countdown.

| Encoding setting | Options |
| --- | --- |
| Acceleration | GPU or CPU |
| Encoder | Media Foundation; direct NVENC on x64 |
| Resolution | Height of 360, 480, 720, 1080, 1440 or 2160 pixels, or Custom |
| FPS | 30, 60, 75, 120, 144, 165, 180, 240, 360 or Custom |
| Bitrate | Integer megabits per second |
| Codec | H.264, H.265/HEVC or AV1 |

Custom height must be even and within 2–16384. Custom FPS accepts 1–1000. Whether the selected values can be sustained depends on the computer.

Media Foundation uses the Windows encoding subsystem. GPU mode requests hardware acceleration; CPU mode selects software encoding. Media Foundation can use the GPU and does not necessarily mean CPU encoding.

Direct NVENC uses `mini-nvcodec`, the NVIDIA Encode API and D3D11 textures. It is an implemented encoder, not a placeholder. It requires a compatible NVIDIA GPU, driver and codec, and is included only in x64. Capture uses GPU snapshots; individual operations such as DXGI cursor composition may still involve CPU copies.

When `direct_nvenc` has no saved value, the application probes availability and saves the result. An existing user choice takes precedence. If initial direct-NVENC initialization fails, Rewindly can fall back to Media Foundation and logs the reason.

## 7. WGC and DXGI

| Method | Behavior |
| --- | --- |
| WGC | Windows Graphics Capture; the default method |
| DXGI | Desktop Duplication of the primary monitor; does not create the WGC capture border |

For WGC, Rewindly requests borderless capture access and disables the border where Windows supports it. The required API may be unavailable on Windows 10; DXGI is an alternative when the yellow border must be avoided.

DXGI manually composites the cursor, including color and monochrome shapes. This can add CPU overhead because cursor composition may copy the frame through CPU memory. The capture session is recreated after duplication access is lost. Concurrent recording and replay share the monitor's DXGI source.

Screen locking, display-mode changes, exclusive fullscreen and multi-GPU behavior depend on Windows and the driver.

## 8. Instant replay and buffers

When replay is enabled, Rewindly continuously retains a recent interval. The replay hotkey exports the last seconds to a file named `Replay ... .mp4`.

Video buffer settings control method, storage, replay enablement and duration from 1 to 60 seconds. Before the full interval accumulates, the available clip may be shorter.

| Buffer method | Data retained | Main costs |
| --- | --- | --- |
| GPU | Encoded video segments using hardware mode | GPU, VRAM and encoder memory |
| CPU | Encoded video segments using software mode | CPU and encoder memory |
| RAM | Raw frames for later export | Substantial system memory |

RAM or Disk storage applies to the compressed segments produced by GPU/CPU methods. RAM retains these segments in memory. Disk writes temporary MP4 segments of approximately five seconds to `%TEMP%\rewindly_buffer`.

The raw-frame RAM method continues using system memory regardless of the compressed-segment storage setting. It returns an error when insufficient memory is available.

Saving assembles and trims the interval, aligns audio and exports the result. Depending on the path, export can include re-encoding. It is not a simple byte concatenation of MP4 files.

Only one replay export runs at a time. Another request during export reports that the previous replay is still being saved.

The implementation still contains `VecDeque` queues, synchronization and reuse of the previous image to maintain timing when frames are missing. Replay is not guaranteed to contain no duplicate frames and is not a fully lock-free ring.

Disk mode has no hard 80 MB memory limit. Audio buffers, capture textures, encoders, the client and other structures also consume memory. Normal shutdown removes temporary files; a crash can leave some files in TEMP.

## 9. Audio and microphones

Audio settings control system audio, microphone selection, overall and per-application levels, sound cues and separate tracks.

Microphones are selected by name, with **Disable** as the first choice. Rewindly saves the Windows device ID, so a change in device order does not automatically select a different microphone.

System and microphone gains accept 0.0–2.0 in steps of 0.1. Application levels use percentages from 0 to 100. These settings affect the recorded signal.

On Windows build 20348 or newer, Process Loopback captures process audio. It isolates applications and excludes Rewindly's own cues from system audio.

Older Windows 10 builds use shared WASAPI endpoint loopback. System audio recording continues to work, but individual application levels and exclusion of Rewindly audio are limited. A microphone can still physically pick up sound from speakers.

## 10. Separate audio tracks

Enable the separate-application-tracks option in Audio settings. It applies to normal recordings. Instant replay uses a combined audio track.

Separate capture requires Windows build 20348 or newer. Older builds mark the option unavailable. If an imported configuration enables it, recording falls back to mixed audio and logs the limitation.

Rewindly checks active applications approximately once per second and captures their process audio. Streams from the same EXE are grouped into one track. Tracks without nonzero samples are omitted. An enabled microphone receives a separate stream.

During finalization, FFmpeg adds AAC tracks to the video. The video stream is copied without re-encoding during this audio-muxing step. If additional tracks fail, the original recording with mixed audio is retained.

DaVinci Resolve and other editors can read the resulting separate audio streams. Their placement on the timeline depends on the editor's import settings.

## 11. Hotkeys and quick actions

| Action | Default |
| --- | --- |
| Start/stop recording | Ctrl+Shift+F9 |
| Save instant replay | F10 |
| Copy the last saved file's path | Ctrl+Shift+C |

In Hotkeys settings, select an action and hold the desired key or combination for three seconds. Release the keys after assignment. The next press triggers the action.

Single keys, Ctrl/Alt/Shift combinations, F1–F24 and Windows virtual-key codes are supported. Numpad keys are distinct from the top number row. Supported operators include `NumPadSubtract`, `Add`, `Multiply`, `Divide` and `Decimal`. Unknown codes appear as `VK_XX`.

Windows decides whether a particular combination can be registered. Occupied or system-reserved combinations can be rejected. Fn keys that do not generate a separate Windows event cannot be assigned.

O does not open Explorer after saving. Use the copy-path action or open the file from the gallery.

## 12. Game folders and Desktop

Choose the save directory in Storage settings. The default is the current user's `Videos\Rewindly` directory.

When recording or replay is requested, Rewindly checks the foreground window. Recognized games receive a dedicated folder such as `THE FINALS` or `Counter-Strike 2`. Applications, Explorer, the desktop and unrecognized windows use `Desktop`.

The game catalog is built locally from Steam, Epic Games and GOG, and refreshed in the background approximately once per minute. Steam software and utilities are filtered by product type. Fallback mappings cover selected known executables, including THE FINALS processes.

There is no universal list of all Windows games. A manually installed or unrecognized game can be saved under `Desktop`. When recording starts from the client itself, Rewindly is normally the foreground window, so the destination is `Desktop`.

The folder is chosen when the action is requested. Switching windows during a recording does not move it between folders. Existing videos are not automatically reorganized.

## 13. Gallery

The gallery has Video and Instant Replay tabs. It lists folders inside the selected save root and supports opening folders and returning through the parent entry.

Rows show filename, size, time and an open action. MP4 files are sorted by modification time, newest first. The `Replay` filename prefix determines the replay tab.

The total-files counter counts MP4 files directly in the current folder before tab filtering. It does not automatically include nested folders.

Enter or Open sends a file to the Windows shell. Selecting a folder navigates into it.

Del opens a confirmation. Y deletes the file through the filesystem; N or Esc cancels. Deletion is permanent and does not use the Windows Recycle Bin.

There is no screenshot tab or screenshot capture feature in the current client.

## 14. Storage management

Storage settings provide the save directory, retention age and maximum size. A value of zero disables the corresponding retention or size limit.

Cleanup runs when a successfully saved recording or replay is registered. It first removes expired files, then the oldest remaining eligible files until the size limit is met.

Rewindly indexes its own recordings with their size and modification time. Imported or externally modified files are not treated as ordinary automatic-deletion candidates. Files marked as favorites in configuration are protected.

There is no gallery action for marking favorites in the current menu. The `favorite` configuration field and its protection do not imply a complete favorites interface.

The size limit covers indexed files, not all data on the disk. Protected files can keep usage above the limit. Available disk space appears at the bottom of the client.

## 15. Profiles

| Preset | Applied settings |
| --- | --- |
| Games | 144 FPS, 1080p, GPU acceleration, direct NVENC on x64, GPU buffer method |
| Study | 30 FPS, 720p, CPU acceleration, Media Foundation, CPU buffer method |
| Custom | The current combination of user settings |

Create New Profile asks for a unique name of 1–64 characters and saves a configuration snapshot. It includes video, audio, buffer, folder, keys, cloud, appearance and logo settings.

Select Saved Profile opens a list of names and restores the chosen snapshot. The file-mark library and saved-profile list remain shared.

Changing settings after loading a profile does not overwrite its saved snapshot. Create another named profile to preserve a new combination. The Games/Study/Custom indicator is inferred from current parameters rather than tracking the active saved profile's name.

Capture changes apply to the next recording. Settings affecting the active replay buffer may restart replay.

## 16. Appearance and languages

English and Russian are supported. English is the default. Change the language under Appearance and save it in `config.json`.

Client and notification appearance are independent. Each supports a solid background or gradient, two background colors, angle and text color.

Midnight, Forest, Ocean, Ember, Graphite and Dawn presets apply coordinated colors and enable the gradient for the selected section. Individual values can be edited afterward.

HEX input accepts a leading `#` or bare values such as `FF00FF`. Values are normalized to `#RRGGBB`. At 0°, gradients run top to bottom; at 90°, left to right.

The dots below the logo quickly change the client theme. Theme changes do not require stopping a recording.

## 17. PNG, JPG and GIF logos

Load Logo in Appearance opens a native dialog for PNG, JPG, JPEG and GIF files. Canceling or an import error preserves the current logo.

| Format | Limits | Rendering |
| --- | --- | --- |
| PNG/JPG | Up to 20 MiB; decoder limits of 8192×8192 and 64 MiB | Normalized within 32×32 while preserving aspect ratio |
| GIF | Up to 20 MiB, 1024×1024 source pixels and 300 frames | Cached within 320×320 and rendered as a bitmap in the native Windows console |

GIF frames play in a loop. Frame delays are clamped to 33–60000 ms, limiting very fast animation to approximately 30 FPS.

GIF frames and transparency are stored in compressed form inside `config.json`. Animation updates the logo area without sending the entire animation over the control channel for every frame.

The native console uses a 32-bit DIB. Transparent areas reveal Rewindly's current background, including gradients. Edges are not drawn as font glyphs, so ClearType does not introduce colored seams. The source aspect ratio is preserved.

Logo modes are Color, Monochrome and Standard. Standard restores the embedded white rewind arrows against the current theme and keeps the imported logo in configuration for later reuse.

An external terminal host or unavailable bitmap control falls back to lower-detail character rendering. Previously cached 32×32 GIFs remain compatible. Reimport the original GIF to recover detail.

## 18. Notifications, timer and sound cues

Notifications settings separately control recording, replay and upload messages, and the recording timer.

Events use a custom top overlay. Timer and banner windows stay above ordinary windows without taking focus. Capture exclusion is requested through `WDA_EXCLUDEFROMCAPTURE`.

Long text wraps and message height adapts to its contents. Animation interpolates position and opacity; fading out takes about 0.25 seconds. Visibility over exclusive fullscreen applications depends on the game mode and Windows.

Recording messages can also reach the Windows notification center. Its behavior depends on system and user settings.

Audio settings allow separate WAV cues for start, stop and replay saving. Each cue can be up to 10 seconds long. A system sound is used when no custom file is selected.

Uploads show an animated progress message with dots changing approximately every 500 ms. The result replaces it with a copied-link message or an error.

## 19. Cloud upload and Explorer integration

| Service | Implementation |
| --- | --- |
| Gofile | Anonymous multipart upload to `https://upload.gofile.io/uploadfile`; the response supplies the link |
| Filebin | Upload to a new unique bin and return its link |
| Custom | User-supplied API URL and multipart file field; expects a plain HTTP(S) URL in response |

The current menu does not use API keys. Catbox, Litterbox, Savedly and other removed choices are unavailable. An unsupported service in an old configuration is replaced with Gofile.

HTTP requests have a five-minute timeout. Successful uploads copy the URL to the clipboard. HTTP errors or invalid responses produce a diagnostic message.

Third-party services may change their policies, availability and retention periods. Links can be public. An implemented service is not guaranteed to be reachable from every network.

Explorer integration in Cloud settings registers Upload to Rewindly for the current user. This registry entry does not require administrator rights. It launches the current EXE with `--upload` and the selected file path. On Windows 11 it may appear in the classic additional-options context menu.

The context-menu icon uses `LogoRewindly.ico` next to the EXE when present, otherwise the embedded EXE icon. After moving a Portable EXE, launch it with integration enabled to refresh the registered path.

Command-line usage:

```powershell
rewindly.exe --upload "C:\Videos\clip.mp4"
rewindly.exe --upload "C:\Videos\clip.mp4" --service Gofile
rewindly.exe --background
```

The gallery does not currently have a publish action. Use Explorer or the command line for uploads.

## 20. Hardware panel and diagnostics

Hardware metrics refresh approximately once per second in a worker thread. They cover Rewindly and its child processes, including the client window.

| Metric | Meaning |
| --- | --- |
| CPU | Application CPU time normalized by logical processor count |
| GPU | Highest available GPU-engine usage among Rewindly processes |
| RAM | Combined working set |
| VRAM | Available estimate of dedicated GPU memory for the processes |
| Private | Combined private memory usage |
| I/O | Read and write rates |
| Processes | Successfully sampled processes and the discovered process-tree size |

GPU and VRAM depend on system counters. Unavailable measurements show N/A. GPU usage is not the total load of the entire graphics card.

For recording, encoder, audio or upload issues, inspect `rewindly.log` next to the EXE. It records errors, encoder fallback and replay frame-delivery statistics.

## 21. First-run defaults

| Setting | Default |
| --- | --- |
| Language | English |
| Capture | WGC |
| Height / FPS / bitrate | 1080p / 30 FPS / 10 Mbps |
| Codec | H.264 |
| Acceleration | GPU |
| Direct NVENC | Availability probe when no saved choice exists; x64 only |
| System audio | Enabled, gain 1.0 |
| Microphone | Disabled |
| Separate tracks | Disabled |
| Replay | Enabled, 10 seconds |
| Buffer method / storage | GPU / RAM |
| Countdown | 3 seconds |
| Notifications and timer | Enabled |
| Windows startup and Explorer integration | Disabled |
| Cloud | Gofile |
| Automatic deletion | Disabled |
| Logo | Standard white rewind arrows |

Existing configuration takes precedence over these defaults. Applying a profile changes its corresponding settings.

## 22. Project structure

| Path | Purpose |
| --- | --- |
| `src/main.rs`, `src/ui.rs` | Startup, client events and state |
| `src/console.rs`, `src/console_window.rs`, `src/terminal_ui.rs` | Client process, console behavior and menu rendering |
| `src/console_bitmap.rs`, `src/logo_art.rs`, `src/logo.mask` | Bitmap rendering, images and GIFs |
| `src/config.rs`, `src/theme.rs`, `src/i18n.rs` | Persistent settings, themes and translations |
| `src/recorder.rs`, `src/session.rs` | Recording and its worker task |
| `src/replay.rs`, `src/replay/` | Replay buffers and export |
| `src/encoder.rs`, `src/nvenc.rs` | Media Foundation and direct NVENC |
| `src/audio.rs`, `src/audio/` | System, application and microphone audio |
| `src/overlay.rs`, `src/notifications.rs` | Timer, banners and sound cues |
| `src/destinations.rs`, `src/library.rs` | Game folders, gallery and automatic deletion |
| `src/cloud.rs` | Cloud upload and Explorer registration |
| `src/tray.rs`, `src/startup.rs`, `src/singleton.rs` | Tray, startup and single-instance protection |
| `src/metrics.rs`, `src/cache.rs`, `src/bundled.rs` | Hardware metrics, temporary files and embedded FFmpeg |
| `locales/` | English and Russian translations embedded in the EXE |
| `vendor/windows-capture/` | Modified capture library with DXGI support |
| `vendor/ffmpeg/` | Compressed FFmpeg executables, licenses and build information |
| `packaging/` | MSI sources, terms and packaging script |
| `Releases/` | Ready-to-use Portable and MSI distributions |
| `target/wix/` | WiX tools for rebuilding MSI packages |
| `UserDataBackup/` | Local backups of user configurations, logs and videos |

`UserDataBackup` is not a live settings directory or part of the distribution. It remains local because it contains user videos.

## 23. Building and verification

Development requires Rust with the MSVC toolchain, C++ Build Tools, Windows SDK and a resource compiler. Commands below assume an x64 MSVC host.

```powershell
cargo check
cargo fmt --check
cargo clippy --release -- -D warnings
cargo build --release --locked

rustup target add i686-pc-windows-msvc
cargo build --release --target i686-pc-windows-msvc --locked
```

The x64 output is `target/release/rewindly.exe`. The x86 output is `target/i686-pc-windows-msvc/release/rewindly.exe`. NVENC dependencies are included only in x64. Each architecture embeds the matching FFmpeg executable.

Place WiX 3 tools in `target/wix`, then build the distribution files:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/build-release.ps1 -Architecture x64
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/build-release.ps1 -Architecture x86
```

The packaging script writes standalone EXEs, MSI installers and `SHA256SUMS.txt` to `Releases/1.0.0/`. It validates EXE architecture and matching EXE/MSI versions. The x64 run also updates the canonical Portable and Setup folders. Installing MSI is not required to build or check a Portable EXE.

During preparation of the architecture builds, the x86 test run passed 78 tests, skipped 17 ignored tests and filtered out two environment-dependent tests. After embedding the architecture-specific FFmpeg, a targeted x86 test confirmed its PE architecture, execution with an empty PATH and cleanup after use. Both release builds, formatting checks and x64 Clippy passed. Package checks verified architecture, version, file sizes and checksums for all four release assets.

Earlier Windows checks covered native file/folder dialogs, ownership and placement above a test window, transparent GIF backgrounds, bitmap pixels and frame changes.

Some hardware, network and visual tests are marked `ignored` and run separately. Cloud tests perform real uploads to external services.

Compilation and automated tests do not establish FPS, latency or memory usage on another computer. The x86 tests ran under 64-bit Windows, not a native 32-bit installation. Exclusive fullscreen, multi-GPU systems and different Windows 10 builds need checks on the target hardware.

## 24. Generated files and cleanup

[README.md](README.md) is the repository overview. This file is the detailed guide. [RELEASE_NOTES.md](RELEASE_NOTES.md) provides English text for the 1.0 release page.

Old reports, superseded executables and obsolete packaging results are not needed to build the current application. Cargo build outputs and intermediate packaging files under `target/` are reproducible. Removing build caches makes the next build slower because dependencies must be compiled again.

Preserve source files, embedded translations, icons, logo resources, vendored libraries and licensing materials. Keep user backups separate from cleanup. `UserDataBackup/` and generated versioned release directories are excluded from Git.

The current release uses individual EXE and MSI assets without ZIP archives. Earlier `Releases/1.0.1/` assets were removed when the version was restored to 1.0.0 before publication.
