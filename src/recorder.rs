use crate::{
    Error, audio,
    config::{Codec, Config, Encoder},
};
use chrono::Local;
use std::os::windows::process::CommandExt;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    encoder::{AudioSettingsBuilder, VideoSettingsBuilder, VideoSettingsSubType},
    frame::Frame,
    graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl},
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
};

struct Capture {
    encoder: Option<crate::encoder::Encoder>,
    origin: Option<i64>,
    start: Option<Instant>,
    fps: u32,
    next_slot: u64,
    last_image: Option<crate::encoder::Snapshot>,
}

impl GraphicsCaptureApiHandler for Capture {
    type Flags = (Config, (u32, u32), PathBuf);
    type Error = Error;
    fn new(ctx: Context<Self::Flags>) -> Result<Self, Error> {
        let (cfg, (width, height), path) = ctx.flags;
        let encoder = crate::encoder::Encoder::file(&cfg, (width, height), &path)?;
        Ok(Self {
            encoder: Some(encoder),
            origin: None,
            start: None,
            fps: cfg.fps,
            next_slot: 0,
            last_image: None,
        })
    }
    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> Result<(), Error> {
        let now = Instant::now();
        let start = *self.start.get_or_insert(now);
        if self.origin.is_none() {
            // SystemRelativeTime and WASAPI packet positions share the Windows QPC clock.
            self.origin = Some(frame.timestamp()?.Duration);
        }
        let slot = self.slot_at(now.duration_since(start));
        if slot < self.next_slot {
            return Ok(());
        }
        self.emit_until(slot)?;
        self.last_image = Some(self.encoder.as_mut().unwrap().snapshot(frame)?);
        self.emit_until(slot + 1)
    }
}

impl Capture {
    fn slot_at(&self, elapsed: Duration) -> u64 {
        (elapsed.as_nanos() * u128::from(self.fps) / 1_000_000_000) as u64
    }

    fn emit_until(&mut self, end_slot: u64) -> Result<(), Error> {
        let Some(image) = &self.last_image else {
            return Ok(());
        };
        // Convert absolute slot boundaries, so 120/144 fps never accumulate rounding error.
        let pts = |slot: u64| (u128::from(slot) * 10_000_000 / u128::from(self.fps)) as i64;
        let encoder = self.encoder.as_mut().unwrap();
        while self.next_slot < end_slot {
            encoder.send_snapshot(image, pts(self.next_slot), pts(self.next_slot + 1))?;
            self.next_slot += 1;
        }
        Ok(())
    }

    fn hold_image_until(&mut self, now: Instant) -> Result<(), Error> {
        if let Some(start) = self.start {
            self.emit_until(self.slot_at(now.saturating_duration_since(start)) + 1)?;
        }
        Ok(())
    }
}

pub fn output_size(cfg: &Config, (w, h): (u32, u32)) -> (u32, u32) {
    let width = (w as f64 * cfg.resolution as f64 / h as f64 / 2.0).round() as u32 * 2;
    (width.max(2), cfg.resolution)
}

pub fn video_settings(cfg: &Config, source: (u32, u32)) -> VideoSettingsBuilder {
    let output = output_size(cfg, source);
    let subtype = match cfg.codec {
        Codec::H264 => VideoSettingsSubType::H264,
        Codec::H265 => VideoSettingsSubType::HEVC,
        Codec::AV1 => VideoSettingsSubType::AV1,
    };
    VideoSettingsBuilder::new(output.0, output.1)
        .source_size(source.0, source.1)
        .hardware_acceleration(matches!(cfg.encoder, Encoder::Gpu))
        .frame_rate(cfg.fps)
        .bitrate(cfg.bitrate_mbps * 1_000_000)
        .sub_type(subtype)
}

pub fn audio_settings(cfg: &Config) -> AudioSettingsBuilder {
    AudioSettingsBuilder::default().disabled(!(cfg.audio_enabled || cfg.mic_enabled))
}

fn prepare_audio(cfg: &mut Config, process_loopback: bool) {
    if cfg.separate_audio_tracks && !process_loopback {
        cfg.separate_audio_tracks = false;
        log::warn!(
            "Раздельные дорожки недоступны на этой Windows; запись продолжается с общим звуком"
        );
    }
}

pub fn record(
    mut cfg: Config,
    started: impl FnOnce(),
    mut wait_stop: impl FnMut(Duration) -> bool,
    mut progress: impl FnMut(Duration, u64, u64),
) -> Result<String, Error> {
    prepare_audio(&mut cfg, audio::apps::can_exclude_feedback());
    let _apartment = (cfg.capture_method == "DXGI")
        .then(crate::com::Apartment::init)
        .transpose()?;
    let ffmpeg = cfg
        .separate_audio_tracks
        .then(crate::bundled::Ffmpeg::extract)
        .transpose()?;
    let dir = crate::root().join(&cfg.output_dir);
    std::fs::create_dir_all(&dir)?;
    let monitor = Monitor::primary()?;
    let size = (monitor.width()?, monitor.height()?);
    let name = Local::now()
        .format("Desktop %Y.%m.%d - %H.%M.%S%.3f.mp4")
        .to_string();
    let temp = crate::cache::mp4()?;
    let settings = capture_settings(&cfg, monitor, (cfg.clone(), size, temp.to_path_buf()))?;
    let control = if cfg.capture_method == "DXGI" {
        windows_capture::dxgi_capture::start::<Capture>(
            monitor,
            (cfg.clone(), size, temp.to_path_buf()),
            cfg.capture_cursor,
        )?
    } else {
        Capture::start_free_threaded(settings)?
    };
    let handler = control.callback();
    let tracks_dir = tempfile::tempdir()?;
    let (stop_tracks, tracks_rx) = std::sync::mpsc::channel();
    let tracks_worker = if cfg.separate_audio_tracks {
        let config = cfg.clone();
        let directory = tracks_dir.path().to_path_buf();
        let state = handler.clone();
        Some(std::thread::spawn(move || {
            audio::separate_tracks(&config, &directory, tracks_rx, || state.lock().origin)
        }))
    } else {
        None
    };
    let (stop_audio, stop_rx) = std::sync::mpsc::channel();
    let (ready, ready_rx) = std::sync::mpsc::sync_channel(1);
    let worker = (cfg.audio_enabled || cfg.mic_enabled).then(|| {
        let audio_handler = handler.clone();
        std::thread::spawn(move || {
            audio::run(
                &cfg,
                ready,
                stop_rx,
                || audio_handler.lock().origin,
                |pcm| {
                    audio_handler
                        .lock()
                        .encoder
                        .as_mut()
                        .unwrap()
                        .send_audio_buffer(pcm, 0)?;
                    Ok(())
                },
            )
        })
    });
    let mut video_result = Ok(());
    if worker.is_none() || ready_rx.recv().is_ok() {
        started();
        let mut last_report = Instant::now();
        let mut last_frames = handler.lock().next_slot;
        while !control.is_finished() && !worker.as_ref().is_some_and(|w| w.is_finished()) {
            let stop = wait_stop(Duration::from_millis(50));
            video_result = handler.lock().hold_image_until(Instant::now());
            if last_report.elapsed() >= Duration::from_secs(1) {
                let now = Instant::now();
                let state = handler.lock();
                let elapsed = state.start.map_or(Duration::ZERO, |s| s.elapsed());
                let frames = state.next_slot;
                drop(state);
                let fps = ((frames - last_frames) as f64
                    / now.duration_since(last_report).as_secs_f64())
                .round() as u64;
                let bytes = std::fs::metadata(&*temp).map_or(0, |m| m.len());
                progress(elapsed, fps, bytes);
                last_report = now;
                last_frames = frames;
            }
            if stop || video_result.is_err() {
                break;
            }
        }
    }
    drop(stop_audio);
    drop(stop_tracks);
    let tracks = tracks_worker
        .map(|w| {
            w.join()
                .unwrap_or_else(|_| Err("Audio track worker failed".into()))
        })
        .transpose();
    let stopped = control.stop();
    let result = worker
        .map(|w| {
            w.join()
                .unwrap_or_else(|_| Err("Ошибка потока аудио".into()))
        })
        .transpose();
    stopped?;
    video_result?;
    let mut handler = handler.lock();
    if handler.last_image.is_none() {
        return Err("DXGI/WGC: захват завершился до первого кадра".into());
    }
    let finished = handler.encoder.take().unwrap().finish();
    result?;
    finished?;
    if handler.last_image.is_none() {
        return Err("Захват завершён до первого кадра".into());
    }
    let tracks = tracks
        .unwrap_or_else(|error| {
            log::warn!("Separate audio unavailable: {error}");
            None
        })
        .unwrap_or_default();
    let path = dir.join(name);
    drop(handler);
    if tracks.is_empty() {
        crate::cache::publish(temp, &path)?;
    } else {
        let output = crate::cache::mp4()?;
        let mut command =
            std::process::Command::new(&ffmpeg.as_ref().ok_or("Missing embedded FFmpeg")?.path);
        command
            .creation_flags(0x08000000)
            .args(["-y", "-i"])
            .arg(&*temp);
        for (_, track) in &tracks {
            command.arg("-i").arg(track);
        }
        command.args(["-map", "0:v:0"]);
        let mut groups = std::collections::BTreeMap::<String, Vec<usize>>::new();
        for (i, (name, _)) in tracks.iter().enumerate() {
            groups.entry(name.to_lowercase()).or_default().push(i + 1);
        }
        let mut filters = Vec::new();
        for (i, (name, inputs)) in groups.iter().enumerate() {
            command.arg("-map");
            if inputs.len() == 1 {
                command.arg(format!("{}:a:0", inputs[0]));
            } else {
                let pads = inputs
                    .iter()
                    .map(|n| format!("[{n}:a:0]"))
                    .collect::<String>();
                filters.push(format!(
                    "{pads}amix=inputs={}:normalize=0[a{i}]",
                    inputs.len()
                ));
                command.arg(format!("[a{i}]"));
            }
            command
                .arg(format!("-metadata:s:a:{i}"))
                .arg(format!("title={name}"))
                .arg(format!("-metadata:s:a:{i}"))
                .arg(format!("handler_name={name}"));
        }
        if !filters.is_empty() {
            command.arg("-filter_complex").arg(filters.join(";"));
        }
        let result = command
            .args([
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                "+faststart",
            ])
            .arg(&*output)
            .output()?;
        if !result.status.success() {
            log::error!(
                "Audio mux failed; preserving original recording: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            crate::cache::publish(temp, &path)?;
            return Ok(path.display().to_string());
        }
        crate::cache::publish(output, &path)?;
    }
    Ok(path.display().to_string())
}

pub fn capture_settings<F>(
    cfg: &Config,
    monitor: Monitor,
    flags: F,
) -> Result<Settings<F, Monitor>, Error> {
    let interval = if GraphicsCaptureApi::is_minimum_update_interval_supported()? {
        MinimumUpdateIntervalSettings::Custom(Duration::from_secs_f64(1.0 / f64::from(cfg.fps)))
    } else {
        MinimumUpdateIntervalSettings::Default
    };
    Ok(Settings::new(
        monitor,
        if cfg.capture_cursor {
            CursorCaptureSettings::WithCursor
        } else {
            CursorCaptureSettings::WithoutCursor
        },
        if GraphicsCaptureApi::is_border_settings_supported()? {
            DrawBorderSettings::WithoutBorder
        } else {
            DrawBorderSettings::Default
        },
        SecondaryWindowSettings::Default,
        interval,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        flags,
    ))
}

#[cfg(test)]
mod dxgi_tests {
    use super::*;
    #[test]
    fn older_windows_falls_back_to_mixed_audio_without_changing_other_settings() -> Result<(), Error>
    {
        let cfg = Config {
            separate_audio_tracks: true,
            audio_enabled: true,
            mic_enabled: true,
            mic_device_id: Some("microphone-id".into()),
            system_volume: 0.5,
            ..Config::default()
        };
        let mut supported = cfg.clone();
        prepare_audio(&mut supported, true);
        assert!(supported.separate_audio_tracks);
        let mut fallback = cfg.clone();
        prepare_audio(&mut fallback, false);
        assert!(!fallback.separate_audio_tracks);
        let mut expected = serde_json::to_value(&cfg)?;
        expected["separate_audio_tracks"] = false.into();
        assert_eq!(serde_json::to_value(&fallback)?, expected);
        prepare_audio(&mut fallback, false);
        assert_eq!(serde_json::to_value(&fallback)?, expected);
        Ok(())
    }
    #[test]
    #[ignore = "требуется интерактивный рабочий стол Windows"]
    fn records_dxgi_with_cursor() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let cfg = Config {
            capture_method: "DXGI".into(),
            output_dir: dir.path().to_string_lossy().into_owned(),
            capture_cursor: true,
            audio_enabled: false,
            mic_enabled: false,
            direct_nvenc: false,
            fps: 30,
            resolution: 720,
            replay_seconds: 1,
            ..Config::default()
        };
        let _com = crate::com::Apartment::init()?;
        let (events, received) = std::sync::mpsc::channel();
        let replay = crate::replay::Replay::start(&cfg, &events).ok_or("Повтор не запущен")?;
        match received.recv_timeout(Duration::from_secs(15))? {
            crate::Event::Notice(message) if message.starts_with("Буфер активен") => {}
            crate::Event::Notice(message) => return Err(message.into()),
            _ => return Err("Повтор не готов".into()),
        }
        let begin = std::cell::Cell::new(Instant::now());
        let path = record(
            cfg,
            || {
                begin.set(Instant::now());
                eprintln!("DXGI started");
            },
            |delay| {
                std::thread::sleep(delay);
                begin.get().elapsed() > Duration::from_secs(3)
            },
            |elapsed, fps, _| {
                eprintln!("DXGI progress {elapsed:?} {fps}");
            },
        )?;
        assert!(std::fs::metadata(&path)?.len() > 1024);
        std::fs::copy(
            path,
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/dxgi-test.mp4"),
        )?;
        assert!(replay.save(Instant::now()));
        loop {
            match received.recv_timeout(Duration::from_secs(20))? {
                crate::Event::ReplaySaved(path) => {
                    assert!(std::fs::metadata(path)?.len() > 1024);
                    break;
                }
                crate::Event::Notice(message) if message.starts_with("Ошибка") => {
                    return Err(message.into());
                }
                _ => {}
            }
        }
        drop(replay);
        Ok(())
    }
}
