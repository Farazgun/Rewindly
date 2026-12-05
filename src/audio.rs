use crate::{Error, com::Apartment, config::Config};
use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender},
    time::Duration,
};
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::*,
        System::{
            Com::{
                StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
                *,
            },
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        },
    },
    core::{HSTRING, PWSTR},
};

pub mod apps;
const RATE: i64 = 48_000;
const TICKS: i64 = 10_000_000;
const CHANNELS: usize = 2;
const BLOCK: usize = 960; // 20 ms of stereo PCM

const DEVICE_BUFFER_TICKS: i64 = TICKS / 4;
const MIX_DELAY: i64 = RATE * 150 / 1000;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

fn take_string(value: PWSTR) -> Result<String, Error> {
    unsafe {
        let result = value.to_string();
        CoTaskMemFree(Some(value.0.cast()));
        Ok(result?)
    }
}

pub fn microphones() -> Result<Vec<(String, String)>, Error> {
    let _com = Apartment::init()?;
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut result = Vec::new();
        for index in 0..list.GetCount()? {
            let device = list.Item(index)?;
            let id = take_string(device.GetId()?)?;
            let props = device.OpenPropertyStore(STGM_READ)?;
            let mut prop = props.GetValue(&PKEY_Device_FriendlyName)?;
            let label = PropVariantToStringAlloc(&prop);
            PropVariantClear(&mut prop)?;
            result.push((id, take_string(label?)?));
        }
        Ok(result)
    }
}

struct Source {
    packets: IAudioCaptureClient,
    client: IAudioClient,
    gain: f32,
    next_frame: Option<i64>,
}
impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

impl Source {
    fn open(device: IMMDevice, loopback: bool, gain: f32) -> Result<Self, Error> {
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            Self::from_client(client, loopback, gain)
        }
    }
    fn from_client(client: IAudioClient, loopback: bool, gain: f32) -> Result<Self, Error> {
        unsafe {
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: RATE as u32 * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags =
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags
                    | if loopback {
                        AUDCLNT_STREAMFLAGS_LOOPBACK
                    } else {
                        0
                    },
                DEVICE_BUFFER_TICKS,
                0,
                &format,
                None,
            )?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Self {
                packets,
                client,
                gain,
                next_frame: None,
            })
        }
    }

    fn collect(&mut self, mix: &mut Mixer, origin: i64, now: i64) -> Result<(), Error> {
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags, mut tick) = (std::ptr::null_mut(), 0, 0, 0);
                self.packets
                    .GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut tick))?;
                let valid = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0;
                let measured = if valid {
                    (tick as i64 - origin) * RATE / TICKS
                } else {
                    self.next_frame.unwrap_or(now - i64::from(count))
                };
                let discontinuity = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                let (start, frames) =
                    packet_position(self.next_frame, measured, count, discontinuity);
                self.next_frame = Some(start + frames as i64);
                if !data.is_null()
                    && flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0
                    && start <= now + MIX_DELAY
                {
                    let samples =
                        std::slice::from_raw_parts(data.cast::<f32>(), count as usize * CHANNELS);
                    mix.add(start, samples, frames, self.gain);
                }
                self.packets.ReleaseBuffer(count)?;
            }
        }
        Ok(())
    }
}

// Each device has its own clock. Keep consecutive packets adjacent despite QPC jitter.
// Correct sustained drift by stretching/shrinking at most one frame per packet.
fn packet_position(
    next: Option<i64>,
    measured: i64,
    frames: u32,
    discontinuity: bool,
) -> (i64, usize) {
    let n = frames as usize;
    let Some(next) = next else {
        return (measured, n);
    };
    let drift = measured - next;
    if discontinuity || drift.abs() > RATE / 20 {
        return (measured, n);
    }
    let adjust = if drift.abs() > RATE / 1000 && n > 1 {
        drift.signum()
    } else {
        0
    };
    (next, (i64::from(frames) + adjust) as usize)
}

#[derive(Default)]
struct Mixer {
    written: i64,
    pending: VecDeque<f32>,
}
impl Mixer {
    fn add(&mut self, start: i64, samples: &[f32], frames: usize, gain: f32) {
        let skip = (self.written - start).max(0) as usize;
        if skip >= frames || gain == 0.0 {
            return;
        }
        let offset = (start - self.written).max(0) as usize * CHANNELS;
        let needed = offset + (frames - skip) * CHANNELS;
        if needed > self.pending.len() {
            self.pending.resize(needed, 0.0);
        }
        let dst = self.pending.iter_mut().skip(offset);
        let input_frames = samples.len() / CHANNELS;
        if frames == input_frames {
            for (slot, sample) in dst.zip(&samples[skip * CHANNELS..]) {
                *slot += sample * gain;
            }
        } else {
            let mut dst = dst;
            for frame in skip..frames {
                let pos = frame as f64 * (input_frames - 1) as f64 / (frames - 1).max(1) as f64;
                let lo = pos as usize;
                let hi = (lo + 1).min(input_frames - 1);
                for ch in 0..CHANNELS {
                    let a = samples[lo * CHANNELS + ch];
                    let b = samples[hi * CHANNELS + ch];
                    *dst.next().unwrap() += (a + (b - a) * pos.fract() as f32) * gain;
                }
            }
        }
    }
    fn flush(
        &mut self,
        end: i64,
        mut send: impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut bytes = [0; BLOCK * CHANNELS * 2];
        while self.written < end {
            let frames = (end - self.written).min(BLOCK as i64) as usize;
            let pcm = &mut bytes[..frames * CHANNELS * 2];
            for sample in pcm.as_chunks_mut::<2>().0 {
                let x = self.pending.pop_front().unwrap_or(0.0);
                // Unity slope below the knee; approach full scale smoothly above it.
                let excess = (x.abs() - 0.8).max(0.0);
                let limited = if excess > 0.0 {
                    x.signum() * (0.8 + 0.18 * excess / (0.18 + excess))
                } else {
                    x
                };
                let value = (limited * 32767.0).round() as i16;
                sample.copy_from_slice(&value.to_le_bytes());
            }
            send(pcm)?;
            self.written += frames as i64;
        }
        Ok(())
    }
}

// COM devices and all sample processing live on the audio thread.
pub fn run(
    cfg: &Config,
    ready: SyncSender<()>,
    stop: Receiver<()>,
    origin: impl Fn() -> Option<i64>,
    mut send: impl FnMut(&[u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    let _com = Apartment::init()?;
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let mut sources = Vec::new();
    if cfg.mic_enabled {
        let id = HSTRING::from(cfg.mic_device_id.as_deref().ok_or("Выберите микрофон")?);
        let device = unsafe { devices.GetDevice(&id) }
            .map_err(|e| format!("Выбранный микрофон недоступен: {e}"))?;
        sources.push(Source::open(device, false, cfg.mic_volume)?);
    }
    let divisor = (u8::from(cfg.audio_enabled && cfg.system_volume > 0.)
        + u8::from(cfg.mic_enabled && cfg.mic_volume > 0.))
    .max(1) as f32;
    for source in &mut sources {
        source.gain /= divisor;
    }
    let mut system = apps::SystemMix::default();
    if cfg.audio_enabled {
        system.refresh(&devices, cfg, divisor)?;
    }
    let mut refreshed = std::time::Instant::now();
    let mut freq = 0;
    unsafe { QueryPerformanceFrequency(&mut freq)? };
    ready.send(())?;
    let mut mix = Mixer::default();
    let mut first = None;
    loop {
        let done = !matches!(
            stop.recv_timeout(Duration::from_millis(15)),
            Err(RecvTimeoutError::Timeout)
        );
        if let Some(zero) = first.or_else(&origin) {
            first = Some(zero);
            let mut ticks = 0;
            unsafe { QueryPerformanceCounter(&mut ticks)? };
            let now = ((i128::from(ticks) * i128::from(TICKS) / i128::from(freq)) as i64 - zero)
                * RATE
                / TICKS;
            if cfg.audio_enabled {
                if refreshed.elapsed() >= Duration::from_secs(1) {
                    system.refresh(&devices, cfg, divisor)?;
                    refreshed = std::time::Instant::now();
                }
                system.collect(&mut mix, zero, now)?;
            }
            let mut index = 0;
            while index < sources.len() {
                match sources[index].collect(&mut mix, zero, now) {
                    Ok(()) => index += 1,
                    Err(error)
                        if error
                            .downcast_ref::<windows::core::Error>()
                            .is_some_and(|e| e.code() == AUDCLNT_E_DEVICE_INVALIDATED) =>
                    {
                        log::warn!("Аудиоустройство отключено. Запись продолжается.");
                        sources.remove(index);
                    }
                    Err(error) => return Err(error),
                }
            }
            // Allow both endpoints one buffer period to deliver their packets.
            let end = if done {
                now
            } else {
                (now - MIX_DELAY).max(0) / BLOCK as i64 * BLOCK as i64
            };
            mix.flush(end, &mut send)?;
        }
        if done {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_at_the_correct_offsets_and_soft_limits_peaks() {
        let mut mix = Mixer::default();
        mix.add(1, &[0.125, -0.125, 0.95, -0.95], 2, 2.0);
        mix.add(0, &[0.25, -0.25, 0.25, -0.25], 2, 0.5);
        let mut actual = Vec::new();
        mix.flush(4, |bytes| {
            actual.extend(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| i16::from_le_bytes([p[0], p[1]])),
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(&actual[..4], &[4096, -4096, 12288, -12288]);
        assert!((26214..32113).contains(&actual[4]));
        assert_eq!(actual[5], -actual[4]);
        assert_eq!(&actual[6..], &[0, 0]);
    }
    #[test]
    fn jitter_does_not_insert_silence_or_duplicate_frames() {
        let mut next = Some(0);
        for measured in [-2, 483, 959, 1442] {
            let (start, len) = packet_position(next, measured, 480, false);
            assert_eq!(Some(start), next);
            assert_eq!(len, 480);
            next = Some(start + len as i64);
        }
        assert_eq!(packet_position(next, 2000, 480, false), (1920, 481));
        assert_eq!(packet_position(next, 4000, 480, true), (4000, 480));
    }
}

pub fn separate_tracks(
    cfg: &Config,
    directory: &std::path::Path,
    stop: Receiver<()>,
    origin: impl Fn() -> Option<i64>,
) -> Result<Vec<(String, std::path::PathBuf)>, Error> {
    let _com = Apartment::init()?;
    if !apps::can_exclude_feedback() {
        return Err("Separate tracks require Windows build 20348 or newer".into());
    }
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    struct Track {
        source: Source,
        mixer: Mixer,
        writer: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
        path: std::path::PathBuf,
        name: String,
        audible: bool,
    }
    let mut tracks = std::collections::BTreeMap::<u32, Track>::new();
    if cfg.mic_enabled {
        let id = HSTRING::from(cfg.mic_device_id.as_deref().ok_or("Choose a microphone")?);
        let device = unsafe { devices.GetDevice(&id)? };
        let source = Source::open(device, false, cfg.mic_volume)?;
        let path = directory.join("microphone.wav");
        let writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        tracks.insert(
            0,
            Track {
                source,
                mixer: Mixer::default(),
                writer,
                path,
                name: "Microphone".into(),
                audible: false,
            },
        );
    }
    let mut refreshed = std::time::Instant::now() - Duration::from_secs(2);
    let mut freq = 0;
    unsafe { QueryPerformanceFrequency(&mut freq)? };
    loop {
        let done = !matches!(
            stop.recv_timeout(Duration::from_millis(15)),
            Err(RecvTimeoutError::Timeout)
        );
        if cfg.audio_enabled && refreshed.elapsed() >= Duration::from_secs(1) {
            for (pid, name, gain) in apps::split_targets(cfg, &devices)? {
                if let Some(track) = tracks.get_mut(&pid) {
                    track.source.gain = gain;
                    continue;
                }
                let client = wasapi::AudioClient::new_application_loopback_client(pid, true)?;
                let source = Source::from_client(client.as_iaudioclient().clone(), true, gain)?;
                let path = directory.join(format!("{pid}.wav"));
                let writer = hound::WavWriter::create(
                    &path,
                    hound::WavSpec {
                        channels: 2,
                        sample_rate: 48000,
                        bits_per_sample: 16,
                        sample_format: hound::SampleFormat::Int,
                    },
                )?;
                tracks.insert(
                    pid,
                    Track {
                        source,
                        mixer: Mixer::default(),
                        writer,
                        path,
                        name,
                        audible: false,
                    },
                );
            }
            refreshed = std::time::Instant::now();
        }
        if let Some(zero) = origin() {
            let mut ticks = 0;
            unsafe { QueryPerformanceCounter(&mut ticks)? };
            let now = ((i128::from(ticks) * i128::from(TICKS) / i128::from(freq)) as i64 - zero)
                * RATE
                / TICKS;
            let end = if done {
                now
            } else {
                (now - MIX_DELAY).max(0) / BLOCK as i64 * BLOCK as i64
            };
            for track in tracks.values_mut() {
                // Pad late-starting tracks before collecting, so their initial timestamp cannot allocate a recording-sized mixer buffer.
                if track.mixer.written == 0 && end > 0 {
                    track.mixer.flush(end, |pcm| {
                        for sample in pcm.as_chunks::<2>().0 {
                            track.writer.write_sample(i16::from_le_bytes(*sample))?;
                        }
                        Ok(())
                    })?;
                }
                if let Err(e) = track.source.collect(&mut track.mixer, zero, now)
                    && track.source.gain != 0.
                {
                    log::warn!("Process audio: {e}");
                    track.source.gain = 0.;
                }
                track.mixer.flush(end, |pcm| {
                    for p in pcm.as_chunks::<2>().0 {
                        let sample = i16::from_le_bytes(*p);
                        track.audible |= sample != 0;
                        track.writer.write_sample(sample)?;
                    }
                    Ok(())
                })?;
            }
        }
        if done {
            break;
        }
    }
    let mut result = Vec::new();
    for (_, track) in tracks {
        track.writer.finalize()?;
        if track.audible {
            result.push((track.name, track.path));
        }
    }
    Ok(result)
}
