use crate::Error;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, time::SystemTime};
use std::{
    fs,
    io::{self, Write},
};
use tempfile::NamedTempFile;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClipMark {
    pub created: SystemTime,
    pub favorite: bool,
    pub trashed: bool,
}
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Encoder {
    Cpu,
    Gpu,
}
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Codec {
    H264,
    H265,
    AV1,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum BufferMethod {
    Gpu,
    Cpu,
    Ram,
}
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum BufferStorage {
    Ram,
    Disk,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub language: String,
    pub capture_method: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub clip_marks: BTreeMap<PathBuf, ClipMark>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, Config>,
    pub auto_delete: bool,
    pub retention_days: u32,
    pub auto_delete_days: Option<u32>,
    pub max_storage_gb: Option<f32>,
    pub encoder: Encoder,
    pub direct_nvenc: bool,
    pub resolution: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub audio_enabled: bool,
    pub separate_audio_tracks: bool,
    pub codec: Codec,
    pub mic_device_id: Option<String>,
    pub mic_enabled: bool,
    pub system_volume: f32,
    pub mic_volume: f32,
    pub capture_cursor: bool,
    pub output_dir: String,
    pub hotkey: String,
    pub replay_hotkey: String,
    pub countdown_seconds: u32,
    pub theme_color: String,
    pub background_first: String,
    pub background_second: String,
    pub background_angle: f32,
    pub background_gradient: bool,
    pub client_text: String,
    pub notice_first: String,
    pub notice_second: String,
    pub notice_text: String,
    pub notice_angle: f32,
    pub notice_gradient: bool,
    pub show_logo: bool,
    pub autostart: bool,
    pub logo_art_width: usize,
    pub logo_mode: crate::logo_art::Mode,
    pub custom_logo_art: Option<Vec<crate::logo_art::StyledChar>>,
    pub custom_logo_rgba: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_logo_animation: Option<std::sync::Arc<crate::logo_art::Animation>>,
    pub rounded_borders: bool,
    pub buffer_method: BufferMethod,
    pub buffer_storage: BufferStorage,
    pub app_volumes: BTreeMap<String, u8>,
    pub replay_enabled: bool,
    pub replay_seconds: u32,
    pub notify_recording: bool,
    pub notify_replay: bool,
    pub notify_upload: bool,
    pub show_timer: bool,
    pub cloud_service: String,
    pub cloud_url: String,
    pub cloud_field: String,
    pub explorer_integration: bool,
    pub beep_on_start: bool,
    pub beep_on_stop: bool,
    pub sound_start_path: Option<String>,
    pub sound_stop_path: Option<String>,
    pub sound_replay_path: Option<String>,
    pub custom_sound_path: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: "en".into(),
            capture_method: "WGC".into(),
            clip_marks: BTreeMap::new(),
            profiles: BTreeMap::new(),
            auto_delete: false,
            retention_days: 30,
            auto_delete_days: None,
            max_storage_gb: None,
            encoder: Encoder::Gpu,
            direct_nvenc: false,
            resolution: 1080,
            fps: 30,
            bitrate_mbps: 10,
            audio_enabled: true,
            separate_audio_tracks: false,
            codec: Codec::H264,
            mic_device_id: None,
            mic_enabled: false,
            system_volume: 1.0,
            mic_volume: 1.0,
            capture_cursor: true,
            output_dir: default_output_dir().to_string_lossy().into_owned(),
            hotkey: "Ctrl+Shift+F9".into(),
            replay_hotkey: "F10".into(),
            countdown_seconds: 3,
            theme_color: "White".into(),
            background_first: "#1E1E2E".into(),
            background_second: "#CDD6F4".into(),
            background_angle: 0.,
            background_gradient: false,
            client_text: "#CDD6F4".into(),
            notice_first: "#1C1C1C".into(),
            notice_second: "#323248".into(),
            notice_text: "#FFFFFF".into(),
            notice_angle: 0.,
            notice_gradient: false,
            show_logo: true,
            autostart: false,
            logo_art_width: 32,
            logo_mode: Default::default(),
            custom_logo_art: None,
            custom_logo_rgba: None,
            custom_logo_animation: None,
            rounded_borders: true,
            buffer_method: BufferMethod::Gpu,
            buffer_storage: BufferStorage::Ram,
            app_volumes: BTreeMap::new(),
            replay_enabled: true,
            replay_seconds: 10,
            notify_recording: true,
            notify_replay: true,
            notify_upload: true,
            show_timer: true,
            cloud_service: "Gofile".into(),
            cloud_url: String::new(),
            cloud_field: "file".into(),
            explorer_integration: false,
            beep_on_start: true,
            beep_on_stop: true,
            sound_start_path: None,
            sound_stop_path: None,
            sound_replay_path: None,
            custom_sound_path: None,
        }
    }
}

pub fn path() -> Result<PathBuf, Error> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|path| PathBuf::from(path).join("AppData/Roaming"))
                .filter(|path| path.is_absolute())
        })
        .map(|path| path.join("Rewindly/config.json"))
        .ok_or_else(|| "Windows user profile directory is unavailable".into())
}

fn read_config(
    path: &std::path::Path,
    old: &std::path::Path,
) -> io::Result<Option<(Vec<u8>, bool)>> {
    match fs::read(path) {
        Ok(data) => Ok(Some((data, false))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match fs::read(old) {
            Ok(data) => Ok(Some((data, true))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
}

pub fn default_output_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Videos")
        .join("Rewindly")
}

impl Config {
    pub fn load() -> Result<Self, Error> {
        let path = path()?;
        let (data, old_location) =
            match read_config(&path, &std::env::temp_dir().join("rewindly_config.json"))? {
                None => {
                    let mut cfg = Self::default();
                    cfg.direct_nvenc = crate::nvenc::available(&cfg);
                    fs::create_dir_all(&cfg.output_dir)?;
                    cfg.save()?;
                    return Ok(cfg);
                }
                Some(data) => data,
            };
        let mut cfg: Self = serde_json::from_slice(&data)?;
        let legacy: serde_json::Value = serde_json::from_slice(&data)?;
        let mut migrated = old_location || legacy.get("cloud_key").is_some();
        if legacy["custom_logo_art"].as_array().is_some_and(|art| {
            art.iter()
                .any(|pixel| pixel.get("background_color").is_none())
        }) {
            let mode = cfg.logo_mode;
            if crate::logo_art::set_mode(&mut cfg, crate::logo_art::Mode::Color).is_ok() {
                crate::logo_art::set_mode(&mut cfg, mode)?;
                migrated = true;
            }
        }
        if !matches!(cfg.cloud_service.as_str(), "Gofile" | "Filebin" | "Custom") {
            cfg.cloud_service = "Gofile".into();
            migrated = true;
        }
        if legacy.get("logo_animation").is_some() || cfg.logo_art_width > 32 {
            crate::logo_art::normalize_cache(&mut cfg)?;
            migrated = true;
        }
        cfg.validate()?;
        // An existing backend value is an explicit preference, including false.
        if legacy.get("direct_nvenc").is_none() {
            cfg.direct_nvenc = crate::nvenc::available(&cfg);
            migrated = true;
        }
        if migrated {
            cfg.save()?;
        }
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if let Some(animation) = &self.custom_logo_animation {
            animation.validate()?;
        }
        if !matches!(self.language.as_str(), "en" | "ru") {
            return Err("Unsupported language; choose en or ru".into());
        }
        if self.countdown_seconds > 60 {
            return Err("Обратный отсчёт должен быть от 0 до 60 секунд".into());
        }
        if !matches!(self.capture_method.as_str(), "WGC" | "DXGI") {
            return Err("Метод захвата: WGC или DXGI".into());
        }
        if !matches!(self.cloud_service.as_str(), "Gofile" | "Filebin" | "Custom") {
            return Err("Выберите Gofile, Filebin или Custom".into());
        }
        if self.auto_delete_days == Some(0)
            || self
                .max_storage_gb
                .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            return Err("Лимиты хранилища должны быть больше нуля".into());
        }
        if self.app_volumes.values().any(|v| *v > 100) {
            return Err("Громкость приложения должна быть от 0 до 100%".into());
        }
        if !(1..=60).contains(&self.replay_seconds) {
            return Err("Длительность мгновенного повтора должна быть от 1 до 60 секунд".into());
        }
        if !(1..=3650).contains(&self.retention_days) {
            return Err("Срок хранения должен быть от 1 до 3650 дней".into());
        }
        for gain in [self.system_volume, self.mic_volume] {
            if !(0.0..=2.0).contains(&gain) || (gain * 10.0).fract().abs() > 0.00001 {
                return Err("Громкость должна быть от 0.0 до 2.0 с шагом 0.1".into());
            }
        }
        if self.mic_enabled && self.mic_device_id.as_deref().is_none_or(str::is_empty) {
            return Err("Выберите микрофон".into());
        }
        if self.output_dir.trim().is_empty() {
            return Err("Укажите папку сохранения".into());
        }
        if !(2..=16384).contains(&self.resolution) || !self.resolution.is_multiple_of(2) {
            return Err("Высота должна быть чётным числом от 2 до 16384 пикселей".into());
        }
        if !(1..=1000).contains(&self.fps) {
            return Err("FPS должен быть от 1 до 1000".into());
        }
        if self.bitrate_mbps == 0 || self.bitrate_mbps.checked_mul(1_000_000).is_none() {
            return Err("Битрейт должен быть от 1 до 4294 Мбит/с".into());
        }
        Ok(())
    }
    pub fn create_profile(&mut self, name: &str) -> Result<(), Error> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("Имя профиля: от 1 до 64 символов без управляющих знаков".into());
        }
        if self.profiles.contains_key(name) {
            return Err("Профиль с таким именем уже существует".into());
        }
        self.validate()?;
        let mut snapshot = self.clone();
        snapshot.profiles.clear();
        snapshot.clip_marks.clear();
        self.profiles.insert(name.to_owned(), snapshot);
        Ok(())
    }

    pub fn apply_profile(&mut self, name: &str) -> Result<(), Error> {
        let mut snapshot = self.profiles.get(name).ok_or("Профиль не найден")?.clone();
        crate::logo_art::normalize_cache(&mut snapshot)?;
        snapshot.validate()?;
        snapshot.profiles = std::mem::take(&mut self.profiles);
        snapshot.clip_marks = std::mem::take(&mut self.clip_marks);
        *self = snapshot;
        Ok(())
    }

    pub fn save(&self) -> Result<(), Error> {
        self.save_to(&path()?)
    }

    fn save_to(&self, destination: &std::path::Path) -> Result<(), Error> {
        let directory = destination.parent().ok_or("Missing settings directory")?;
        fs::create_dir_all(directory)?;
        let mut tmp = NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(&mut tmp, self)?;
        writeln!(tmp)?;
        tmp.as_file().sync_all()?;
        tmp.persist(destination)?;
        Ok(())
    }
}

impl std::fmt::Display for Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
        })
    }
}

impl std::fmt::Display for BufferMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Ram => "RAM",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_migrate_once_and_survive_removing_the_old_cache() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("temp/rewindly_config.json");
        let destination = dir.path().join("AppData/Rewindly/config.json");
        fs::create_dir_all(old.parent().unwrap())?;
        let mut cfg = Config {
            fps: 144,
            language: "ru".into(),
            hotkey: "NumPadSubtract".into(),
            ..Config::default()
        };
        cfg.create_profile("My game")?;
        fs::write(&old, serde_json::to_vec(&cfg)?)?;
        let (data, migrated) = read_config(&destination, &old)?.unwrap();
        assert!(migrated);
        let restored: Config = serde_json::from_slice(&data)?;
        restored.save_to(&destination)?;
        fs::remove_dir_all(old.parent().unwrap())?;
        let (data, migrated) = read_config(&destination, &old)?.unwrap();
        assert!(!migrated);
        assert!(serde_json::from_slice::<Config>(&data)? == cfg);
        restored.save_to(&destination)?;
        // A broken persistent config must not be overwritten by older temporary settings.
        fs::write(&destination, b"broken JSON")?;
        fs::create_dir_all(old.parent().unwrap())?;
        fs::write(&old, serde_json::to_vec(&cfg)?)?;
        assert_eq!(
            read_config(&destination, &old)?.unwrap(),
            (b"broken JSON".to_vec(), false)
        );
        Ok(())
    }
    #[test]
    fn countdown_accepts_zero_and_rejects_excessive_values() {
        for seconds in [0, 3, 60] {
            assert!(
                Config {
                    countdown_seconds: seconds,
                    ..Config::default()
                }
                .validate()
                .is_ok()
            );
        }
        assert!(
            Config {
                countdown_seconds: 61,
                ..Config::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn uses_persistent_config_and_user_video_library() {
        assert!(path().unwrap().ends_with("Rewindly/config.json"));
        assert_ne!(
            path().unwrap(),
            std::env::temp_dir().join("rewindly_config.json")
        );
        assert!(default_output_dir().ends_with(std::path::Path::new("Videos").join("Rewindly")));
    }

    #[test]
    fn profiles_round_trip_and_restore_settings() -> Result<(), Error> {
        let mut cfg = Config {
            fps: 144,
            codec: Codec::H265,
            direct_nvenc: true,
            output_dir: "E:/Clips".into(),
            mic_volume: 0.5,
            ..Config::default()
        };
        cfg.create_profile("  Игра  ")?;
        cfg.fps = 30;
        cfg.output_dir = "D:/Videos".into();
        cfg.mic_volume = 1.0;
        cfg.create_profile("Учёба")?;
        let mark = ClipMark {
            created: SystemTime::now(),
            favorite: true,
            trashed: false,
        };
        cfg.clip_marks.insert("clip.mp4".into(), mark);
        let json = serde_json::to_vec(&cfg)?;
        let mut restored: Config = serde_json::from_slice(&json)?;
        restored.apply_profile("Игра")?;
        assert_eq!(restored.fps, 144);
        assert_eq!(restored.codec, Codec::H265);
        assert!(restored.direct_nvenc);
        assert_eq!(restored.output_dir, "E:/Clips");
        assert_eq!(restored.mic_volume, 0.5);
        assert_eq!(restored.profiles.len(), 2);
        assert!(restored.profiles.values().all(|p| p.profiles.is_empty()));
        assert!(restored.clip_marks[std::path::Path::new("clip.mp4")].favorite);
        restored.apply_profile("Учёба")?;
        assert_eq!(restored.fps, 30);
        assert_eq!(restored.output_dir, "D:/Videos");
        Ok(())
    }

    #[test]
    fn invalid_profiles_do_not_replace_settings() -> Result<(), Error> {
        let mut cfg = Config::default();
        for name in ["", " ", "bad\nname", &"a".repeat(65)] {
            assert!(cfg.create_profile(name).is_err());
        }
        cfg.create_profile("Игра")?;
        assert!(cfg.create_profile("Игра").is_err());
        assert!(cfg.apply_profile("missing").is_err());
        cfg.profiles.get_mut("Игра").ok_or("Нет профиля")?.fps = 0;
        assert!(cfg.apply_profile("Игра").is_err());
        assert_eq!(cfg.fps, 30);
        assert_eq!(cfg.profiles.len(), 1);
        Ok(())
    }

    #[test]
    fn legacy_key_is_not_serialized() -> Result<(), Error> {
        let cfg: Config = serde_json::from_str(r#"{"cloud_key":"old-secret"}"#)?;
        assert_eq!(cfg.cloud_service, "Gofile");
        let json = serde_json::to_string(&cfg)?;
        assert!(!json.contains("cloud_key"));
        assert!(!json.contains("old-secret"));
        Ok(())
    }
}
