use crate::notifications::Cue;
use crate::{
    Error, Event, audio, cache, config, console, hotkeys, library, replay::Replay, session, tray,
};
use config::{Codec, Config, Encoder};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
fn on(value: bool) -> &'static str {
    if value {
        crate::i18n::t("on")
    } else {
        crate::i18n::t("off")
    }
}
fn menu(page: &str, cfg: &Config, recording: bool) -> Vec<(&'static str, String)> {
    let items: Vec<(&str, String)> = match page {
        "Видео" => vec![
            (
                "capture_method",
                crate::i18n::f(
                    "capture-method",
                    &[("arg0", cfg.capture_method.to_string())],
                ),
            ),
            ("Кодирование", crate::i18n::t("menu-encoding").into()),
            ("Буфер", crate::i18n::t("menu-buffer").into()),
            (
                "countdown",
                crate::i18n::f("countdown", &[("arg0", cfg.countdown_seconds.to_string())]),
            ),
        ],
        "Кодирование" => vec![
            (
                "1",
                crate::i18n::f("acceleration", &[("arg0", cfg.encoder.to_string())]),
            ),
            (
                "backend",
                crate::i18n::f(
                    "encoder",
                    &[(
                        "arg0",
                        (if cfg.direct_nvenc {
                            crate::i18n::t("nvenc-direct")
                        } else {
                            "Media Foundation"
                        })
                        .to_string(),
                    )],
                ),
            ),
            (
                "2",
                crate::i18n::f("resolution", &[("arg0", cfg.resolution.to_string())]),
            ),
            ("3", format!("FPS: {}", cfg.fps)),
            (
                "4",
                crate::i18n::f("bitrate", &[("arg0", cfg.bitrate_mbps.to_string())]),
            ),
            (
                "5",
                crate::i18n::f("codec", &[("arg0", format!("{:?}", cfg.codec))]),
            ),
        ],
        "Буфер" => vec![
            (
                "method",
                crate::i18n::f(
                    "buffer-method",
                    &[
                        ("arg0", cfg.buffer_method.to_string()),
                        (
                            "arg1",
                            (if cfg.buffer_method == config::BufferMethod::Ram {
                                crate::i18n::t("ram-warning")
                            } else {
                                ""
                            })
                            .to_string(),
                        ),
                    ],
                ),
            ),
            (
                "storage",
                crate::i18n::f(
                    "buffer-storage",
                    &[("arg0", format!("{:?}", cfg.buffer_storage))],
                ),
            ),
            (
                "14",
                crate::i18n::f(
                    "replay-toggle",
                    &[("arg0", (on(cfg.replay_enabled)).to_string())],
                ),
            ),
            (
                "9",
                crate::i18n::f("replay-length", &[("arg0", cfg.replay_seconds.to_string())]),
            ),
        ],
        "Звук" => vec![
            ("apps", crate::i18n::t("menu-apps").into()),
            (
                "6",
                crate::i18n::f(
                    "system-audio",
                    &[("arg0", (on(cfg.audio_enabled)).to_string())],
                ),
            ),
            (
                "7",
                crate::i18n::f("microphone", &[("arg0", (on(cfg.mic_enabled)).to_string())]),
            ),
            (
                "10",
                crate::i18n::f(
                    "system-volume",
                    &[("arg0", format!("{:.1}", cfg.system_volume))],
                ),
            ),
            (
                "11",
                crate::i18n::f("mic-volume", &[("arg0", format!("{:.1}", cfg.mic_volume))]),
            ),
            (
                "sound_start",
                crate::i18n::f(
                    "start-sound",
                    &[(
                        "arg0",
                        (cfg.sound_start_path
                            .as_deref()
                            .or(cfg.custom_sound_path.as_deref())
                            .and_then(|p| std::path::Path::new(p).file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or(crate::i18n::t("system-wav")))
                        .to_string(),
                    )],
                ),
            ),
            (
                "sound_stop",
                crate::i18n::f(
                    "stop-sound",
                    &[(
                        "arg0",
                        (cfg.sound_stop_path
                            .as_deref()
                            .or(cfg.custom_sound_path.as_deref())
                            .and_then(|p| std::path::Path::new(p).file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or(crate::i18n::t("system-wav")))
                        .to_string(),
                    )],
                ),
            ),
            (
                "sound_replay",
                crate::i18n::f(
                    "replay-sound",
                    &[(
                        "arg0",
                        (cfg.sound_replay_path
                            .as_deref()
                            .and_then(|p| std::path::Path::new(p).file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or(crate::i18n::t("system-wav")))
                        .to_string(),
                    )],
                ),
            ),
            (
                "separate_audio",
                crate::i18n::f(
                    "separate-audio",
                    &[(
                        "arg0",
                        (if audio::apps::can_exclude_feedback() {
                            on(cfg.separate_audio_tracks)
                        } else {
                            crate::i18n::t("audio-unavailable")
                        })
                        .into(),
                    )],
                ),
            ),
        ],
        "Клавиши" => vec![
            (
                "12",
                crate::i18n::f("record-hotkey", &[("arg0", cfg.hotkey.to_string())]),
            ),
            (
                "13",
                crate::i18n::f("replay-hotkey", &[("arg0", cfg.replay_hotkey.to_string())]),
            ),
        ],
        "Внешний вид" => vec![
            ("language", crate::i18n::t("language").into()),
            ("Клиент", crate::i18n::t("menu-client").into()),
            (
                "Стиль уведомлений",
                crate::i18n::t("menu-notifications").into(),
            ),
            ("logo_path", crate::i18n::t("logo-load").into()),
            (
                "logo_mode",
                crate::i18n::f(
                    "logo-mode",
                    &[(
                        "arg0",
                        (crate::i18n::label(&cfg.logo_mode.to_string())).to_string(),
                    )],
                ),
            ),
        ],
        "Клиент" => vec![
            ("client_preset", crate::i18n::t("gradient-presets").into()),
            (
                "gradient_toggle",
                crate::i18n::f(
                    "gradient",
                    &[("arg0", (on(cfg.background_gradient)).to_string())],
                ),
            ),
            (
                "bg_first",
                crate::i18n::f(
                    "background-first",
                    &[("arg0", cfg.background_first.to_string())],
                ),
            ),
            (
                "bg_second",
                crate::i18n::f(
                    "background-second",
                    &[("arg0", cfg.background_second.to_string())],
                ),
            ),
            (
                "client_text",
                crate::i18n::f("text-color", &[("arg0", cfg.client_text.to_string())]),
            ),
            (
                "bg_angle",
                crate::i18n::f("angle", &[("arg0", cfg.background_angle.to_string())]),
            ),
        ],
        "Стиль уведомлений" => vec![
            ("notice_preset", crate::i18n::t("gradient-presets").into()),
            (
                "notice_toggle",
                crate::i18n::f(
                    "gradient",
                    &[("arg0", (on(cfg.notice_gradient)).to_string())],
                ),
            ),
            (
                "notice_first",
                crate::i18n::f(
                    "background-first",
                    &[("arg0", cfg.notice_first.to_string())],
                ),
            ),
            (
                "notice_second",
                crate::i18n::f(
                    "background-second",
                    &[("arg0", cfg.notice_second.to_string())],
                ),
            ),
            (
                "notice_text",
                crate::i18n::f("text-color", &[("arg0", cfg.notice_text.to_string())]),
            ),
            (
                "notice_angle",
                crate::i18n::f("angle", &[("arg0", cfg.notice_angle.to_string())]),
            ),
        ],
        "Настройки" => vec![
            (
                "autostart",
                crate::i18n::f("autostart", &[("arg0", on(cfg.autostart).into())]),
            ),
            ("Внешний вид", crate::i18n::t("menu-appearance").into()),
            ("Видео", crate::i18n::t("menu-video").into()),
            ("Звук", crate::i18n::t("menu-audio").into()),
            ("Клавиши", crate::i18n::t("menu-hotkeys").into()),
            ("Уведомления", crate::i18n::t("menu-notifications").into()),
            ("Облако", crate::i18n::t("menu-cloud").into()),
            (
                "Профили",
                crate::i18n::f(
                    "profile-current",
                    &[(
                        "arg0",
                        (if cfg.fps == 144
                            && cfg.resolution == 1080
                            && cfg.encoder == Encoder::Gpu
                            && cfg.direct_nvenc
                            && cfg.buffer_method == config::BufferMethod::Gpu
                        {
                            crate::i18n::t("profile-games")
                        } else if cfg.fps == 30
                            && cfg.resolution == 720
                            && cfg.encoder == Encoder::Cpu
                            && !cfg.direct_nvenc
                            && cfg.buffer_method == config::BufferMethod::Cpu
                        {
                            crate::i18n::t("profile-study")
                        } else {
                            crate::i18n::t("profile-own")
                        })
                        .to_string(),
                    )],
                ),
            ),
            ("Хранилище", crate::i18n::t("menu-storage").into()),
        ],
        "Хранилище" => vec![
            (
                "8",
                crate::i18n::f("folder", &[("arg0", cfg.output_dir.clone())]),
            ),
            (
                "storage_days",
                crate::i18n::f(
                    "storage-days",
                    &[(
                        "arg0",
                        (cfg.auto_delete_days
                            .map_or(crate::i18n::t("off").into(), |v| v.to_string()))
                        .to_string(),
                    )],
                ),
            ),
            (
                "storage_gb",
                crate::i18n::f(
                    "storage-limit",
                    &[(
                        "arg0",
                        (cfg.max_storage_gb
                            .map_or(crate::i18n::t("off").into(), |v| v.to_string()))
                        .to_string(),
                    )],
                ),
            ),
        ],
        "Профили" => vec![
            ("profile_game", crate::i18n::t("profile-game-preset").into()),
            (
                "profile_study",
                crate::i18n::t("profile-study-preset").into(),
            ),
            ("profile_custom", crate::i18n::t("profile-custom").into()),
            ("profile_create", crate::i18n::t("profile-create").into()),
            ("profile_load", crate::i18n::t("profile-load").into()),
        ],
        "Облако" => {
            let mut rows = vec![(
                "cloud_service",
                crate::i18n::f("cloud-service", &[("arg0", cfg.cloud_service.to_string())]),
            )];
            if cfg.cloud_service == "Custom" {
                rows.push((
                    "cloud_field",
                    crate::i18n::f("cloud-field", &[("arg0", cfg.cloud_field.to_string())]),
                ));
                rows.push((
                    "cloud_url",
                    crate::i18n::f("cloud-url", &[("arg0", cfg.cloud_url.to_string())]),
                ));
            }
            rows.push((
                "explorer",
                crate::i18n::f(
                    "explorer",
                    &[("arg0", (on(cfg.explorer_integration)).to_string())],
                ),
            ));
            rows
        }
        "Уведомления" => vec![
            (
                "show_timer",
                crate::i18n::f("show-timer", &[("arg0", (on(cfg.show_timer)).to_string())]),
            ),
            (
                "notify_recording",
                crate::i18n::f(
                    "notify-recording",
                    &[("arg0", (on(cfg.notify_recording)).to_string())],
                ),
            ),
            (
                "notify_replay",
                crate::i18n::f(
                    "notify-replay",
                    &[("arg0", (on(cfg.notify_replay)).to_string())],
                ),
            ),
            (
                "notify_upload",
                crate::i18n::f(
                    "notify-upload",
                    &[("arg0", (on(cfg.notify_upload)).to_string())],
                ),
            ),
        ],
        _ => vec![
            (
                "rec",
                if recording {
                    crate::i18n::t("menu-stop")
                } else {
                    crate::i18n::t("menu-start")
                }
                .into(),
            ),
            ("replay", crate::i18n::t("menu-replay").into()),
            ("Настройки", crate::i18n::t("menu-settings").into()),
            ("gallery", crate::i18n::t("menu-gallery").into()),
        ],
    };

    let mut items = items;
    if page != "Главная" {
        items.push(("back", crate::i18n::t("menu-back").into()));
    }
    items
}
fn choice_options<'a>(
    id: &str,
    cfg: &'a Config,
    mics: &'a [(String, String)],
) -> Option<Vec<&'a str>> {
    Some(match id {
        "client_preset" | "notice_preset" => crate::theme::GRADIENTS.iter().map(|p| p.0).collect(),
        "language" => vec!["English", "Русский"],
        "logo_mode" => vec!["Цветной", "Монохромный", "Стандартный"],
        "1" => vec!["GPU", "CPU"],
        "5" => vec!["H264", "H265", "AV1"],
        "2" => vec!["360", "480", "720", "1080", "1440", "2160", "Custom"],
        "3" => vec![
            "30", "60", "75", "120", "144", "165", "180", "240", "360", "Custom",
        ],
        "cloud_service" => vec!["Gofile", "Filebin", "Custom"],
        "profile_load" => cfg.profiles.keys().map(String::as_str).collect(),
        "7" => std::iter::once("Выключить")
            .chain(mics.iter().map(|(_, name)| name.as_str()))
            .collect(),
        "6" | "14" | "show_timer" | "notify_recording" | "notify_replay" | "notify_upload"
        | "explorer" | "separate_audio" | "autostart" | "gradient_toggle" | "notice_toggle"
        | "show_logo" | "rounded_borders" => vec!["Включить", "Выключить"],
        "storage" => vec!["Ram", "Disk"],
        "method" => vec!["GPU", "CPU", "RAM"],
        "capture_method" => vec!["WGC", "DXGI"],
        "backend" => vec!["Media Foundation", "NVENC (прямой)"],
        _ => return None,
    })
}
fn set_microphone(cfg: &mut Config, index: usize, mics: &[(String, String)]) -> Result<(), Error> {
    if index == 0 {
        cfg.mic_enabled = false;
    } else {
        cfg.mic_device_id = Some(
            mics.get(index - 1)
                .ok_or(crate::i18n::t("error-device"))?
                .0
                .clone(),
        );
        cfg.mic_enabled = true;
    }
    Ok(())
}
fn enter_folder(folder: &mut std::path::PathBuf, name: &str) {
    if name == "../" {
        folder.pop();
    } else {
        *folder = std::path::PathBuf::from(name.trim_end_matches('/'));
    }
}
fn insert_edit(value: &mut String, replace: &mut bool, text: &str) {
    if *replace {
        value.clear();
        *replace = false;
    }
    value.push_str(text);
}
fn hint(choice: &str) -> &'static str {
    match choice.trim() {
        "bg_first" | "bg_second" | "client_text" | "notice_first" | "notice_second"
        | "notice_text" => crate::i18n::t("hint-hex"),
        "bg_angle" | "notice_angle" => crate::i18n::t("hint-angle"),
        "10" | "11" => crate::i18n::t("hint-volume"),
        "12" | "13" => crate::i18n::t("hint-hotkey"),
        "2" => crate::i18n::t("hint-height"),
        "3" => crate::i18n::t("hint-fps"),
        "4" => crate::i18n::t("hint-mbps"),
        "15" => crate::i18n::t("hint-hex-example"),
        "9" => crate::i18n::t("hint-replay"),
        "profile_name" => crate::i18n::t("hint-profile"),
        "cloud_url" => crate::i18n::t("hint-url"),
        "cloud_field" => crate::i18n::t("hint-field"),
        "countdown" => crate::i18n::t("hint-countdown"),
        "storage_days" => crate::i18n::t("hint-days"),
        "storage_gb" => crate::i18n::t("hint-limit"),
        _ => crate::i18n::t("hint-value"),
    }
}
fn apply(next: &mut Config, choice: &str, value: &str) -> Result<(), Error> {
    match (choice.trim(), value) {
        (
            "bg_first" | "bg_second" | "client_text" | "notice_first" | "notice_second"
            | "notice_text",
            v,
        ) => {
            let v = format!("#{}", v.trim().trim_start_matches('#'));
            if crate::theme::hex(&v).is_none() {
                return Err(crate::i18n::t("error-hex").into());
            }
            match choice {
                "bg_first" => next.background_first = v.to_ascii_uppercase(),
                "bg_second" => next.background_second = v.to_ascii_uppercase(),
                "client_text" => next.client_text = v.to_ascii_uppercase(),
                "notice_first" => next.notice_first = v.to_ascii_uppercase(),
                "notice_second" => next.notice_second = v.to_ascii_uppercase(),
                _ => next.notice_text = v.to_ascii_uppercase(),
            }
        }
        ("bg_angle" | "notice_angle", v) => {
            let n: f32 = v.trim().parse()?;
            if !n.is_finite() || !(0.0..=360.0).contains(&n) {
                return Err(crate::i18n::t("error-angle").into());
            }
            if choice == "bg_angle" {
                next.background_angle = n;
            } else {
                next.notice_angle = n;
            }
        }

        ("1", "1") => next.encoder = Encoder::Gpu,
        ("1", "2") => next.encoder = Encoder::Cpu,
        ("2", _) => next.resolution = value.parse()?,
        ("3", _) => next.fps = value.parse()?,
        ("4", _) => next.bitrate_mbps = value.parse()?,
        ("5", "1") => next.codec = Codec::H264,
        ("5", "2") => next.codec = Codec::H265,
        ("5", "3") => next.codec = Codec::AV1,
        ("6", "0" | "1") => next.audio_enabled = value == "1",
        ("10", _) => next.system_volume = value.parse()?,
        ("11", _) => next.mic_volume = value.parse()?,
        ("12", _) => next.hotkey = value.into(),
        ("13", _) => next.replay_hotkey = value.into(),
        ("14", "0" | "1") => next.replay_enabled = value == "1",
        ("profile_name", _) => next.create_profile(value)?,
        ("cloud_url", _) => next.cloud_url = value.into(),
        ("cloud_field", _) => next.cloud_field = value.into(),
        ("countdown", _) => next.countdown_seconds = value.parse()?,
        ("storage_days", _) => {
            let n: u32 = value.parse()?;
            next.auto_delete_days = (n != 0).then_some(n);
            next.auto_delete = false;
        }
        ("storage_gb", _) => {
            let n: f32 = value.parse()?;
            if !n.is_finite() || n < 0.0 {
                return Err(crate::i18n::t("error-positive").into());
            }
            next.max_storage_gb = (n > 0.0).then_some(n);
        }
        ("15", hex)
            if hex.len() == 7
                && hex.starts_with('#')
                && hex[1..].bytes().all(|c| c.is_ascii_hexdigit()) =>
        {
            next.theme_color = hex.to_ascii_uppercase()
        }
        ("15", _) => return Err(crate::i18n::t("error-hex-format").into()),
        ("9", _) => next.replay_seconds = value.parse()?,
        _ => return Err(crate::i18n::t("error-choice").into()),
    }

    next.validate()?;
    next.save()
}

fn set_path(cfg: &mut Config, id: &str, path: &std::path::Path) -> Result<(), Error> {
    if id == "logo_path" {
        return crate::logo_art::load(cfg, path);
    }
    let path = path.to_str().ok_or(crate::i18n::t("error-path-utf8"))?;
    if id == "8" {
        if !std::path::Path::new(path).is_dir() {
            return Err(crate::i18n::t("error-folder").into());
        }
        cfg.output_dir = path.into();
    } else {
        crate::notifications::validate(path)?;
        let field = match id {
            "sound_start" => &mut cfg.sound_start_path,
            "sound_stop" => &mut cfg.sound_stop_path,
            "sound_replay" => &mut cfg.sound_replay_path,
            _ => return Err(crate::i18n::t("error-sound").into()),
        };
        *field = Some(path.into());
    }
    Ok(())
}

struct Hold {
    name: String,
    keys: Vec<i32>,
    start: Instant,
}
impl Hold {
    fn from_event(k: KeyEvent) -> Option<Self> {
        let (key, vk) = match k.code {
            KeyCode::F(n @ 1..=24) => (format!("F{n}"), 111 + n as i32),
            KeyCode::Char(c)
                if c.is_ascii_digit()
                    && (k.state.contains(crossterm::event::KeyEventState::KEYPAD)
                        || unsafe {
                            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(
                                96 + (c as i32 - '0' as i32),
                            ) < 0
                        }) =>
            {
                (format!("Numpad{c}"), 96 + (c as i32 - '0' as i32))
            }
            KeyCode::Char(c) if c.is_ascii_alphanumeric() => (
                c.to_ascii_uppercase().to_string(),
                c.to_ascii_uppercase() as i32,
            ),
            KeyCode::Enter => ("Enter".into(), 13),
            KeyCode::Char(' ') => ("Space".into(), 32),
            KeyCode::Tab => ("Tab".into(), 9),
            _ => return None,
        };
        let mut keys = vec![vk];
        let mut names = Vec::new();
        for (m, n, v) in [
            (KeyModifiers::CONTROL, "Ctrl", 17),
            (KeyModifiers::ALT, "Alt", 18),
            (KeyModifiers::SHIFT, "Shift", 16),
        ] {
            if k.modifiers.contains(m) {
                names.push(n);
                keys.push(v);
            }
        }
        names.push(&key);
        Some(Self {
            name: names.join("+"),
            keys,
            start: Instant::now(),
        })
    }
    fn from_virtual_keys(pressed: &[i32]) -> Result<Option<Self>, &'static str> {
        let primary: Vec<_> = pressed
            .iter()
            .copied()
            .filter(|v| hotkeys::keyboard_key(*v as u32))
            .collect();
        if primary.len() > 1 {
            return Err(crate::i18n::t("error-one-key"));
        }
        let Some(vk) = primary.first().copied().or_else(|| {
            pressed
                .iter()
                .copied()
                .find(|v| matches!(v, 16..=18 | 91 | 92))
        }) else {
            return Ok(None);
        };
        let name = hotkeys::key_name(vk as u32);
        let mut keys = vec![vk];
        let mut names = Vec::new();
        for (modifier, label) in [(17, "Ctrl"), (18, "Alt"), (16, "Shift")] {
            if pressed.contains(&modifier) && modifier != vk {
                keys.push(modifier);
                names.push(label);
            }
        }
        if (pressed.contains(&91) || pressed.contains(&92)) && !matches!(vk, 91 | 92) {
            keys.push(if pressed.contains(&91) { 91 } else { 92 });
            names.push("Win");
        }
        names.push(&name);
        Ok(Some(Self {
            keys,
            name: names.join("+"),
            start: Instant::now(),
        }))
    }

    fn from_pressed() -> Result<Option<Self>, &'static str> {
        let pressed: Vec<_> = (8..=254)
            .filter(|vk| hotkeys::keyboard_key(*vk as u32) || hotkeys::modifier(*vk as u32))
            .filter(|vk| unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(*vk) < 0
            })
            .collect();
        Self::from_virtual_keys(&pressed)
    }

    fn down(&self) -> bool {
        self.keys.iter().all(|v| unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(*v) < 0
        })
    }
}

pub fn run() -> Result<(), Error> {
    let _cache = cache::Session::start()?;
    let _games = crate::destinations::Catalog::start();
    let mut tray = tray::Tray::new()?;
    let mut console = if std::env::args().any(|arg| arg == "--background") {
        None
    } else {
        Some(console::Console::open()?)
    };
    let mut cfg = Config::load()?;
    if cfg.autostart
        && let Err(e) = crate::startup::set(true)
    {
        log::warn!("Autostart: {e}");
    }
    if cfg.explorer_integration
        && let Err(e) = crate::cloud::install_context_menu()
    {
        log::warn!("Проводник: {e}");
    }
    if let Err(e) = library::migrate(&crate::root().join(&cfg.output_dir)) {
        log::warn!("Перенос индекса: {e}");
    }
    let (tx, rx) = mpsc::channel();
    let (feedback, sound_worker) = crate::notifications::worker();
    let mut exiting = false;
    let mut overlay = crate::overlay::Overlay::default();
    let mut picking = false;
    let mut notice = String::new();
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    let mut last_file_stats = last_draw;
    let mut file_stats: Vec<(String, String, String)> = Vec::new();
    let mut stats_entries = Vec::new();
    let mut stats_directory = String::new();
    let mut disk_free = None;
    let mut last_saved: Option<String> = None;
    let mut delete_file: Option<std::path::PathBuf> = None;
    let mut keys = listen(&cfg, &tx, &mut notice);
    let mut replay = Replay::start(&cfg, &tx);
    let mut job: Option<session::Job> = None;
    let mut status = "[READY]".to_owned();
    let mut page = "Главная";
    let mut tab = 0usize;
    let mut entries: Vec<String> = vec![];
    let mut gallery_count = 0usize;
    let mut gallery_folder = std::path::PathBuf::new();
    let mut refresh = None::<Instant>;
    let mut listing = None::<(
        &str,
        usize,
        std::path::PathBuf,
        thread::JoinHandle<Result<(Vec<String>, usize), Error>>,
    )>;
    let mut sel = 0usize;
    let mut menu_positions = std::collections::BTreeMap::new();
    let mut choice_positions = std::collections::BTreeMap::new();
    let mut active_menu = (page, tab);
    let mut edit = None;
    let mut choice: Option<(&str, usize)> = None;
    let mut value = String::new();
    let mut replace_edit = false;
    let mut mics = Vec::new();
    let mut binding = None;
    let mut hold: Option<Hold> = None;
    let mut suppress = false;
    let mut opener: Option<Hold> = None;
    let monitor = crate::metrics::Worker::start();
    let mut hardware = Vec::new();
    loop {
        crate::i18n::set_language(&cfg.language);
        let current_menu = (page, if page == "Галерея" { tab } else { 0 });
        if current_menu != active_menu {
            sel = menu_positions.get(&current_menu).copied().unwrap_or(0);
            active_menu = current_menu;
        }
        if let Some((id, index)) = choice {
            choice_positions.insert(id, index);
        }
        if edit.is_some_and(|id| {
            matches!(
                id,
                "bg_first"
                    | "bg_second"
                    | "client_text"
                    | "notice_first"
                    | "notice_second"
                    | "notice_text"
            )
        }) && !value.is_empty()
            && !value.starts_with('#')
        {
            value.insert(0, '#');
        }
        tray.poll(&tx);
        overlay.tick();
        if let Some(sample) = monitor.latest() {
            hardware = sample;
        }
        let mut toggle = false;
        for e in rx.try_iter() {
            let cue = match &e {
                Event::Started(since) => {
                    if cfg.show_timer
                        && let Err(e) = overlay.start(*since)
                    {
                        log::warn!("Таймер: {e}");
                    }
                    Some(Cue::Start)
                }
                Event::Finished(result) => {
                    overlay.stop();
                    matches!(result, Ok(Some(_))).then_some(Cue::Stop)
                }
                Event::ReplaySaved(_) => Some(Cue::Replay),
                _ => None,
            };
            if let Some(cue) = cue.filter(|cue| match cue {
                Cue::Start | Cue::Stop => cfg.notify_recording,
                Cue::Replay => cfg.notify_replay,
            }) {
                if let Err(e) = overlay.notice(cue.label()) {
                    log::warn!("Баннер: {e}");
                }
                let _ = feedback.send((
                    cue,
                    if matches!(cue, Cue::Replay) {
                        None
                    } else {
                        cue.sound(&cfg)
                    },
                ));
            }
            match e {
                Event::ReplaySaved(path) => {
                    last_saved = Some(path);
                    notice = Cue::Replay.label().into();
                }
                Event::Picked(id, selection) => {
                    picking = false;
                    if let Some(path) = selection {
                        let mut next = cfg.clone();
                        match set_path(&mut next, id, &path).and_then(|()| next.save()) {
                            Ok(()) => {
                                cfg = next;
                                if id == "8" {
                                    drop(replay.take());
                                    replay = Replay::start(&cfg, &tx);
                                }
                                notice = crate::i18n::t("saved-settings").into();
                            }
                            Err(e) => notice = e.to_string(),
                        }
                    }
                }
                Event::LogoLoaded(result) => {
                    picking = false;
                    let mut next = cfg.clone();
                    match result.and_then(|logo| {
                        crate::logo_art::apply(&mut next, logo);
                        next.save().map_err(|error| error.to_string())
                    }) {
                        Ok(()) => {
                            cfg = next;
                            notice = crate::i18n::t("saved-settings").into();
                        }
                        Err(error) => notice = error,
                    }
                }
                Event::RecordKey if binding.is_none() && !suppress => toggle = true,
                Event::CopyPath if binding.is_none() && edit.is_none() => {
                    let result = last_saved
                        .as_ref()
                        .ok_or_else(|| crate::i18n::t("error-no-files").to_string())
                        .and_then(|path| {
                            arboard::Clipboard::new()
                                .and_then(|mut c| c.set_text(path))
                                .map_err(|e| e.to_string())
                        });
                    notice = match result {
                        Ok(()) => crate::i18n::t("path-copied").into(),
                        Err(e) => e,
                    };
                    let _ = overlay.notice(&notice);
                }
                Event::ReplayKey(pressed) if binding.is_none() && !suppress => {
                    if !replay.as_ref().is_some_and(|r| r.save(pressed)) {
                        notice = crate::i18n::t("error-buffer").into();
                    } else if cfg.notify_replay
                        && let Err(e) = overlay.notice(crate::i18n::t("saving-replay"))
                    {
                        log::warn!("Баннер: {e}");
                    }
                }
                Event::Open => {
                    if console
                        .as_mut()
                        .is_none_or(|ui| ui.closed() || ui.show().is_err())
                    {
                        console = Some(console::Console::open()?);
                    }
                }
                Event::TrayRecord => toggle = true,
                Event::Eof => {
                    exiting = true;
                    if let Some(j) = &mut job {
                        j.stop();
                    }
                    overlay.stop();
                    drop(replay.take());
                }
                Event::Status(s) if s.starts_with("[REC]") => status = s,
                Event::Status(s) => notice = s,
                Event::Notice(s) => {
                    if s == "Сохранение повтора…" {
                        let _ = feedback.send((Cue::Replay, Cue::Replay.sound(&cfg)));
                    }
                    notice = s;
                }
                Event::Finished(r) => {
                    job.take();
                    status = "[READY]".into();
                    notice = match r {
                        Ok(Some(p)) => {
                            last_saved = Some(p);
                            Cue::Stop.label().into()
                        }
                        Ok(None) => crate::i18n::t("record-cancelled").into(),
                        Err(e) => e,
                    };
                }
                _ => {}
            }
        }
        if exiting {
            if job.is_none() {
                drop(feedback);
                let _ = sound_worker.join();
                return Ok(());
            }
            thread::sleep(Duration::from_millis(30));
            continue;
        }
        let browsing = page == "Галерея" || page == "Громкость приложений";
        if listing
            .as_ref()
            .is_some_and(|(_, _, _, worker)| worker.is_finished())
        {
            let (requested_page, requested_tab, requested_folder, worker) = listing.take().unwrap();
            let result = worker
                .join()
                .unwrap_or_else(|_| Err(crate::i18n::t("error-list").into()));
            if page == requested_page && tab == requested_tab && gallery_folder == requested_folder
            {
                let previous = entries.get(sel).cloned();
                match result {
                    Ok((v, count)) => {
                        entries = v;
                        gallery_count = count;
                    }
                    Err(e) => {
                        entries.clear();
                        notice = e.to_string();
                    }
                }
                sel = previous
                    .and_then(|n| entries.iter().position(|x| x == &n))
                    .unwrap_or_else(|| sel.min(entries.len()));
            }
        }
        if console.is_some()
            && (browsing || page == "Главная")
            && listing.is_none()
            && refresh.is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            let dir = crate::root().join(&cfg.output_dir);
            let folder = gallery_folder.clone();
            let worker = thread::spawn(move || -> Result<(Vec<String>, usize), Error> {
                if page == "Галерея" {
                    library::browse(&dir, &folder, tab == 1).map_err(Into::into)
                } else if page == "Главная" {
                    library::recent(&dir).map(|v| (v, 0)).map_err(Into::into)
                } else {
                    audio::apps::active().map(|v| (v, 0))
                }
            });
            listing = Some((page, tab, gallery_folder.clone(), worker));
            refresh = Some(Instant::now());
        }
        let items = if browsing {
            let mut rows: Vec<_> = entries
                .iter()
                .map(|name| {
                    if page == "Галерея" {
                        ("file", name.clone())
                    } else {
                        let level = cfg.app_volumes.get(name).copied().unwrap_or(100);
                        let fill = usize::from(level) / 10;
                        (
                            "volume",
                            format!(
                                "{name}  [{}{}] {level:3}%",
                                "━".repeat(fill),
                                "·".repeat(10 - fill)
                            ),
                        )
                    }
                })
                .collect();
            if rows.is_empty() {
                rows.push((
                    "empty",
                    if page == "Громкость приложений" {
                        crate::i18n::t("no-sessions")
                    } else {
                        crate::i18n::t("no-recordings")
                    }
                    .into(),
                ));
            }
            rows.push(("back", crate::i18n::t("menu-back").into()));
            rows
        } else {
            menu(page, &cfg, job.is_some())
        };
        sel = sel.min(items.len().saturating_sub(1));
        let choices = choice.and_then(|(id, _)| choice_options(id, &cfg, &mics));
        let message = if binding.is_some() || edit.is_some() {
            String::new()
        } else {
            notice.clone()
        };
        if last_draw.elapsed() >= Duration::from_millis(33)
            && let Some(ui) = &mut console
        {
            last_draw = Instant::now();
            if last_file_stats.elapsed() >= Duration::from_secs(1)
                || stats_entries != entries
                || stats_directory != cfg.output_dir
            {
                file_stats = entries
                    .iter()
                    .map(|name| {
                        let metadata =
                            std::fs::metadata(crate::root().join(&cfg.output_dir).join(name));
                        let size = metadata.as_ref().map_or_else(
                            |_| "—".into(),
                            |m| format!("{:.1} MB", m.len() as f64 / 1_000_000.0),
                        );
                        let time = metadata.ok().and_then(|m| m.modified().ok()).map_or_else(
                            || "--:--".into(),
                            |t| {
                                chrono::DateTime::<chrono::Local>::from(t)
                                    .format("%H:%M")
                                    .to_string()
                            },
                        );
                        (
                            name.clone(),
                            if name.ends_with('/') {
                                "<DIR>".into()
                            } else {
                                size
                            },
                            time,
                        )
                    })
                    .collect();
                disk_free = library::free_space(&crate::root().join(&cfg.output_dir)).ok();
                stats_entries = entries.clone();
                stats_directory = cfg.output_dir.clone();
                last_file_stats = Instant::now();
            }

            let view = console::View {
                language: cfg.language.clone(),
                logo_art_width: cfg.logo_art_width,
                logo_mode: cfg.logo_mode,
                custom_logo_art: if cfg.logo_mode != crate::logo_art::Mode::Standard {
                    cfg.custom_logo_art.clone()
                } else {
                    None
                },
                colors: [
                    crate::theme::hex(&cfg.background_first).unwrap_or([30, 30, 46]),
                    crate::theme::hex(&cfg.background_second).unwrap_or([205, 214, 244]),
                ],
                angle: if cfg.background_angle.is_finite() {
                    cfg.background_angle
                } else {
                    0.
                },
                gradient: cfg.background_gradient,
                text_color: crate::theme::hex(&cfg.client_text).unwrap_or([205, 214, 244]),
                hardware: hardware.clone(),
                home: (page == "Главная"
                    && edit.is_none()
                    && binding.is_none()
                    && choice.is_none())
                .then(|| console::Home {
                    video: format!("{}p / {} FPS", cfg.resolution, cfg.fps),
                    seconds: cfg.replay_seconds,
                    recording: job.is_some(),
                    replay_enabled: cfg.replay_enabled,
                }),
                files: file_stats.clone(),
                hotkeys: [cfg.hotkey.clone(), cfg.replay_hotkey.clone()],
                page: if let Some((id, _)) = choice {
                    let name = items
                        .iter()
                        .find(|(key, _)| *key == id)
                        .map_or(crate::i18n::t("setting"), |(_, name)| {
                            name.split(':').next().unwrap_or(name)
                        });
                    crate::i18n::f("select-title", &[("arg0", name.into())])
                } else if let Some(id) = edit.or(binding) {
                    let name = items
                        .iter()
                        .find(|(key, _)| {
                            *key == id || (id == "profile_name" && *key == "profile_create")
                        })
                        .map(|(_, name)| name.split(':').next().unwrap_or(name))
                        .unwrap_or(crate::i18n::t("setting"));
                    crate::i18n::f("edit-title", &[("arg0", name.to_string())])
                } else {
                    if page == "Галерея" {
                        crate::i18n::f(
                            "gallery-title",
                            &[
                                (
                                    "arg0",
                                    (if gallery_folder.as_os_str().is_empty() {
                                        "/".to_owned()
                                    } else {
                                        gallery_folder.display().to_string()
                                    })
                                    .to_string(),
                                ),
                                ("arg1", gallery_count.to_string()),
                            ],
                        )
                    } else {
                        crate::i18n::label(page).into()
                    }
                },
                gallery_tab: (page == "Галерея").then_some(tab),
                rows: if let Some(id) = edit {
                    let mut rows = vec![hint(id).to_owned()];
                    rows.push(crate::i18n::f(
                        "input-value",
                        &[("arg0", value.to_string())],
                    ));
                    rows.push(crate::i18n::t("input-help").into());
                    rows
                } else if binding.is_some() {
                    vec![
                        crate::i18n::f(
                            "hold-progress",
                            &[(
                                "arg0",
                                format!(
                                    "{:.1}",
                                    hold.as_ref().map_or(0., |h| h
                                        .start
                                        .elapsed()
                                        .as_secs_f32()
                                        .min(3.))
                                ),
                            )],
                        ),
                        hold.as_ref().map_or_else(
                            || crate::i18n::t("hold-hint").into(),
                            |h| crate::i18n::f("hold-selected", &[("arg0", h.name.to_string())]),
                        ),
                        crate::i18n::t("hold-numlock").into(),
                    ]
                } else {
                    choices
                        .as_ref()
                        .map(|rows| {
                            rows.iter()
                                .enumerate()
                                .map(|(index, s)| {
                                    if choice.is_some_and(|(id, _)| {
                                        id == "profile_load" || id == "7" && index > 0
                                    }) {
                                        s.to_string()
                                    } else {
                                        crate::i18n::label(s).to_owned()
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_else(|| {
                            items
                                .iter()
                                .enumerate()
                                .map(|(i, (id, s))| {
                                    if *id == "back" {
                                        format!(" 9. {s}")
                                    } else if browsing {
                                        format!(" {s}")
                                    } else {
                                        format!(" {}. {s}", if i == 8 { 0 } else { i + 1 })
                                    }
                                })
                                .collect()
                        })
                },
                selected: if edit.is_some() {
                    1
                } else {
                    choice.map_or(sel, |(_, index)| index)
                },
                message: crate::i18n::status(&message),
                status: format!(
                    "{}   {}",
                    crate::i18n::status(&status),
                    disk_free.map_or_else(
                        || crate::i18n::t("free-unknown").into(),
                        |n| crate::i18n::f(
                            "free-space",
                            &[("arg0", format!("{:.1}", n as f64 / 1_000_000_000.0))]
                        )
                    )
                ),
                accent: cfg.theme_color.clone(),
                show_logo: cfg.show_logo,
                rounded_borders: cfg.rounded_borders,
                editing: edit.is_some(),
                binding: binding.is_some(),
            };
            if ui.closed() || ui.update(view, cfg.custom_logo_animation.as_ref()).is_err() {
                console = None;
                binding = None;
                hold = None;
                suppress = false;
                if keys.is_none() {
                    keys = listen(&cfg, &tx, &mut notice);
                }
            }
        }
        thread::sleep(Duration::from_millis(10));
        menu_positions.insert(active_menu, sel);
        let input = console.as_mut().and_then(console::Console::key);
        let input = match input {
            Some(console::Input::Terminal(input)) => Some(input),
            Some(console::Input::Click(action)) => {
                use console::Action;
                let modal = edit.is_some()
                    || binding.is_some()
                    || choice.is_some()
                    || delete_file.is_some();
                if modal && !matches!(action, Action::Row(_) | Action::Home | Action::Back) {
                    continue;
                }
                match action {
                    Action::Theme(index) if index < crate::theme::PRESETS.len() => {
                        let (a, b) = crate::theme::PRESETS[index];
                        let mut next = cfg.clone();
                        next.background_first = a.into();
                        next.background_second = a.into();
                        next.client_text = b.into();
                        match next.save() {
                            Ok(()) => {
                                cfg = next;
                                notice = crate::i18n::t("theme-saved").into();
                            }
                            Err(e) => notice = e.to_string(),
                        };
                        continue;
                    }
                    Action::Row(index)
                        if edit.is_none() && binding.is_none() && delete_file.is_none() =>
                    {
                        if let Some((id, _)) = choice {
                            if index >= choices.as_ref().map_or(0, Vec::len) {
                                continue;
                            }
                            choice = Some((id, index));
                        } else {
                            if index >= items.len() {
                                continue;
                            }
                            sel = index;
                        }
                        Some(crossterm::event::Event::Key(KeyEvent::new(
                            KeyCode::Enter,
                            KeyModifiers::NONE,
                        )))
                    }
                    Action::Home | Action::Gallery | Action::Settings => {
                        delete_file = None;
                        edit = None;
                        choice = None;
                        binding = None;
                        hold = None;
                        opener = None;
                        suppress = false;
                        if keys.is_none() {
                            keys = listen(&cfg, &tx, &mut notice);
                        }
                        page = match action {
                            Action::Home => "Главная",
                            Action::Gallery => "Галерея",
                            _ => "Настройки",
                        };
                        entries.clear();
                        refresh = None;
                        sel = 0;
                        continue;
                    }
                    Action::Record => {
                        let _ = tx.send(Event::RecordKey);
                        continue;
                    }
                    Action::Replay => {
                        let _ = tx.send(Event::ReplayKey(Instant::now()));
                        continue;
                    }
                    Action::Back if binding.is_some() => {
                        binding = None;
                        hold = None;
                        opener = None;
                        suppress = false;
                        keys = listen(&cfg, &tx, &mut notice);
                        continue;
                    }
                    Action::Back => Some(crossterm::event::Event::Key(KeyEvent::new(
                        KeyCode::Esc,
                        KeyModifiers::NONE,
                    ))),
                    Action::Hide => {
                        console = None;
                        continue;
                    }
                    Action::RecordKey | Action::ReplayKey => {
                        drop(keys.take());
                        page = "Клавиши";
                        binding = Some(if action == Action::RecordKey {
                            "12"
                        } else {
                            "13"
                        });
                        hold = None;
                        opener = None;
                        continue;
                    }
                    Action::Tab(index) if page == "Галерея" => {
                        tab = index;
                        entries.clear();
                        refresh = None;
                        sel = 0;
                        continue;
                    }
                    Action::Open(name) if entries.contains(&name) => {
                        if name.ends_with('/') {
                            enter_folder(&mut gallery_folder, &name);
                            entries.clear();
                            refresh = None;
                            sel = 0;
                            continue;
                        }

                        if let Err(e) = std::process::Command::new("explorer.exe")
                            .arg(crate::root().join(&cfg.output_dir).join(name))
                            .spawn()
                        {
                            notice = e.to_string();
                        }
                        continue;
                    }
                    _ => None,
                }
            }
            Some(console::Input::Owner(_)) | None => None,
        };
        if let Some(crossterm::event::Event::Paste(text)) = &input
            && edit.is_some()
            && binding.is_none()
            && choice.is_none()
        {
            insert_edit(&mut value, &mut replace_edit, text);
        }
        let key = match input {
            Some(crossterm::event::Event::Key(key)) => Some(key),
            _ => None,
        };
        if let Some((id, index)) = choice {
            if let Some(k) = key.filter(|k| k.kind == KeyEventKind::Press) {
                let rows = choices.as_ref().unwrap();
                match k.code {
                    KeyCode::Esc => choice = None,
                    KeyCode::Down => choice = Some((id, (index + 1) % rows.len())),
                    KeyCode::Up => choice = Some((id, (index + rows.len() - 1) % rows.len())),
                    KeyCode::Enter => {
                        let mut next = cfg.clone();
                        if rows[index] == "Custom" && matches!(id, "2" | "3") {
                            edit = Some(id);
                            value.clear();
                        } else {
                            let result = match id {
                                "autostart" => {
                                    next.autostart = index == 0;
                                    crate::startup::set(next.autostart).and_then(|()| next.save())
                                }
                                "separate_audio" => {
                                    if index == 0 && !audio::apps::can_exclude_feedback() {
                                        Err(crate::i18n::t("separate-audio-unavailable").into())
                                    } else {
                                        next.separate_audio_tracks = index == 0;
                                        next.save()
                                    }
                                }
                                "client_preset" | "notice_preset" => {
                                    crate::theme::apply_gradient(
                                        &mut next,
                                        id == "notice_preset",
                                        index,
                                    );
                                    next.save()
                                }
                                "language" => {
                                    next.language = if index == 1 { "ru" } else { "en" }.into();
                                    next.save()
                                }
                                "logo_mode" => crate::logo_art::set_mode(
                                    &mut next,
                                    match index {
                                        0 => crate::logo_art::Mode::Color,
                                        1 => crate::logo_art::Mode::Monochrome,
                                        _ => crate::logo_art::Mode::Standard,
                                    },
                                )
                                .and_then(|()| next.save()),
                                "6" | "14" => {
                                    apply(&mut next, id, if index == 0 { "1" } else { "0" })
                                }
                                "7" => set_microphone(&mut next, index, &mics)
                                    .and_then(|()| next.validate())
                                    .and_then(|()| next.save()),
                                "show_timer" | "notify_recording" | "notify_replay"
                                | "notify_upload" | "explorer" | "gradient_toggle"
                                | "notice_toggle" | "show_logo" | "rounded_borders" => {
                                    let enabled = index == 0;
                                    match id {
                                        "show_timer" => next.show_timer = enabled,
                                        "notify_recording" => next.notify_recording = enabled,
                                        "notify_replay" => next.notify_replay = enabled,
                                        "notify_upload" => next.notify_upload = enabled,
                                        "explorer" => next.explorer_integration = enabled,
                                        "gradient_toggle" => next.background_gradient = enabled,
                                        "notice_toggle" => next.notice_gradient = enabled,
                                        "show_logo" => next.show_logo = enabled,
                                        _ => next.rounded_borders = enabled,
                                    }
                                    if id == "explorer" {
                                        (if enabled {
                                            crate::cloud::install_context_menu()
                                        } else {
                                            crate::cloud::uninstall_context_menu()
                                        })
                                        .and_then(|()| next.save())
                                    } else {
                                        next.save()
                                    }
                                }
                                "storage" => {
                                    next.buffer_storage = if index == 0 {
                                        config::BufferStorage::Ram
                                    } else {
                                        config::BufferStorage::Disk
                                    };
                                    if index == 1 && next.buffer_method == config::BufferMethod::Ram
                                    {
                                        next.buffer_method = config::BufferMethod::Gpu;
                                    }
                                    next.save()
                                }
                                "method" => {
                                    next.buffer_method = match index {
                                        0 => config::BufferMethod::Gpu,
                                        1 => config::BufferMethod::Cpu,
                                        _ => config::BufferMethod::Ram,
                                    };
                                    if next.buffer_storage == config::BufferStorage::Disk
                                        && next.buffer_method == config::BufferMethod::Ram
                                    {
                                        next.buffer_storage = config::BufferStorage::Ram;
                                    }
                                    next.save()
                                }
                                "profile_load" => next.apply_profile(rows[index]).and_then(|()| {
                                    (if next.explorer_integration {
                                        crate::cloud::install_context_menu()
                                    } else {
                                        crate::cloud::uninstall_context_menu()
                                    })?;
                                    next.save()
                                }),
                                "cloud_service" => {
                                    next.cloud_service = rows[index].into();
                                    next.save()
                                }
                                "capture_method" => {
                                    next.capture_method = rows[index].into();
                                    next.save()
                                }
                                "backend" => {
                                    next.direct_nvenc = index == 1;
                                    if next.direct_nvenc {
                                        next.encoder = Encoder::Gpu;
                                    }
                                    next.save()
                                }
                                "5" => apply(&mut next, id, &(index + 1).to_string()),
                                "1" => apply(&mut next, id, if index == 0 { "1" } else { "2" }),
                                _ => apply(&mut next, id, rows[index]),
                            };
                            match result {
                                Ok(()) => {
                                    cfg = next;
                                    crate::i18n::set_language(&cfg.language);
                                    if id == "profile_load" {
                                        audio::apps::update(&cfg.app_volumes);
                                        drop(keys.take());
                                        keys = listen(&cfg, &tx, &mut notice);
                                    }
                                    if !matches!(
                                        id,
                                        "logo_mode"
                                            | "autostart"
                                            | "language"
                                            | "client_preset"
                                            | "notice_preset"
                                            | "gradient_toggle"
                                            | "notice_toggle"
                                            | "show_logo"
                                            | "rounded_borders"
                                    ) {
                                        drop(replay.take());
                                        replay = Replay::start(&cfg, &tx);
                                    }
                                    notice = if id == "logo_mode" {
                                        crate::i18n::t("logo-saved")
                                    } else if cfg.direct_nvenc
                                        && !matches!(
                                            id,
                                            "7" | "language"
                                                | "client_preset"
                                                | "notice_preset"
                                                | "gradient_toggle"
                                                | "notice_toggle"
                                                | "show_logo"
                                                | "rounded_borders"
                                        )
                                    {
                                        crate::i18n::t("nvenc-selected")
                                    } else {
                                        crate::i18n::t("saved-settings")
                                    }
                                    .into();
                                }
                                Err(e) => notice = e.to_string(),
                            }
                        }
                        choice = None;
                    }
                    _ => {}
                }
            }
            continue;
        }
        if let Some(id) = binding {
            if let Some(key) = &opener {
                if key.down() {
                    continue;
                }
                opener = None;
            }
            {
                match Hold::from_pressed() {
                    Ok(Some(current)) => {
                        if hold
                            .as_ref()
                            .is_none_or(|previous| previous.keys != current.keys)
                        {
                            hold = Some(current);
                        }
                    }
                    Ok(None) if hold.is_some() => {
                        notice = crate::i18n::t("key-released").into();
                        binding = None;
                        hold = None;
                    }
                    Err(message) => {
                        notice = message.into();
                        binding = None;
                        hold = None;
                    }
                    _ => {}
                }
            }
            if let Some(h) = &hold {
                if !h.down() {
                    notice = crate::i18n::t("key-released").into();
                    binding = None;
                } else if h.start.elapsed() >= Duration::from_secs(3) {
                    let mut next = cfg.clone();
                    if id == "12" {
                        next.hotkey = h.name.clone()
                    } else {
                        next.replay_hotkey = h.name.clone()
                    }
                    match hotkeys::Listener::start(&next, tx.clone()) {
                        Ok(listener) => match next.save() {
                            Ok(()) => {
                                cfg = next;
                                keys = Some(listener);
                                notice = crate::i18n::t("hotkey-saved").into();
                            }
                            Err(e) => notice = e.to_string(),
                        },
                        Err(e) => notice = e.to_string(),
                    };
                    binding = None;
                    suppress = true;
                }
            }
            if binding.is_none() {
                if keys.is_none() {
                    keys = listen(&cfg, &tx, &mut notice);
                }
                if !suppress {
                    hold = None;
                }
            }
            continue;
        }
        if suppress {
            if hold.as_ref().is_some_and(Hold::down) {
                continue;
            }
            suppress = false;
            hold = None;
            continue;
        }
        if let Some(k) = key.filter(|k| k.kind != KeyEventKind::Release) {
            if let Some(path) = delete_file.take() {
                match k.code {
                    KeyCode::Char('y' | 'Y') => {
                        notice = match std::fs::remove_file(&path) {
                            Ok(()) => {
                                refresh = None;
                                crate::i18n::t("file-deleted").into()
                            }
                            Err(e) => e.to_string(),
                        };
                    }
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                        notice = crate::i18n::t("delete-cancelled").into()
                    }
                    _ => {
                        delete_file = Some(path);
                    }
                }
                continue;
            }
            if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                console = None;
                continue;
            }
            if let Some(id) = edit {
                if replace_edit
                    && (k.code == KeyCode::Backspace
                        || matches!(k.code, KeyCode::Char(_))
                            && !k.modifiers.contains(KeyModifiers::CONTROL))
                {
                    value.clear();
                    replace_edit = false;
                }
                match k.code {
                    KeyCode::Esc => edit = None,
                    KeyCode::Backspace => {
                        value.pop();
                    }
                    KeyCode::Char('\u{16}') | KeyCode::Char('v' | 'V')
                        if k.modifiers.contains(KeyModifiers::CONTROL)
                            || k.code == KeyCode::Char('\u{16}') =>
                    {
                        match arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.get_text())
                        {
                            Ok(text) => insert_edit(&mut value, &mut replace_edit, &text),
                            Err(e) => {
                                notice =
                                    crate::i18n::f("clipboard-error", &[("arg0", e.to_string())])
                            }
                        }
                    }
                    KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        value.push(c)
                    }
                    KeyCode::Enter => {
                        let mut next = cfg.clone();
                        match apply(&mut next, id, value.trim()) {
                            Ok(()) => {
                                cfg = next;
                                if !matches!(
                                    id,
                                    "15" | "profile_name"
                                        | "logo_path"
                                        | "bg_first"
                                        | "bg_second"
                                        | "bg_angle"
                                        | "client_text"
                                        | "notice_first"
                                        | "notice_second"
                                        | "notice_text"
                                        | "notice_angle"
                                ) {
                                    drop(replay.take());
                                    replay = Replay::start(&cfg, &tx);
                                }
                                notice = crate::i18n::t("saved-settings").into();
                            }
                            Err(e) => notice = e.to_string(),
                        }
                        edit = None;
                    }
                    _ => {}
                }
            } else if k.kind == KeyEventKind::Press {
                let action = match k.code {
                    KeyCode::Char('q' | 'Q') => {
                        console = None;
                        None
                    }
                    KeyCode::Char('s' | 'S') => Some("Настройки"),
                    KeyCode::Enter if page == "Галерея" && entries.get(sel).is_some() => {
                        if entries[sel].ends_with('/') {
                            enter_folder(&mut gallery_folder, &entries[sel]);
                            entries.clear();
                            refresh = None;
                            sel = 0;
                            continue;
                        }

                        if let Err(e) = std::process::Command::new("explorer.exe")
                            .arg(crate::root().join(&cfg.output_dir).join(&entries[sel]))
                            .spawn()
                        {
                            notice = e.to_string();
                        }
                        None
                    }
                    KeyCode::Delete
                        if page == "Галерея"
                            && entries.get(sel).is_some_and(|s| !s.ends_with('/')) =>
                    {
                        delete_file = Some(crate::root().join(&cfg.output_dir).join(&entries[sel]));
                        notice = crate::i18n::t("delete-confirm").into();
                        None
                    }
                    KeyCode::Char('g' | 'G') if page == "Главная" => Some("gallery"),
                    KeyCode::Left | KeyCode::Right if page == "Галерея" => {
                        tab = (tab + 1) % 2;
                        refresh = None;
                        entries.clear();
                        sel = 0;
                        None
                    }
                    KeyCode::Left | KeyCode::Right if page == "Громкость приложений" =>
                    {
                        if let Some(name) = entries.get(sel) {
                            let mut next = cfg.clone();
                            let n = next.app_volumes.get(name).copied().unwrap_or(100);
                            let level = if k.code == KeyCode::Right {
                                (n + 5).min(100)
                            } else {
                                n.saturating_sub(5)
                            };
                            if level == 100 {
                                next.app_volumes.remove(name);
                            } else {
                                next.app_volumes.insert(name.clone(), level);
                            }
                            match next.save() {
                                Ok(()) => {
                                    cfg = next;
                                    audio::apps::update(&cfg.app_volumes);
                                }
                                Err(e) => notice = e.to_string(),
                            }
                        }
                        None
                    }
                    KeyCode::Down => {
                        sel = (sel + 1) % items.len();
                        None
                    }
                    KeyCode::Up => {
                        sel = (sel + items.len() - 1) % items.len();
                        None
                    }
                    KeyCode::Esc if page != "Главная" => Some("back"),
                    KeyCode::Enter => Some(items[sel].0),
                    KeyCode::Char('9') if page != "Главная" => Some("back"),
                    KeyCode::Char(c) => c
                        .to_digit(10)
                        .and_then(|i| i.checked_sub(1))
                        .and_then(|i| items.get(i as usize))
                        .filter(|x| x.0 != "back")
                        .map(|x| x.0),
                    _ => None,
                };
                if let Some(action) = action
                    && let Some(index) = items.iter().position(|(id, _)| *id == action)
                {
                    menu_positions.insert(active_menu, index);
                }
                match action {
                    Some("profile_create") => {
                        value.clear();
                        edit = Some("profile_name");
                    }
                    Some("profile_load") => {
                        if cfg.profiles.is_empty() {
                            notice = crate::i18n::t("no-profiles").into();
                        } else {
                            choice = Some(("profile_load", 0));
                        }
                    }
                    Some(id @ ("profile_game" | "profile_study" | "profile_custom")) => {
                        if id == "profile_custom" {
                            notice = crate::i18n::t("profile-using").into();
                        } else {
                            let mut next = cfg.clone();
                            if id == "profile_game" {
                                next.fps = 144;
                                next.resolution = 1080;
                                next.encoder = Encoder::Gpu;
                                next.direct_nvenc = true;
                                next.buffer_method = config::BufferMethod::Gpu;
                            } else {
                                next.fps = 30;
                                next.resolution = 720;
                                next.encoder = Encoder::Cpu;
                                next.direct_nvenc = false;
                                next.buffer_method = config::BufferMethod::Cpu;
                            }
                            match next.save() {
                                Ok(()) => {
                                    cfg = next;
                                    drop(replay.take());
                                    replay = Replay::start(&cfg, &tx);
                                    notice = crate::i18n::t("profile-saved").into();
                                }
                                Err(e) => notice = e.to_string(),
                            }
                        }
                    }
                    Some(id @ ("white" | "green" | "cyan" | "violet" | "orange")) => {
                        let mut next = cfg.clone();
                        next.theme_color = match id {
                            "green" => "Green",
                            "cyan" => "Cyan",
                            "violet" => "#AD80FF",
                            "orange" => "#FFA040",
                            _ => "White",
                        }
                        .into();
                        match next.save() {
                            Ok(()) => {
                                cfg = next;
                                notice = crate::i18n::t("color-saved").into();
                            }
                            Err(e) => notice = e.to_string(),
                        }
                    }
                    Some("apps" | "gallery") => {
                        page = if action == Some("apps") {
                            "Громкость приложений"
                        } else {
                            "Галерея"
                        };
                        notice = if page == "Галерея" {
                            crate::i18n::t("gallery-help")
                        } else {
                            crate::i18n::t("volume-help")
                        }
                        .into();
                        entries.clear();
                        refresh = None;
                        tab = 0;
                        sel = 0;
                    }
                    Some("volume" | "empty" | "file") => {}
                    Some(
                        id @ ("8" | "logo_path" | "sound_start" | "sound_stop" | "sound_replay"),
                    ) => {
                        if !picking {
                            picking = true;
                            let picked = tx.clone();
                            let language = cfg.language.clone();
                            let dir = crate::root().join(&cfg.output_dir);
                            let owner = console.as_ref().and_then(console::Console::dialog_owner);
                            thread::spawn(move || {
                                crate::i18n::set_language(&language);
                                let mut dialog = rfd::FileDialog::new();
                                if let Some(owner) = owner {
                                    dialog = dialog.set_parent(&owner);
                                }
                                let path = if id == "8" {
                                    dialog
                                        .set_title(crate::i18n::t("dialog-folder"))
                                        .set_directory(dir)
                                        .pick_folder()
                                } else if id == "logo_path" {
                                    dialog
                                        .set_title(crate::i18n::t("dialog-logo"))
                                        .add_filter(
                                            "PNG / JPG / GIF",
                                            &["png", "jpg", "jpeg", "gif"],
                                        )
                                        .pick_file()
                                } else {
                                    dialog
                                        .set_title(crate::i18n::t("dialog-sound"))
                                        .add_filter("WAV", &["wav"])
                                        .pick_file()
                                };
                                if id == "logo_path"
                                    && let Some(path) = path
                                {
                                    let result = crate::logo_art::read(&path)
                                        .map_err(|error| error.to_string());
                                    let _ = picked.send(Event::LogoLoaded(result));
                                } else {
                                    let _ = picked.send(Event::Picked(id, path));
                                }
                            });
                        }
                    }
                    Some(id) if choice_options(id, &cfg, &mics).is_some() => {
                        let index = if id == "7" {
                            mics = match audio::microphones() {
                                Ok(devices) => devices,
                                Err(e) => {
                                    notice = e.to_string();
                                    continue;
                                }
                            };
                            if cfg.mic_enabled {
                                mics.iter()
                                    .position(|(key, _)| {
                                        Some(key.as_str()) == cfg.mic_device_id.as_deref()
                                    })
                                    .map_or(0, |i| i + 1)
                            } else {
                                0
                            }
                        } else {
                            choice_positions.get(id).copied().unwrap_or(0)
                        };
                        let count = choice_options(id, &cfg, &mics).map_or(0, |rows| rows.len());
                        choice = Some((id, index.min(count.saturating_sub(1))));
                    }
                    Some("rec") => toggle = true,
                    Some("replay") => {
                        let _ = tx.send(Event::ReplayKey(Instant::now()));
                    }
                    Some("exit") => {
                        console = None;
                        sel = 0;
                        continue;
                    }
                    Some("back") => {
                        page = if matches!(page, "Кодирование" | "Буфер") {
                            "Видео"
                        } else if matches!(page, "Клиент" | "Стиль уведомлений")
                        {
                            "Внешний вид"
                        } else if page == "Громкость приложений" {
                            "Звук"
                        } else if matches!(page, "Настройки" | "Галерея") {
                            "Главная"
                        } else {
                            "Настройки"
                        };
                        sel = 0;
                    }
                    Some(
                        p @ ("Видео"
                        | "Звук"
                        | "Настройки"
                        | "Клавиши"
                        | "Внешний вид"
                        | "Клиент"
                        | "Стиль уведомлений"
                        | "Уведомления"
                        | "Кодирование"
                        | "Буфер"
                        | "Профили"
                        | "Хранилище"
                        | "Облако"),
                    ) => {
                        page = p;
                        sel = 0;
                    }
                    Some(id @ ("12" | "13")) => {
                        drop(keys.take());
                        opener = Hold::from_event(k);
                        binding = Some(id);
                        hold = None;
                    }
                    Some(id) => {
                        value = match id {
                            "bg_first" => cfg.background_first.clone(),
                            "bg_second" => cfg.background_second.clone(),
                            "bg_angle" => cfg.background_angle.to_string(),
                            "client_text" => cfg.client_text.clone(),
                            "notice_first" => cfg.notice_first.clone(),
                            "notice_second" => cfg.notice_second.clone(),
                            "notice_text" => cfg.notice_text.clone(),
                            "notice_angle" => cfg.notice_angle.to_string(),
                            _ => String::new(),
                        };
                        replace_edit = matches!(
                            id,
                            "bg_first"
                                | "bg_second"
                                | "bg_angle"
                                | "client_text"
                                | "notice_first"
                                | "notice_second"
                                | "notice_text"
                                | "notice_angle"
                        );
                        edit = Some(id);
                    }
                    None => {}
                }
            }
        }
        if toggle {
            if let Some(j) = &mut job {
                j.stop();
                overlay.stop();
                notice = crate::i18n::t("saving-recording").into()
            } else {
                job = Some(session::Job::start(cfg.clone(), tx.clone()));
                notice = crate::i18n::t("preparing-recording").into();
            }
        }
    }
}
fn listen(
    cfg: &Config,
    tx: &mpsc::Sender<Event>,
    notice: &mut String,
) -> Option<hotkeys::Listener> {
    hotkeys::Listener::start(cfg, tx.clone())
        .map_err(|e| *notice = crate::i18n::f("hotkeys-error", &[("arg0", e.to_string())]))
        .ok()
}
#[cfg(test)]
mod tui_tests {
    #[test]
    fn microphone_picker_uses_device_names_and_saves_the_selected_id() -> Result<(), crate::Error> {
        let mics = vec![
            ("usb-id".into(), "USB microphone".into()),
            ("webcam-id".into(), "Webcam microphone".into()),
        ];
        let mut cfg = super::Config::default();
        assert_eq!(
            super::choice_options("7", &cfg, &[]).unwrap(),
            ["Выключить"]
        );
        assert_eq!(
            super::choice_options("7", &cfg, &mics).unwrap(),
            ["Выключить", "USB microphone", "Webcam microphone"]
        );
        super::set_microphone(&mut cfg, 2, &mics)?;
        cfg.validate()?;
        let restored: super::Config = serde_json::from_slice(&serde_json::to_vec(&cfg)?)?;
        assert!(restored.mic_enabled);
        assert_eq!(restored.mic_device_id.as_deref(), Some("webcam-id"));
        assert!(super::set_microphone(&mut cfg, 3, &mics).is_err());
        assert_eq!(cfg.mic_device_id.as_deref(), Some("webcam-id"));
        assert!(cfg.mic_enabled);
        super::set_microphone(&mut cfg, 0, &[])?;
        assert!(!cfg.mic_enabled);
        assert_eq!(cfg.mic_device_id.as_deref(), Some("webcam-id"));
        Ok(())
    }
    #[test]
    fn predefined_settings_share_the_same_picker_route() {
        let cfg = super::Config::default();
        for id in [
            "7",
            "1",
            "2",
            "3",
            "5",
            "6",
            "14",
            "cloud_service",
            "backend",
            "capture_method",
            "storage",
            "method",
            "language",
            "logo_mode",
            "client_preset",
            "notice_preset",
            "autostart",
            "separate_audio",
            "show_timer",
            "notify_recording",
            "notify_replay",
            "notify_upload",
            "explorer",
            "gradient_toggle",
            "notice_toggle",
        ] {
            assert!(
                !super::choice_options(id, &cfg, &[]).unwrap().is_empty(),
                "{id}"
            );
        }
        for id in [
            "autostart",
            "separate_audio",
            "6",
            "14",
            "show_timer",
            "notify_recording",
            "notify_replay",
            "notify_upload",
            "explorer",
            "gradient_toggle",
            "notice_toggle",
        ] {
            assert_eq!(
                super::choice_options(id, &cfg, &[]).unwrap(),
                ["Включить", "Выключить"]
            );
        }
        for id in [
            "4",
            "9",
            "10",
            "11",
            "countdown",
            "storage_days",
            "storage_gb",
            "cloud_url",
            "cloud_field",
            "profile_name",
            "bg_first",
            "bg_angle",
        ] {
            assert!(super::choice_options(id, &cfg, &[]).is_none(), "{id}");
        }
    }
    #[test]
    fn numpad_operators_and_navigation_can_be_held() {
        for (vk, name) in [
            (109, "NumpadSubtract"),
            (107, "NumpadAdd"),
            (111, "NumpadDivide"),
            (37, "ArrowLeft"),
            (27, "Escape"),
            (189, "Minus"),
        ] {
            let held = Hold::from_virtual_keys(&[vk]).unwrap().unwrap();
            assert_eq!(held.name, name);
            assert_eq!(held.keys, [vk]);
        }
    }

    #[test]
    fn save_folder_is_in_storage_and_separate_tracks_are_opt_in() {
        let cfg = Config::default();
        assert!(!cfg.separate_audio_tracks);
        assert!(!menu("Видео", &cfg, false).iter().any(|(id, _)| *id == "8"));
        assert!(
            menu("Хранилище", &cfg, false)
                .iter()
                .any(|(id, _)| *id == "8")
        );
        assert!(
            menu("Звук", &cfg, false)
                .iter()
                .any(|(id, _)| *id == "separate_audio")
        );
    }

    #[test]
    fn all_settings_menus_switch_language_and_keep_backend_ids() {
        let cfg = super::Config::default();
        assert_eq!(cfg.language, "en");
        for page in [
            "Главная",
            "Настройки",
            "Видео",
            "Звук",
            "Клавиши",
            "Внешний вид",
            "Клиент",
            "Стиль уведомлений",
            "Уведомления",
            "Кодирование",
            "Буфер",
            "Профили",
            "Хранилище",
            "Облако",
        ] {
            crate::i18n::set_language("en");
            let english = super::menu(page, &cfg, false);
            assert!(
                english
                    .iter()
                    .all(|(_, label)| !label.chars().any(|c| ('А'..='я').contains(&c) || c == 'ё'))
            );
            crate::i18n::set_language("ru");
            let russian = super::menu(page, &cfg, false);
            assert_eq!(
                english.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                russian.iter().map(|(id, _)| id).collect::<Vec<_>>()
            );
            assert_ne!(english, russian);
        }
        let mut cfg = cfg;
        cfg.language = "ru".into();
        let restored: super::Config =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert_eq!(restored.language, "ru");
    }
    #[test]
    fn picked_logo_and_folder_apply_without_text_input() -> Result<(), crate::Error> {
        let dir = tempfile::tempdir()?;
        let image = dir.path().join("logo.png");
        image::RgbImage::from_pixel(100, 50, image::Rgb([20, 40, 60])).save(&image)?;
        let mut cfg = super::Config::default();
        super::set_path(&mut cfg, "logo_path", &image)?;
        assert_eq!(cfg.custom_logo_art.as_ref().unwrap().len(), 512);
        super::set_path(&mut cfg, "8", dir.path())?;
        assert_eq!(std::path::Path::new(&cfg.output_dir), dir.path());
        assert!(super::set_path(&mut cfg, "logo_path", &dir.path().join("missing.png")).is_err());
        assert_eq!(cfg.custom_logo_art.as_ref().unwrap().len(), 512);
        Ok(())
    }
    #[test]
    fn appearance_has_separate_sections_and_folder_parent_cannot_escape_root() {
        let cfg = super::Config::default();
        assert_eq!(
            super::menu("Внешний вид", &cfg, false)
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            [
                "language",
                "Клиент",
                "Стиль уведомлений",
                "logo_path",
                "logo_mode",
                "back"
            ]
        );
        assert!(
            super::menu("Клиент", &cfg, false)
                .iter()
                .any(|(id, _)| *id == "client_text")
        );
        assert!(
            super::menu("Стиль уведомлений", &cfg, false)
                .iter()
                .any(|(id, _)| *id == "notice_text")
        );
        let mut path = std::path::PathBuf::new();
        super::enter_folder(&mut path, "Game/");
        assert_eq!(path, std::path::PathBuf::from("Game"));
        super::enter_folder(&mut path, "../");
        super::enter_folder(&mut path, "../");
        assert!(path.as_os_str().is_empty());
    }
    #[test]
    fn pasted_color_replaces_current_value() {
        let mut value = "#1E1E2E".into();
        let mut replace = true;
        super::insert_edit(&mut value, &mut replace, "#123456");
        assert_eq!(value, "#123456");
        assert!(!replace);
    }
    use super::*;
    #[test]
    fn held_single_key_and_modifier_chords() {
        let numpad = Hold::from_virtual_keys(&[101]).unwrap().unwrap();
        assert_eq!(numpad.name, "Numpad5");
        assert_eq!(numpad.keys, [101]);
        let upper = Hold::from_virtual_keys(&[53]).unwrap().unwrap();
        assert_eq!(upper.name, "5");
        assert_ne!(upper.keys, numpad.keys);
        let chord = Hold::from_virtual_keys(&[16, 17, 101]).unwrap().unwrap();
        assert_eq!(chord.name, "Ctrl+Shift+Numpad5");
        assert_eq!(chord.keys, [101, 17, 16]);
        assert_eq!(
            Hold::from_virtual_keys(&[17]).unwrap().unwrap().name,
            "Ctrl"
        );
        assert!(Hold::from_virtual_keys(&[]).unwrap().is_none());
        assert!(Hold::from_virtual_keys(&[100, 101]).is_err());
    }
    #[test]
    fn default_home_and_binding() {
        let cfg: Config = serde_json::from_str("{}").unwrap();
        assert!(cfg.replay_enabled);
        assert_eq!(
            menu("Главная", &cfg, false)
                .iter()
                .map(|x| x.0)
                .collect::<Vec<_>>(),
            ["rec", "replay", "Настройки", "gallery"]
        );
        let binding = Hold::from_event(KeyEvent::new(
            KeyCode::F(10),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ))
        .unwrap();
        assert_eq!(binding.name, "Ctrl+Shift+F10");
        assert_eq!(binding.keys, [121, 17, 16]);
        let mut keypad = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE);
        keypad.state = crossterm::event::KeyEventState::KEYPAD;
        let binding = Hold::from_event(keypad).unwrap();
        assert_eq!(binding.name, "Numpad1");
        assert_eq!(binding.keys, [97]);
    }
}
