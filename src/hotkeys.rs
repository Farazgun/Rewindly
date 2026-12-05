use crate::{Error, Event, config::Config};
use std::{sync::mpsc, thread, time::Duration};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

const NAMES: &[(u32, &str)] = &[
    (8, "Backspace"),
    (9, "Tab"),
    (12, "Clear"),
    (13, "Enter"),
    (16, "Shift"),
    (17, "Ctrl"),
    (18, "Alt"),
    (19, "Pause"),
    (20, "CapsLock"),
    (27, "Escape"),
    (32, "Space"),
    (33, "PageUp"),
    (34, "PageDown"),
    (35, "End"),
    (36, "Home"),
    (37, "ArrowLeft"),
    (38, "ArrowUp"),
    (39, "ArrowRight"),
    (40, "ArrowDown"),
    (44, "PrintScreen"),
    (45, "Insert"),
    (46, "Delete"),
    (47, "Help"),
    (91, "MetaLeft"),
    (92, "MetaRight"),
    (93, "ContextMenu"),
    (95, "Sleep"),
    (106, "NumpadMultiply"),
    (107, "NumpadAdd"),
    (108, "NumpadSeparator"),
    (109, "NumpadSubtract"),
    (110, "NumpadDecimal"),
    (111, "NumpadDivide"),
    (144, "NumLock"),
    (145, "ScrollLock"),
    (160, "ShiftLeft"),
    (161, "ShiftRight"),
    (162, "ControlLeft"),
    (163, "ControlRight"),
    (164, "AltLeft"),
    (165, "AltRight"),
    (166, "BrowserBack"),
    (167, "BrowserForward"),
    (168, "BrowserRefresh"),
    (169, "BrowserStop"),
    (170, "BrowserSearch"),
    (171, "BrowserFavorites"),
    (172, "BrowserHome"),
    (173, "AudioVolumeMute"),
    (174, "AudioVolumeDown"),
    (175, "AudioVolumeUp"),
    (176, "MediaTrackNext"),
    (177, "MediaTrackPrevious"),
    (178, "MediaStop"),
    (179, "MediaPlayPause"),
    (180, "LaunchMail"),
    (181, "MediaSelect"),
    (182, "LaunchApp1"),
    (183, "LaunchApp2"),
    (186, "Semicolon"),
    (187, "Equal"),
    (188, "Comma"),
    (189, "Minus"),
    (190, "Period"),
    (191, "Slash"),
    (192, "Backquote"),
    (219, "BracketLeft"),
    (220, "Backslash"),
    (221, "BracketRight"),
    (222, "Quote"),
    (226, "IntlBackslash"),
];
pub fn key_name(vk: u32) -> String {
    match vk {
        48..=57 | 65..=90 => (vk as u8 as char).to_string(),
        96..=105 => format!("Numpad{}", vk - 96),
        112..=135 => format!("F{}", vk - 111),
        _ => NAMES
            .iter()
            .find(|(code, _)| *code == vk)
            .map_or_else(|| format!("VK_{vk:02X}"), |(_, name)| name.to_string()),
    }
}
pub fn keyboard_key(vk: u32) -> bool {
    (8..=254).contains(&vk) && !matches!(vk,16..=18|91|92|160..=165)
}
pub fn modifier(vk: u32) -> bool {
    matches!(vk,16..=18|91|92|160..=165)
}
#[derive(Debug, PartialEq)]
pub struct Binding {
    pub modifiers: u32,
    pub key: u32,
}
impl std::str::FromStr for Binding {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self, Error> {
        let parts: Vec<_> = text.split('+').map(str::trim).collect();
        let mut modifiers = 0;
        for part in &parts[..parts.len() - 1] {
            modifiers |= match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => MOD_CONTROL,
                "alt" | "option" => MOD_ALT,
                "shift" => MOD_SHIFT,
                "win" | "super" | "meta" | "command" => MOD_WIN,
                _ => return Err(format!("Unknown modifier: {part}").into()),
            };
        }
        let name = parts.last().unwrap().to_ascii_lowercase();
        let key = (8..=254)
            .find(|vk| key_name(*vk).eq_ignore_ascii_case(&name))
            .or_else(|| {
                name.strip_prefix("vk_")
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .filter(|vk| (8..=254).contains(vk))
            })
            .or(match name.as_str() {
                "return" => Some(13),
                "esc" => Some(27),
                "left" => Some(37),
                "up" => Some(38),
                "right" => Some(39),
                "down" => Some(40),
                "spacebar" => Some(32),
                _ => None,
            })
            .or_else(|| {
                name.strip_prefix("key")
                    .or_else(|| name.strip_prefix("digit"))
                    .filter(|s| s.len() == 1)
                    .map(|s| u32::from(s.as_bytes()[0].to_ascii_uppercase()))
            })
            .ok_or_else(|| format!("Unknown key: {text}"))?;
        Ok(Self { modifiers, key })
    }
}
struct Registered(Vec<i32>);
impl Drop for Registered {
    fn drop(&mut self) {
        for id in &self.0 {
            unsafe {
                UnregisterHotKey(std::ptr::null_mut(), *id);
            }
        }
    }
}
pub struct Listener(mpsc::Sender<()>, Option<thread::JoinHandle<()>>);
impl Listener {
    pub fn start(cfg: &Config, events: mpsc::Sender<Event>) -> Result<Self, Error> {
        let record: Binding = cfg.hotkey.parse()?;
        let replay: Binding = cfg.replay_hotkey.parse()?;
        let copy: Binding = "Ctrl+Shift+C".parse()?;
        if record == replay {
            return Err("Recording and replay shortcuts must differ".into());
        }
        let (stop, rx) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut registered = Registered(Vec::new());
            for (i, key) in [record, replay, copy].iter().enumerate() {
                let id = 0x4101 + i as i32;
                if unsafe {
                    RegisterHotKey(
                        std::ptr::null_mut(),
                        id,
                        key.modifiers | MOD_NOREPEAT,
                        key.key,
                    )
                } == 0
                {
                    let error = format!(
                        "Shortcut {} unavailable: {}",
                        key_name(key.key),
                        std::io::Error::last_os_error()
                    );
                    if i < 2 {
                        let _ = ready.send(Err(error));
                        return;
                    }
                    let _ = events.send(Event::Notice(error));
                } else {
                    registered.0.push(id);
                }
            }
            let _ = ready.send(Ok(()));
            loop {
                unsafe {
                    let mut msg: MSG = std::mem::zeroed();
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        if msg.message == WM_HOTKEY {
                            let event = match msg.wParam {
                                0x4101 => Some(Event::RecordKey),
                                0x4102 => Some(Event::ReplayKey(std::time::Instant::now())),
                                0x4103 => Some(Event::CopyPath),
                                _ => None,
                            };
                            if let Some(e) = event {
                                let _ = events.send(e);
                            }
                        } else {
                            DispatchMessageW(&msg);
                        }
                    }
                }
                if !matches!(
                    rx.recv_timeout(Duration::from_millis(5)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        started.recv()??;
        Ok(Self(stop, Some(worker)))
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(worker) = self.1.take() {
            let _ = worker.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_registers_and_releases_numpad_minus() -> Result<(), Error> {
        let cfg = Config {
            hotkey: "NumpadSubtract".into(),
            replay_hotkey: "Ctrl+Alt+Shift+NumpadMultiply".into(),
            ..Config::default()
        };
        let (tx, _) = mpsc::channel();
        let listener = Listener::start(&cfg, tx.clone())?;
        drop(listener);
        let listener = Listener::start(&cfg, tx)?;
        drop(listener);
        Ok(())
    }

    #[test]
    fn every_virtual_key_roundtrips() {
        for key in 8..=254 {
            let name = key_name(key);
            let parsed: Binding = name.parse().unwrap();
            assert_eq!(parsed.key, key, "{name}");
        }
    }
    #[test]
    fn numpad_operators_are_distinct() {
        for (name, key) in [
            ("NumpadSubtract", 109),
            ("NumpadAdd", 107),
            ("NumpadMultiply", 106),
            ("NumpadDivide", 111),
            ("NumpadDecimal", 110),
        ] {
            assert_eq!(name.parse::<Binding>().unwrap().key, key);
        }
        assert_ne!(
            "NumpadSubtract".parse::<Binding>().unwrap(),
            "Minus".parse::<Binding>().unwrap()
        );
        assert_eq!(
            "Ctrl+Shift+F9".parse::<Binding>().unwrap().modifiers,
            MOD_CONTROL | MOD_SHIFT
        );
    }
}
