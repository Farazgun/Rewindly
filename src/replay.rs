use crate::{Error, Event, audio, config::Config, library, recorder};
use chrono::Local;
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
mod export;
mod raw;
use crate::config::BufferMethod;
mod timeline;
#[cfg(test)]
use windows::{Storage::StorageFile, core::HSTRING};
use windows::{
    Storage::Streams::{IRandomAccessStream, InMemoryRandomAccessStream},
    core::Interface,
};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    encoder::{AudioSettingsBuilder, ContainerSettingsBuilder, VideoEncoder},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
};

const TICKS: u64 = 10_000_000;
const SEGMENT_SECONDS: u64 = 5;
const PCM_RATE: u64 = 48_000;
const PCM_FRAME: usize = 4;

fn pts(slot: u64, fps: u32) -> u64 {
    (u128::from(slot) * u128::from(TICKS) / u128::from(fps)) as u64
}

type Finalization = Arc<(Mutex<Option<Result<(), String>>>, std::sync::Condvar)>;

#[derive(Clone)]
struct Segment {
    finalized: Option<Finalization>,
    start: u64,
    end: u64,
    stream: windows::core::AgileReference<IRandomAccessStream>,
    _file: Option<Arc<tempfile::TempPath>>,
}

struct Buffer {
    finalizers: Vec<thread::JoinHandle<()>>,
    pending_frames: Arc<()>,
    raw: raw::History,
    cfg: Config,
    source: (u32, u32),
    origin: Option<(Instant, i64)>,
    last_arrival: Option<Instant>,

    next_slot: u64,
    first_slot: u64,
    last_image: Option<crate::encoder::Snapshot>,
    active: Option<(
        crate::encoder::Encoder,
        windows::core::AgileReference<IRandomAccessStream>,
        Option<Arc<tempfile::TempPath>>,
    )>,
    reusable_encoder: Option<crate::encoder::Encoder>,
    segments: VecDeque<Segment>,
    audio: Arc<Mutex<AudioRing>>,
    received: u64,
    early: u64,
    overloaded: u64,
    repeated: u64,
    slowest_callback: Duration,
}

#[derive(Default)]
struct AudioRing {
    bytes: VecDeque<u8>,
    end: u64,
}

impl AudioRing {
    fn push(&mut self, pcm: &[u8], seconds: u32) {
        self.end += (pcm.len() / PCM_FRAME) as u64;
        let keep = ((u64::from(seconds) + 1) * PCM_RATE) as usize * PCM_FRAME;
        let pcm = &pcm[pcm.len().saturating_sub(keep)..];
        self.bytes
            .drain(..self.bytes.len().saturating_sub(keep - pcm.len()));
        if self.bytes.capacity() < keep {
            self.bytes.reserve_exact(keep - self.bytes.len());
        }
        self.bytes.extend(pcm);
    }
}

impl GraphicsCaptureApiHandler for Buffer {
    type Flags = (Config, (u32, u32));
    type Error = Error;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Error> {
        Ok(Self::empty(ctx.flags.0, ctx.flags.1))
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> Result<(), Error> {
        if (frame.width(), frame.height()) != self.source {
            return Err("Размер экрана изменился".into());
        }
        let now = Instant::now();
        self.last_arrival = Some(now);
        let timestamp = frame.timestamp()?.Duration;
        self.received += 1;
        let (_, first_timestamp) = *self.origin.get_or_insert((now, timestamp));
        // Capture time is stable even when callback delivery is delayed by scheduling.
        let slot = ((i128::from(timestamp.saturating_sub(first_timestamp)).max(0)
            * i128::from(self.cfg.fps))
            / i128::from(TICKS)) as u64;
        if slot < self.next_slot {
            self.early += 1;
            return Ok(());
        }
        if self.cfg.buffer_method == BufferMethod::Ram {
            self.raw
                .push(pts(slot, self.cfg.fps), frame, self.cfg.replay_seconds)?;
            self.next_slot = slot + 1;
            return Ok(());
        }
        self.repeated += slot.saturating_sub(self.next_slot);
        self.emit_until(slot)?;
        self.ensure_encoder()?;
        // Under encoder pressure keep time with the previous texture instead of queuing new GPU allocations.
        if Arc::strong_count(&self.pending_frames) <= 4 {
            let mut image = self.active.as_mut().unwrap().0.snapshot(frame)?;
            image.track_queue(&self.pending_frames);
            self.last_image = Some(image);
        } else {
            self.overloaded += 1;
            self.repeated += 1;
        }
        let result = self.emit_until(slot + 1);
        self.slowest_callback = self.slowest_callback.max(now.elapsed());
        result
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        for worker in self.finalizers.drain(..) {
            let _ = worker.join();
        }
    }
}

struct Clip {
    raw: Vec<raw::RawFrame>,
    start: u64,
    end: u64,
    segments: Vec<Segment>,
    audio: Vec<u8>,
}

impl Buffer {
    fn empty(cfg: Config, source: (u32, u32)) -> Self {
        Self {
            cfg,
            source,
            origin: None,
            last_arrival: None,

            next_slot: 0,
            first_slot: 0,
            last_image: None,
            active: None,
            reusable_encoder: None,
            finalizers: Vec::new(),
            pending_frames: Arc::default(),
            raw: Default::default(),
            segments: VecDeque::new(),
            audio: Arc::default(),
            received: 0,
            early: 0,
            overloaded: 0,
            repeated: 0,
            slowest_callback: Duration::ZERO,
        }
    }

    fn slot_at(&self, elapsed: Duration) -> u64 {
        (elapsed.as_nanos() * u128::from(self.cfg.fps) / 1_000_000_000) as u64
    }

    fn ensure_encoder(&mut self) -> Result<(), Error> {
        if self.active.is_none() {
            let (stream, file): (IRandomAccessStream, Option<Arc<tempfile::TempPath>>) =
                if self.cfg.buffer_storage == crate::config::BufferStorage::Disk {
                    let dir = std::env::temp_dir().join("rewindly_buffer");
                    std::fs::create_dir_all(&dir)?;
                    let file = Arc::new(
                        tempfile::Builder::new()
                            .suffix(".mp4")
                            .tempfile_in(dir)?
                            .into_temp_path(),
                    );
                    let storage = windows::Storage::StorageFile::GetFileFromPathAsync(
                        &windows::core::HSTRING::from(file.as_os_str()),
                    )?
                    .join()?;
                    let stream = storage
                        .OpenAsync(windows::Storage::FileAccessMode::ReadWrite)?
                        .join()?;
                    (stream, Some(file))
                } else {
                    (InMemoryRandomAccessStream::new()?.cast()?, None)
                };
            let mut cfg = self.cfg.clone();
            cfg.encoder = if cfg.buffer_method == BufferMethod::Gpu {
                crate::config::Encoder::Gpu
            } else {
                crate::config::Encoder::Cpu
            };
            let encoder = if let Some(mut encoder) = self.reusable_encoder.take() {
                encoder.next_stream(&stream)?;
                encoder
            } else {
                crate::encoder::Encoder::stream(&cfg, self.source, &stream)?
            };
            self.first_slot = self.next_slot;
            self.active = Some((encoder, windows::core::AgileReference::new(&stream)?, file));
        }
        Ok(())
    }

    fn emit_until(&mut self, end: u64) -> Result<(), Error> {
        if self.last_image.is_none() {
            return Ok(());
        }
        while self.next_slot < end {
            self.ensure_encoder()?;
            let fps = self.cfg.fps;
            let base = pts(self.first_slot, fps);
            let boundary = self.first_slot
                + SEGMENT_SECONDS.min(u64::from(self.cfg.replay_seconds)) * u64::from(fps);
            let encoder = &mut self.active.as_mut().unwrap().0;
            while self.next_slot < end.min(boundary) {
                encoder.send_snapshot(
                    self.last_image.as_ref().unwrap(),
                    (pts(self.next_slot, fps) - base) as i64,
                    (pts(self.next_slot + 1, fps) - base) as i64,
                )?;
                self.next_slot += 1;
            }
            if self.next_slot == boundary {
                self.seal()?;
            }
        }
        Ok(())
    }

    fn hold_until_now(&mut self) -> Result<(), Error> {
        // Do not fill a slot while a real capture frame may still be waiting for delivery.
        if self
            .last_arrival
            .is_some_and(|last| last.elapsed() < Duration::from_millis(100))
        {
            return Ok(());
        }
        if let Some((origin, _)) = self.origin {
            // Leave the current interval open for a desktop update arriving this frame.
            let end = self.slot_at(origin.elapsed());
            if self.last_image.is_some() {
                self.repeated += end.saturating_sub(self.next_slot);
            }
            self.emit_until(end)?;
        }
        Ok(())
    }

    fn seal(&mut self) -> Result<(), Error> {
        if let Some((encoder, stream, file)) = self.active.take() {
            let finalized = Arc::new((Mutex::new(None), std::sync::Condvar::new()));
            let signal = finalized.clone();
            self.finalizers.retain(|worker| !worker.is_finished());
            if self.finalizers.len() >= 4 {
                return Err("Энкодер не успевает завершать сегменты повтора".into());
            }
            let end = pts(self.next_slot, self.cfg.fps);
            let cutoff = pts(self.next_slot.saturating_sub(1), self.cfg.fps)
                .saturating_sub(u64::from(self.cfg.replay_seconds) * TICKS);
            let mut retired = Vec::new();
            while self.segments.front().is_some_and(|s| s.end <= cutoff) {
                if let Some(segment) = self.segments.pop_front() {
                    retired.push(segment);
                }
            }
            let (reusable, finish) = encoder.end_segment()?;
            self.reusable_encoder = reusable;
            let worker = thread::Builder::new()
                .name("replay-seal".into())
                .spawn(move || {
                    drop(retired);
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(finish))
                        .map_err(|_| "Сбой завершения фрагмента".to_owned())
                        .and_then(|r| r.map_err(|e| e.to_string()));
                    *signal.0.lock().unwrap() = Some(result);
                    signal.1.notify_all();
                })?;
            self.finalizers.push(worker);
            self.segments.push_back(Segment {
                finalized: Some(finalized),
                start: pts(self.first_slot, self.cfg.fps),
                end,
                stream,
                _file: file,
            });
        }
        Ok(())
    }

    fn clip(&mut self, with_audio: bool, pressed: Instant) -> Result<Option<Clip>, Error> {
        let Some((origin, _)) = self.origin else {
            return Ok(None);
        };
        let end = (pressed.saturating_duration_since(origin).as_nanos() / 100) as u64;
        if end < pts(1, self.cfg.fps) {
            return Ok(None);
        }
        let ram = self.cfg.buffer_method == BufferMethod::Ram;
        if !ram {
            self.emit_until(self.slot_at(pressed.saturating_duration_since(origin)) + 1)?;
            self.seal()?;
        }
        let Some(first) = (if ram {
            self.raw.first()
        } else {
            self.segments.front().map(|s| s.start)
        }) else {
            return Ok(None);
        };
        let start = end
            .saturating_sub(u64::from(self.cfg.replay_seconds) * TICKS)
            .max(first);
        if end.saturating_sub(start) < pts(1, self.cfg.fps) {
            return Ok(None);
        }
        let mut audio = Vec::new();
        if with_audio {
            let ring = self.audio.lock().unwrap();
            let audio_start = ring.end - (ring.bytes.len() / PCM_FRAME) as u64;
            let first = start * PCM_RATE / TICKS;
            let last = end * PCM_RATE / TICKS;
            audio.resize(
                first.max(audio_start).min(last).saturating_sub(first) as usize * PCM_FRAME,
                0,
            );
            let offset = first.saturating_sub(audio_start) as usize * PCM_FRAME;
            let count = last.saturating_sub(first.max(audio_start)) as usize * PCM_FRAME;
            audio.extend(ring.bytes.iter().skip(offset).take(count));
            audio.resize((last - first) as usize * PCM_FRAME, 0);
        }
        let segments: Vec<_> = self
            .segments
            .iter()
            .filter(|s| s.start < end && s.end > start)
            .cloned()
            .collect();
        let raw = if ram {
            self.raw.clip(start, end)
        } else {
            Vec::new()
        };
        if segments.is_empty() && raw.is_empty() {
            return Ok(None);
        }
        Ok(Some(Clip {
            raw,
            start,
            end,
            segments,
            audio,
        }))
    }
}

fn save(cfg: &Config, clip: Clip, destination: Option<&std::path::Path>) -> Result<String, Error> {
    let dir = destination
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| crate::root().join(&cfg.output_dir));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(
        Local::now()
            .format("Replay %Y.%m.%d - %H.%M.%S%.3f.mp4")
            .to_string(),
    );
    let temp = crate::cache::mp4()?;
    if clip.raw.is_empty() {
        export::write(cfg, clip, &temp)?;
    } else {
        raw::encode(cfg, clip, &temp)?;
    }
    crate::cache::publish(temp, &path)?;
    if let Err(error) = library::track_recording(&path, cfg) {
        log::error!("Учёт записи: {error}");
    }
    Ok(path.to_string_lossy().into_owned())
}

pub struct Replay {
    directory: std::path::PathBuf,
    tx: mpsc::Sender<Event>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Replay {
    pub fn save(&self, pressed: Instant) -> bool {
        self.tx
            .send(Event::SaveReplay(
                pressed,
                crate::destinations::current(&self.directory),
            ))
            .is_ok()
    }
    pub fn start(cfg: &Config, status: &mpsc::Sender<Event>) -> Option<Self> {
        if !cfg.replay_enabled {
            return None;
        }
        let directory = crate::root().join(&cfg.output_dir);
        let (tx, rx) = mpsc::channel();
        let cfg = cfg.clone();
        let status = status.clone();
        let worker = thread::spawn(move || {
            if let Err(e) = run(&cfg, &rx, status.clone()) {
                let _ = status.send(Event::Notice(format!("Ошибка повтора: {e}")));
            }
        });
        Some(Self {
            directory,
            tx,
            worker: Some(worker),
        })
    }
}
impl Drop for Replay {
    fn drop(&mut self) {
        let _ = self.tx.send(Event::Eof);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn run(
    cfg: &Config,
    input: &mpsc::Receiver<Event>,
    status: mpsc::Sender<Event>,
) -> Result<bool, Error> {
    let _apartment = (cfg.capture_method == "DXGI")
        .then(crate::com::Apartment::init)
        .transpose()?;
    let monitor = Monitor::primary()?;
    let source = (monitor.width()?, monitor.height()?);
    let size = recorder::output_size(cfg, source);
    // Avoid a second FPS limiter in WGC: output cadence is already selected by capture timestamps.
    let mut capture_cfg = cfg.clone();
    capture_cfg.fps = cfg.fps.saturating_mul(2);
    let capture = if cfg.capture_method == "DXGI" {
        windows_capture::dxgi_capture::start::<Buffer>(
            monitor,
            (cfg.clone(), source),
            cfg.capture_cursor,
        )?
    } else {
        Buffer::start_free_threaded(recorder::capture_settings(
            &capture_cfg,
            monitor,
            (cfg.clone(), source),
        )?)?
    };
    let buffer = capture.callback();
    let with_audio = cfg.audio_enabled || cfg.mic_enabled;
    let (stop_audio, stop_rx) = mpsc::channel();
    let (ready, ready_rx) = mpsc::sync_channel(1);
    let sound = with_audio.then(|| {
        let cfg = cfg.clone();
        let buffer = buffer.clone();
        let ring = buffer.lock().audio.clone();
        thread::spawn(move || {
            audio::run(
                &cfg,
                ready,
                stop_rx,
                || buffer.lock().origin.map(|(_, ticks)| ticks),
                |pcm| {
                    ring.lock().unwrap().push(pcm, cfg.replay_seconds);
                    Ok(())
                },
            )
        })
    });
    let mut export: Option<thread::JoinHandle<Result<(), Error>>> = None;
    let mut eof = false;
    let mut buffering = Ok(());
    let mut diagnostics_at = Instant::now();
    if !with_audio || ready_rx.recv().is_ok() {
        let _ = status.send(Event::Notice(format!(
            "Буфер активен · {} с · {}×{}",
            cfg.replay_seconds, size.0, size.1
        )));
        while !capture.is_finished() && !sound.as_ref().is_some_and(|worker| worker.is_finished()) {
            if let Some(mut state) = buffer.try_lock() {
                buffering = state.hold_until_now();
                if diagnostics_at.elapsed() >= Duration::from_secs(5) {
                    log::info!(
                        "Повтор за {:.1} с: получено кадров {}, рано {}, перегрузка {}, повторено кадров {}, максимальное время обработки {:.1} мс",
                        diagnostics_at.elapsed().as_secs_f64(),
                        state.received,
                        state.early,
                        state.overloaded,
                        state.repeated,
                        state.slowest_callback.as_secs_f64() * 1000.0,
                    );
                    state.received = 0;
                    state.early = 0;
                    state.overloaded = 0;
                    state.repeated = 0;
                    state.slowest_callback = Duration::ZERO;
                    diagnostics_at = Instant::now();
                }
            }
            if buffering.is_err() {
                break;
            }
            if export.as_ref().is_some_and(|worker| worker.is_finished()) {
                finish_export(&mut export, &status);
            }
            match input.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::ReplayKey(_) | Event::SaveReplay(_, _)) if export.is_some() => {
                    let _ = status.send(Event::Notice("Предыдущий повтор ещё сохраняется".into()));
                }
                Ok(event @ (Event::ReplayKey(_) | Event::SaveReplay(_, _))) => {
                    let (pressed, destination) = match event {
                        Event::ReplayKey(pressed) => (pressed, None),
                        Event::SaveReplay(pressed, directory) => (pressed, Some(directory)),
                        _ => unreachable!(),
                    };
                    let buffer = buffer.clone();
                    let cfg = cfg.clone();
                    let status = status.clone();
                    let _ = status.send(Event::Notice("Сохранение повтора…".into()));
                    export = Some(thread::spawn(move || {
                        let clip = buffer.lock().clip(with_audio, pressed)?;
                        if let Some(clip) = clip {
                            let last = clip.segments.last().map_or(clip.end, |s| s.end);
                            let path = save(&cfg, clip, destination.as_deref())?;
                            let mut state = buffer.lock();
                            state.raw.saved(last);
                            state.segments.retain(|seg| seg.end > last);
                            state.segments.shrink_to_fit();
                            let mut audio = state.audio.lock().unwrap();
                            let keep = audio.end.saturating_sub(last * PCM_RATE / TICKS) as usize
                                * PCM_FRAME;
                            let remove = audio.bytes.len().saturating_sub(keep);
                            audio.bytes.drain(..remove);
                            audio.bytes.shrink_to_fit();
                            let _ = status.send(Event::ReplaySaved(path));
                            Ok(())
                        } else {
                            let _ = status.send(Event::Notice("Буфер пока пуст".into()));
                            Ok(())
                        }
                    }));
                }

                Ok(Event::Eof) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    eof = true;
                    break;
                }
                _ => {}
            }
        }
    }
    drop(stop_audio);
    let stopped = capture.stop();
    let audio_result = sound.map(|worker| {
        worker
            .join()
            .unwrap_or_else(|_| Err("Сбой потока звука".into()))
    });
    finish_export(&mut export, &status);
    if let Some(result) = audio_result {
        result?;
    }
    stopped?;
    buffering?;
    Ok(!eof)
}

fn finish_export(
    export: &mut Option<thread::JoinHandle<Result<(), Error>>>,
    status: &mpsc::Sender<Event>,
) {
    if let Some(worker) = export.take()
        && let Err(error) = worker
            .join()
            .unwrap_or_else(|_| Err("Сбой потока сохранения".into()))
    {
        let _ = status.send(Event::Notice(format!("Ошибка сохранения повтора: {error}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Encoder;

    #[test]
    #[ignore = "реальный захват Windows и NVIDIA, длительность около 40 секунд"]
    fn direct_nvenc_live_replay_144fps() -> Result<(), Error> {
        let _ = env_logger::Builder::new()
            .filter_level(log::LevelFilter::Info)
            .try_init();
        let _com = crate::com::Apartment::init()?;
        let dir = crate::root().join("target").join("nvenc-live-check");
        std::fs::create_dir_all(&dir)?;
        let cfg = Config {
            direct_nvenc: true,
            fps: 144,
            resolution: 1080,
            replay_seconds: 30,
            buffer_storage: crate::config::BufferStorage::Disk,
            output_dir: dir.display().to_string(),
            ..Config::default()
        };
        let before = crate::nvenc::ENCODED_FRAMES.load(std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        let (status, events) = mpsc::channel();
        let worker = thread::spawn(move || run(&cfg, &rx, status));
        let result = (|| -> Result<(), Error> {
            match events.recv_timeout(Duration::from_secs(15))? {
                Event::Notice(s) if s.starts_with("Буфер активен") => println!("{s}"),
                Event::Notice(s) => return Err(s.into()),
                _ => return Err("Буфер не запустился".into()),
            }
            let until = Instant::now() + Duration::from_secs(33);
            while Instant::now() < until {
                match events.recv_timeout(Duration::from_millis(100)) {
                    Ok(Event::Notice(s)) if s.starts_with("Ошибка") => return Err(s.into()),
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err("Захват завершён до сохранения".into());
                    }
                    _ => {}
                }
            }
            tx.send(Event::ReplayKey(Instant::now()))?;
            loop {
                match events.recv_timeout(Duration::from_secs(45))? {
                    Event::ReplaySaved(_) => return Ok(()),
                    Event::Notice(s) if s.starts_with("Ошибка") => return Err(s.into()),
                    Event::Notice(s) => println!("{s}"),
                    _ => {}
                }
            }
        })();
        let _ = tx.send(Event::Eof);
        worker.join().map_err(|_| "Сбой потока повтора")??;
        result?;
        let count =
            crate::nvenc::ENCODED_FRAMES.load(std::sync::atomic::Ordering::Relaxed) - before;
        assert!(
            count >= 4320,
            "Прямой NVENC обработал только {count} кадров"
        );
        let path = std::fs::read_dir(&dir)?
            .filter_map(Result::ok)
            .map(|f| f.path())
            .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
            .ok_or("Нет файла повтора")?;
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
        let profile =
            windows::Media::MediaProperties::MediaEncodingProfile::CreateFromFileAsync(&file)?
                .join()?;
        let duration = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
            .join()?
            .OriginalDuration()?
            .Duration;
        assert_eq!(duration, 30 * TICKS as i64);
        assert_eq!(profile.Video()?.Height()?, 1080);
        assert_eq!(profile.Audio()?.ChannelCount()?, 2);
        println!(
            "NVENC live replay: frames={count}, duration=30s, audio=stereo, {}",
            path.display()
        );
        Ok(())
    }
    use std::sync::Arc;

    #[test]
    #[ignore = "требуется интерактивный рабочий стол Windows"]
    fn dxgi_pull_capture_probe() -> Result<(), Error> {
        use windows_capture::dxgi_duplication_api::{
            DxgiDuplicationApi, DxgiDuplicationFormat, Error as DxgiError,
        };
        let _com = crate::com::Apartment::init()?;
        let monitor = Monitor::primary()?;
        let expected = (monitor.width()?, monitor.height()?);
        let mut duplication =
            DxgiDuplicationApi::new_options(monitor, &[DxgiDuplicationFormat::Bgra8])?;
        let start = Instant::now();
        let mut frames = 0;
        let mut timeouts = 0;
        while start.elapsed() < Duration::from_secs(3) {
            match duplication.acquire_next_frame(7) {
                Ok(mut frame) => {
                    assert_eq!((frame.width(), frame.height()), expected);
                    assert_eq!(frame.format(), DxgiDuplicationFormat::Bgra8);
                    let pixels = frame.buffer()?;
                    let mut packed = Vec::new();
                    assert_eq!(
                        pixels.as_nopadding_buffer(&mut packed).len(),
                        expected.0 as usize * expected.1 as usize * 4
                    );
                    frames += 1;
                }
                Err(DxgiError::Timeout) => timeouts += 1,
                Err(error) => return Err(error.into()),
            }
        }
        duplication.recover(monitor)?;
        let recovered = duplication.acquire_next_frame(1000)?;
        assert_eq!((recovered.width(), recovered.height()), expected);
        println!("DXGI: {frames} кадров, {timeouts} ожиданий без кадра; сессия пересоздана");
        assert!(frames > 0, "DXGI не получил ни одного кадра");
        Ok(())
    }

    fn segment(cfg: &Config, source: (u32, u32), start: u64, value: u8) -> Result<Segment, Error> {
        let stream = InMemoryRandomAccessStream::new()?;
        let mut encoder = VideoEncoder::new_from_stream(
            recorder::video_settings(cfg, source),
            AudioSettingsBuilder::default().disabled(true),
            ContainerSettingsBuilder::default(),
            stream.cast()?,
        )?;
        let mut pixels = Vec::new();
        for _ in 0..source.1 {
            for x in 0..source.0 {
                let red = (x < source.0 / 2) == (value == 32);
                pixels.extend_from_slice(if red {
                    &[0, 0, 240, 255]
                } else {
                    &[240, 0, 0, 255]
                });
            }
        }
        let frame: Arc<[u8]> = pixels.into();
        // A mid-GOP cut must show the changed picture, including on the first output frame.
        let intro: Arc<[u8]> = [0, 200, 0, 255]
            .repeat((source.0 * source.1) as usize)
            .into();
        for slot in 0..u64::from(cfg.fps) {
            encoder.send_timed_buffer(
                if value == 32 && slot < u64::from(cfg.fps) / 3 {
                    intro.clone()
                } else {
                    frame.clone()
                },
                pts(slot, cfg.fps) as i64,
                pts(slot + 1, cfg.fps) as i64,
            )?;
        }
        encoder.finish()?;
        Ok(Segment {
            finalized: None,
            stream: windows::core::AgileReference::new(&stream.cast()?)?,
            _file: None,
            start,
            end: start + TICKS,
        })
    }

    #[test]
    fn replay_uses_recording_resolution_and_fps() {
        let cfg = Config {
            resolution: 1440,
            fps: 144,
            replay_seconds: 60,
            ..Config::default()
        };
        assert_eq!(recorder::output_size(&cfg, (1920, 1080)), (2560, 1440));
        let (video, _) = recorder::video_settings(&cfg, (1920, 1080))
            .build()
            .unwrap();
        assert_eq!(video.Height().unwrap(), 1440);
        assert_eq!(video.FrameRate().unwrap().Numerator().unwrap(), 144);
        assert_eq!(pts(60 * 144, 144), 60 * TICKS);
    }

    #[test]
    #[ignore = "требуется интерактивный рабочий стол Windows"]
    fn dxgi_replay_saves_clip() -> Result<(), Error> {
        let _com = crate::com::Apartment::init()?;
        let dir = tempfile::tempdir()?;
        let cfg = Config {
            capture_method: "DXGI".into(),
            audio_enabled: false,
            mic_enabled: false,
            resolution: 360,
            fps: 30,
            replay_seconds: 1,
            output_dir: dir.path().display().to_string(),
            ..Config::default()
        };
        let (tx, rx) = mpsc::channel();
        let (status, events) = mpsc::channel();
        let worker = thread::spawn(move || run(&cfg, &rx, status));
        let result = (|| -> Result<(), Error> {
            events.recv_timeout(Duration::from_secs(10))?;
            thread::sleep(Duration::from_secs(3));
            tx.send(Event::ReplayKey(Instant::now()))?;
            loop {
                match events.recv_timeout(Duration::from_secs(20))? {
                    Event::ReplaySaved(path) => {
                        assert!(std::fs::metadata(&path)?.len() > 1024);
                        let file =
                            StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
                        let clip = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
                            .join()?;
                        assert_eq!(clip.OriginalDuration()?.Duration, TICKS as i64);
                        break;
                    }
                    Event::Notice(s) if s.starts_with("Ошибка") || s == "Буфер пока пуст" =>
                    {
                        return Err(s.into());
                    }
                    _ => {}
                }
            }
            Ok(())
        })();
        let _ = tx.send(Event::Eof);
        worker.join().map_err(|_| "DXGI replay worker failed")??;
        result
    }

    #[test]
    fn replay_keeps_the_cut_and_audio_aligned() -> Result<(), Error> {
        let cfg = Config {
            replay_seconds: 1,
            ..Config::default()
        };
        let mut buffer = Buffer::empty(cfg, (320, 180));
        buffer.origin = Some((Instant::now() - Duration::from_secs(4), 0));
        buffer.segments.push_back(Segment {
            finalized: None,
            start: 0,
            end: 4 * TICKS,
            stream: windows::core::AgileReference::new(
                &InMemoryRandomAccessStream::new()?.cast()?,
            )?,
            _file: None,
        });
        let pressed = buffer.origin.unwrap().0 + Duration::from_secs(4);
        assert!(
            buffer
                .clip(true, pressed)?
                .unwrap()
                .audio
                .iter()
                .all(|v| *v == 0)
        );
        buffer
            .audio
            .lock()
            .unwrap()
            .push(&vec![7; (PCM_RATE as usize * 7 / 2) * PCM_FRAME], 1);
        let clip = buffer.clip(true, pressed)?.unwrap();
        assert_eq!(clip.start, 3 * TICKS);
        assert_eq!(clip.end - clip.start, TICKS);
        assert_eq!(clip.audio.len(), PCM_RATE as usize * PCM_FRAME);
        let midpoint = clip.audio.len() / 2;
        assert!(clip.audio[..midpoint].iter().all(|v| *v == 7));
        assert!(clip.audio[midpoint..].iter().all(|v| *v == 0));
        assert_eq!(buffer.clip(true, pressed)?.unwrap().start, clip.start);
        Ok(())
    }

    #[test]
    fn repeated_saves_export_only_the_last_configured_window() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let source = (320, 180);
        for seconds in [30, 60] {
            let cfg = Config {
                resolution: 180,
                fps: 10,
                replay_seconds: seconds,
                encoder: Encoder::Cpu,
                ..Config::default()
            };
            let sample = segment(&cfg, source, 0, 32)?;
            let mut buffer = Buffer::empty(cfg.clone(), source);
            let origin = Instant::now() - Duration::from_secs(165);
            buffer.origin = Some((origin, 0));
            for second in 100..165 {
                let mut seg = sample.clone();
                seg.start = second * TICKS;
                seg.end = seg.start + TICKS;
                buffer.segments.push_back(seg);
            }
            for instant in [163, 164] {
                let mut clip = buffer
                    .clip(false, origin + Duration::from_secs(instant))?
                    .unwrap();
                assert_eq!(
                    (clip.start, clip.end),
                    ((instant - u64::from(seconds)) * TICKS, instant * TICKS)
                );
                if instant == 164 {
                    clip.audio = vec![0; seconds as usize * PCM_RATE as usize * PCM_FRAME];
                    let path = dir.path().join(format!("{seconds}.mp4"));
                    export::write(&cfg, clip, &path)?;
                    let file = windows::Storage::StorageFile::GetFileFromPathAsync(
                        &HSTRING::from(path.as_os_str()),
                    )?
                    .join()?;
                    let duration = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
                        .join()?
                        .OriginalDuration()?
                        .Duration;
                    assert_eq!(duration, i64::from(seconds) * TICKS as i64);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn replay_exports_trimmed_mp4_with_shared_profile() -> Result<(), Error> {
        check_trimmed_mp4(Encoder::Cpu, BufferMethod::Cpu)
    }

    #[test]
    fn video_only_cut_between_frames_has_exact_duration() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let cfg = Config {
            encoder: Encoder::Cpu,
            buffer_method: BufferMethod::Cpu,
            fps: 30,
            resolution: 180,
            audio_enabled: false,
            ..Config::default()
        };
        let first = segment(&cfg, (320, 180), 0, 32)?;
        let mut second = first.clone();
        second.start = TICKS;
        second.end = 2 * TICKS;
        for (i, start) in [5_041_320, 9_980_000].into_iter().enumerate() {
            let clip = Clip {
                start,
                end: start + TICKS,
                segments: vec![first.clone(), second.clone()],
                raw: vec![],
                audio: vec![],
            };
            let path = dir.path().join(format!("cut{i}.mp4"));
            export::write(&cfg, clip, &path)?;
            let file =
                StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
            let duration = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
                .join()?
                .OriginalDuration()?
                .Duration;
            assert_eq!(duration, TICKS as i64, "cut at {start}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "проверка аппаратного кодирования требует GPU Windows"]
    fn gpu_replay_starts_cleanly_inside_a_gop() -> Result<(), Error> {
        check_trimmed_mp4(Encoder::Gpu, BufferMethod::Gpu)
    }

    fn check_trimmed_mp4(encoder: Encoder, buffer_method: BufferMethod) -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let cfg = Config {
            encoder,
            buffer_method,
            replay_seconds: 30,
            bitrate_mbps: 10,
            resolution: 360,
            fps: 120,
            output_dir: dir.path().display().to_string(),
            ..Config::default()
        };
        let source = (320, 180);
        let clip = Clip {
            raw: Vec::new(),
            start: TICKS / 2,
            end: TICKS * 3 / 2,
            segments: vec![
                segment(&cfg, source, 0, 32)?,
                segment(&cfg, source, TICKS, 192)?,
            ],
            audio: vec![0; PCM_RATE as usize * PCM_FRAME],
        };
        save(&cfg, clip, None)?;
        let path = std::fs::read_dir(dir.path())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "mp4"))
            .ok_or("MP4 не найден")?;
        let file = windows::Storage::StorageFile::GetFileFromPathAsync(
            &windows::core::HSTRING::from(path.as_os_str()),
        )?
        .join()?;
        let profile =
            windows::Media::MediaProperties::MediaEncodingProfile::CreateFromFileAsync(&file)?
                .join()?;
        let video = profile.Video()?;
        assert_eq!((video.Width()?, video.Height()?), (640, 360));
        // Windows reports an average derived from a frame duration rounded to 100 ns.
        let rate = video.FrameRate()?;
        let fps = f64::from(rate.Numerator()?) / f64::from(rate.Denominator()?);
        assert!((fps - 120.0).abs() < 0.01, "fps {fps}");
        assert_eq!(profile.Audio()?.ChannelCount()?, 2);
        use windows::Graphics::Imaging::*;
        use windows::Media::Editing::{MediaClip, MediaComposition, VideoFramePrecision};
        let composition = MediaComposition::new()?;
        composition
            .Clips()?
            .Append(&MediaClip::CreateFromFileAsync(&file)?.join()?)?;
        for (time, left_red) in [(0, true), (TICKS / 4, true), (3 * TICKS / 4, false)] {
            let thumbnail = composition
                .GetThumbnailAsync(
                    windows::Foundation::TimeSpan {
                        Duration: time as i64,
                    },
                    64,
                    36,
                    VideoFramePrecision::NearestFrame,
                )?
                .join()?;
            let decoder = BitmapDecoder::CreateAsync(&thumbnail)?.join()?;
            let pixels = decoder
                .GetPixelDataTransformedAsync(
                    BitmapPixelFormat::Bgra8,
                    BitmapAlphaMode::Ignore,
                    &BitmapTransform::new()?,
                    ExifOrientationMode::IgnoreExifOrientation,
                    ColorManagementMode::DoNotColorManage,
                )?
                .join()?
                .DetachPixelData()?;
            for y in [2, 18, 33] {
                for x in [12, 51] {
                    let p = &pixels[(64 * y + x) * 4..][..3];
                    let red = (x < 32) == left_red;
                    assert!(
                        if red {
                            p[2] > 180 && p[0] < 65
                        } else {
                            p[0] > 180 && p[2] < 65
                        },
                        "pixel t={time} {x},{y}: {p:?}"
                    );
                }
            }
        }
        let duration = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
            .join()?
            .OriginalDuration()?
            .Duration;
        assert!(
            (duration - TICKS as i64).abs() < (TICKS / 10) as i64,
            "duration {duration}"
        );
        Ok(())
    }

    #[test]
    #[ignore = "требуется интерактивный рабочий стол Windows"]
    fn all_buffer_methods_save_video_and_audio() -> Result<(), Error> {
        for (method, storage) in [
            (BufferMethod::Cpu, crate::config::BufferStorage::Ram),
            (BufferMethod::Ram, crate::config::BufferStorage::Ram),
            (BufferMethod::Gpu, crate::config::BufferStorage::Ram),
            (BufferMethod::Gpu, crate::config::BufferStorage::Disk),
        ] {
            let dir = tempfile::tempdir()?;
            let cfg = Config {
                buffer_method: method,
                buffer_storage: storage,
                fps: 8,
                resolution: 360,
                replay_seconds: 1,
                output_dir: dir.path().display().to_string(),
                ..Config::default()
            };
            let (tx, rx) = mpsc::channel();
            let (status, events) = mpsc::channel();
            let worker = thread::spawn(move || run(&cfg, &rx, status));
            let result = (|| -> Result<(), Error> {
                events.recv_timeout(Duration::from_secs(10))?;
                thread::sleep(Duration::from_secs(2));
                tx.send(Event::ReplayKey(Instant::now()))?;
                loop {
                    match events.recv_timeout(Duration::from_secs(20))? {
                        Event::ReplaySaved(_) => break,
                        Event::Notice(s) if s.starts_with("Ошибка") || s == "Буфер пока пуст" =>
                        {
                            return Err(s.into());
                        }
                        _ => {}
                    }
                }
                Ok(())
            })();
            let _ = tx.send(Event::Eof);
            worker.join().unwrap()?;
            result?;
            let path = std::fs::read_dir(dir.path())?
                .next()
                .ok_or("Нет файла")??
                .path();
            let file =
                StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
            let clip = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?.join()?;
            assert_eq!(
                clip.OriginalDuration()?.Duration,
                TICKS as i64,
                "{method:?}"
            );
            let profile =
                windows::Media::MediaProperties::MediaEncodingProfile::CreateFromFileAsync(&file)?
                    .join()?;
            assert_eq!(profile.Video()?.Height()?, 360);
            assert_eq!(profile.Audio()?.ChannelCount()?, 2);
        }
        Ok(())
    }

    #[test]
    #[ignore = "измерение записи с реальным захватом"]
    fn benchmark_recording() -> Result<(), Error> {
        use windows_sys::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };
        let dir = tempfile::tempdir()?;
        let cfg = Config {
            fps: 30,
            resolution: 720,
            bitrate_mbps: 10,
            audio_enabled: true,
            mic_enabled: false,
            output_dir: dir.path().display().to_string(),
            ..Config::default()
        };
        let started = Instant::now();
        let mut last = 0;
        let path = recorder::record(
            cfg,
            || {},
            |wait| {
                thread::sleep(wait);
                let elapsed = started.elapsed().as_secs();
                if elapsed != last {
                    last = elapsed;
                    let mut m = PROCESS_MEMORY_COUNTERS::default();
                    m.cb = std::mem::size_of_val(&m) as u32;
                    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.cb) } != 0 {
                        println!(
                            "RECORD t={elapsed} memory_mb={:.1}",
                            m.WorkingSetSize as f64 / 1048576.0
                        );
                    }
                }
                elapsed >= 8
            },
            |_, _, _| {},
        )?;
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
        let clip = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?.join()?;
        let duration = clip.OriginalDuration()?.Duration as f64 / TICKS as f64;
        println!("RECORD duration_seconds={duration:.3}");
        assert!(duration >= 5.0);
        Ok(())
    }

    #[test]
    #[ignore = "измерение памяти с реальным захватом"]
    fn benchmark_buffer_modes() -> Result<(), Error> {
        use windows_sys::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };
        let mode = std::env::var("REWINDLY_BENCH_MODE")?;
        let (method, storage) = match mode.as_str() {
            "GPU-RAM" => (BufferMethod::Gpu, crate::config::BufferStorage::Ram),
            "CPU-RAM" => (BufferMethod::Cpu, crate::config::BufferStorage::Ram),
            "RAW-RAM" => (BufferMethod::Ram, crate::config::BufferStorage::Ram),
            "GPU-Disk" => (BufferMethod::Gpu, crate::config::BufferStorage::Disk),
            "CPU-Disk" => (BufferMethod::Cpu, crate::config::BufferStorage::Disk),
            _ => return Err("Неизвестный режим".into()),
        };
        let dir = tempfile::tempdir()?;
        let cfg = Config {
            buffer_method: method,
            buffer_storage: storage,
            fps: 30,
            resolution: 720,
            bitrate_mbps: 10,
            replay_seconds: 5,
            audio_enabled: true,
            mic_enabled: false,
            output_dir: dir.path().display().to_string(),
            ..Config::default()
        };
        let (tx, rx) = mpsc::channel();
        let (status, events) = mpsc::channel();
        let worker = thread::spawn(move || run(&cfg, &rx, status));
        let result = (|| -> Result<(), Error> {
            let ready = events.recv_timeout(Duration::from_secs(20))?;
            if !matches!(ready, Event::Notice(ref s) if s.starts_with("Буфер активен"))
            {
                return Err("Буфер не запустился".into());
            }
            for second in 0..=8 {
                let mut m = PROCESS_MEMORY_COUNTERS::default();
                m.cb = std::mem::size_of_val(&m) as u32;
                if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.cb) } == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                println!(
                    "BENCH {mode} t={second} memory_mb={:.1}",
                    m.WorkingSetSize as f64 / 1048576.0
                );
                thread::sleep(Duration::from_secs(1));
            }
            tx.send(Event::ReplayKey(Instant::now()))?;
            loop {
                match events.recv_timeout(Duration::from_secs(45))? {
                    Event::ReplaySaved(_) => break,
                    Event::Notice(s) if s.starts_with("Ошибка") || s == "Буфер пока пуст" =>
                    {
                        return Err(s.into());
                    }
                    _ => {}
                }
            }
            let path = std::fs::read_dir(dir.path())?
                .next()
                .ok_or("Нет MP4")??
                .path();
            let file =
                StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
            let duration = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
                .join()?
                .OriginalDuration()?
                .Duration;
            println!(
                "BENCH {mode} duration_seconds={:.3}",
                duration as f64 / TICKS as f64
            );
            assert!((duration - 5 * TICKS as i64).abs() < 100_000);
            Ok(())
        })();
        let _ = tx.send(Event::Eof);
        worker.join().unwrap()?;
        result
    }

    #[test]
    #[ignore = "измерение памяти требует интерактивного рабочего стола Windows"]
    fn replay_memory_with_current_profile() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let mut cfg = Config::load()?;
        cfg.replay_seconds = 30;
        cfg.output_dir = dir.path().display().to_string();
        let (tx, rx) = mpsc::channel();
        let (status, events) = mpsc::channel();
        let worker = thread::spawn(move || run(&cfg, &rx, status));
        let ready = events.recv_timeout(Duration::from_secs(10))?;
        assert!(matches!(ready,Event::Notice(ref s) if s.starts_with("Буфер активен")));
        println!("BUFFERING");
        thread::sleep(Duration::from_secs(33));
        println!("EXPORT");
        tx.send(Event::ReplayKey(Instant::now()))?;
        loop {
            match events.recv_timeout(Duration::from_secs(40))? {
                Event::ReplaySaved(_) => break,
                Event::Notice(s) if s.starts_with("Ошибка") => return Err(s.into()),
                _ => {}
            }
        }
        println!("SAVED");
        thread::sleep(Duration::from_secs(4));
        tx.send(Event::Eof)?;
        worker.join().unwrap()?;
        let path = std::fs::read_dir(dir.path())?
            .next()
            .ok_or("MP4 не найден")??
            .path();
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
        assert_eq!(
            windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
                .join()?
                .OriginalDuration()?
                .Duration,
            30 * TICKS as i64
        );
        Ok(())
    }
    #[test]
    #[ignore = "требуется интерактивный рабочий стол Windows"]
    fn replay_captures_the_desktop_across_a_segment_boundary() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let cfg = Config {
            fps: 144,
            replay_hotkey: "F24".into(),
            hotkey: "Ctrl+Shift+F23".into(),
            replay_seconds: 30,
            output_dir: dir.path().display().to_string(),
            audio_enabled: false,
            ..Config::default()
        };
        let (tx, rx) = mpsc::channel();
        let (key_tx, keys) = mpsc::channel();
        let _keys = crate::hotkeys::Listener::start(&cfg, key_tx)?;
        let recording_cfg = cfg.clone();
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, started) = mpsc::channel();
        let recording = thread::spawn(move || {
            recorder::record(
                recording_cfg,
                || {
                    let _ = ready.send(());
                },
                |wait| {
                    !matches!(
                        stopped.recv_timeout(wait),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    )
                },
                |_, _, _| {},
            )
        });
        started.recv_timeout(Duration::from_secs(10))?;
        let (status, notices) = mpsc::channel();
        let replay_cfg = cfg.clone();
        let replay = thread::spawn(move || run(&replay_cfg, &rx, status));
        let exercise = || -> Result<(), Error> {
            let ready = notices.recv_timeout(Duration::from_secs(20))?;
            assert!(matches!(ready, Event::Notice(s) if s.starts_with("Буфер активен")));
            thread::sleep(Duration::from_secs(34));
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                GetAsyncKeyState, KEYEVENTF_KEYUP, VK_CONTROL, VK_F24, VK_LWIN, VK_MENU, VK_RWIN,
                VK_SHIFT, keybd_event,
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if Instant::now() >= deadline {
                    return Err("Windows не передала глобальное нажатие F24".into());
                }
                // This desktop is shared with the user; a held modifier changes the binding.
                if [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                    .iter()
                    .all(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } >= 0)
                {
                    unsafe {
                        keybd_event(VK_F24 as u8, 0, 0, 0);
                        keybd_event(VK_F24 as u8, 0, KEYEVENTF_KEYUP, 0);
                    }
                }
                match keys.recv_timeout(Duration::from_secs(1)) {
                    Ok(key @ Event::ReplayKey(_)) => {
                        tx.send(key)?;
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err("Поток хоткеев завершён".into());
                    }
                    _ => {}
                }
            }
            loop {
                match notices.recv_timeout(Duration::from_secs(60))? {
                    Event::Notice(s) if s == "Сохранение повтора…" => continue,
                    Event::ReplaySaved(_) => return Ok(()),
                    Event::Notice(s) => return Err(s.into()),
                    _ => continue,
                }
            }
        };
        let result = exercise();
        let _ = tx.send(Event::Eof);
        drop(stop);
        replay.join().unwrap()?;
        let regular = recording.join().unwrap()?;
        result?;
        assert!(Path::new(&regular).is_file());
        let path = std::fs::read_dir(dir.path())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("Replay ")
            })
            .ok_or("MP4 не найден")?;
        let file = windows::Storage::StorageFile::GetFileFromPathAsync(
            &windows::core::HSTRING::from(path.as_os_str()),
        )?
        .join()?;
        let profile =
            windows::Media::MediaProperties::MediaEncodingProfile::CreateFromFileAsync(&file)?
                .join()?;
        let duration = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
            .join()?
            .OriginalDuration()?
            .Duration;
        assert_eq!(duration, 30 * TICKS as i64);
        assert!(profile.Audio().is_err());
        let video = profile.Video()?;
        assert_eq!(video.Height()?, cfg.resolution);
        let rate = video.FrameRate()?;
        let fps = f64::from(rate.Numerator()?) / f64::from(rate.Denominator()?);
        assert!((fps - f64::from(cfg.fps)).abs() < 0.5, "fps {fps}");
        Ok(())
    }
}
