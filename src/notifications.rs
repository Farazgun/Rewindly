use crate::Error;
use std::{fs::OpenOptions, io::Write, path::PathBuf, ptr};
use windows_sys::Win32::Media::Audio::*;

pub fn init_log() -> Result<(), Error> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::root().join("rewindly.log"))?;
    env_logger::Builder::new()
        .filter_level(log::LevelFilter::Warn)
        .filter_module("rewindly", log::LevelFilter::Info)
        .filter_module("status", log::LevelFilter::Info)
        .target(env_logger::Target::Pipe(Box::new(file)))
        .format(|out, record| {
            let line = format!(
                "{} [{}] {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
                record.level(),
                record.args()
            );
            writeln!(out, "{line}")
        })
        .try_init()?;
    Ok(())
}

pub fn validate(path: &str) -> Result<PathBuf, Error> {
    let path = crate::root().join(path);
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
    {
        return Err("Нужен файл .wav".into());
    }
    let wav = hound::WavReader::open(&path)?;
    let rate = wav.spec().sample_rate;
    if rate == 0 || wav.duration() == 0 {
        return Err("Пустой или некорректный WAV".into());
    }
    if u64::from(wav.duration()) > 10 * u64::from(rate) {
        return Err("Слишком длинный звук: максимум 10 секунд".into());
    }
    Ok(path)
}

fn play(path: Option<&str>, cue: Cue) -> Result<(), Error> {
    use std::os::windows::ffi::OsStrExt;
    let (name, flags) = match path {
        Some(path) => (validate(path)?.into_os_string(), SND_FILENAME),
        None => (
            match cue {
                Cue::Start => "SystemAsterisk",
                Cue::Stop => "SystemExclamation",
                Cue::Replay => "SystemNotification",
            }
            .into(),
            SND_ALIAS,
        ),
    };
    let wide: Vec<_> = name.encode_wide().chain(Some(0)).collect();
    if unsafe {
        PlaySoundW(
            wide.as_ptr(),
            ptr::null_mut(),
            flags | SND_SYNC | SND_NODEFAULT,
        )
    } == 0
    {
        return Err("Не удалось воспроизвести сигнал".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub enum Cue {
    Start,
    Stop,
    Replay,
}
impl Cue {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Запись началась",
            Self::Stop => "Запись сохранена",
            Self::Replay => "Повтор сохранён",
        }
    }
    pub fn sound(self, cfg: &crate::config::Config) -> Option<Option<String>> {
        match self {
            Self::Start => cfg.beep_on_start.then(|| {
                cfg.sound_start_path
                    .clone()
                    .or_else(|| cfg.custom_sound_path.clone())
            }),
            Self::Stop => cfg.beep_on_stop.then(|| {
                cfg.sound_stop_path
                    .clone()
                    .or_else(|| cfg.custom_sound_path.clone())
            }),
            Self::Replay => Some(cfg.sound_replay_path.clone()),
        }
    }
}

fn toast(cue: Cue) -> Result<(), Error> {
    use windows::{
        Data::Xml::Dom::XmlDocument,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
        core::HSTRING,
    };
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    let name: Vec<_> = "Rewindly\0".encode_utf16().collect();
    let err = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!("Software\\Classes\\AppUserModelId\\Rewindly.Desktop"),
            windows_sys::w!("DisplayName"),
            REG_SZ,
            name.as_ptr().cast(),
            (name.len() * 2) as u32,
        )
    };
    if err != 0 {
        return Err(std::io::Error::from_raw_os_error(err as i32).into());
    }
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(r#"<toast><visual><binding template="ToastGeneric"><text>Rewindly</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#, cue.label())))?;
    let notification = ToastNotification::CreateToastNotification(&xml)?;
    // Shell banners have no HWND owned by Rewindly. Use the protected overlay for the banner.
    notification.SetSuppressPopup(true)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("Rewindly.Desktop"))?
        .Show(&notification)?;
    Ok(())
}

type Feedback = (Cue, Option<Option<String>>);
pub fn worker() -> (
    std::sync::mpsc::Sender<Feedback>,
    std::thread::JoinHandle<()>,
) {
    let (tx, rx) = std::sync::mpsc::channel::<Feedback>();
    let worker = std::thread::spawn(move || {
        let _apartment = crate::com::Apartment::init();
        for (cue, sound) in rx {
            if let Some(ref path) = sound
                && let Err(error) = play(path.as_deref(), cue)
            {
                log::warn!("Звук уведомления: {error}");
            }
            if (!matches!(cue, Cue::Replay) || sound.is_none())
                && let Err(e) = toast(cue)
            {
                log::warn!("Уведомление Windows: {e}");
            }
        }
    });
    (tx, worker)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "проигрывает три коротких сигнала через аудиоустройство Windows"]
    fn custom_cues_play_on_windows_endpoint() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cue.wav");
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 8000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for frame in 0..1200 {
            let sample = (frame as f32 * std::f32::consts::TAU * 880. / 8000.).sin() * 500.;
            writer.write_sample(sample as i16)?;
        }
        writer.finalize()?;
        for cue in [Cue::Start, Cue::Stop, Cue::Replay] {
            play(Some(path.to_str().ok_or("Invalid test path")?), cue)?;
        }
        Ok(())
    }

    #[test]
    fn custom_wav_limit_is_ten_seconds_for_mono_and_stereo() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let rate = 8000;
        for channels in [1, 2] {
            for frames in [0, rate * 2, rate * 10, rate * 10 + 1] {
                let path = dir.path().join(format!("{channels}-{frames}.wav"));
                let spec = hound::WavSpec {
                    channels,
                    sample_rate: rate,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                };
                let mut writer = hound::WavWriter::create(&path, spec)?;
                for _ in 0..frames * u32::from(channels) {
                    writer.write_sample(0i16)?;
                }
                writer.finalize()?;
                let result = validate(path.to_str().ok_or("Invalid test path")?);
                assert_eq!(
                    result.is_ok(),
                    frames > 0 && frames <= rate * 10,
                    "channels={channels}, frames={frames}"
                );
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "требуется Центр уведомлений Windows"]
    fn replay_toast_reaches_notification_center() -> Result<(), Error> {
        use windows::{UI::Notifications::ToastNotificationManager, core::HSTRING};
        let _apt = crate::com::Apartment::init()?;
        toast(Cue::Replay)?;
        let history = ToastNotificationManager::History()?;
        for _ in 0..20 {
            let entries = history.GetHistoryWithId(&HSTRING::from("Rewindly.Desktop"))?;
            for i in 0..entries.Size()? {
                let item = entries.GetAt(i)?;
                if item
                    .Content()?
                    .GetXml()?
                    .to_string()
                    .contains(Cue::Replay.label())
                {
                    return Ok(());
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err("Уведомление не обнаружено в истории Rewindly".into())
    }
}
