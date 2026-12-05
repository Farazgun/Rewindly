use super::*;

#[derive(Clone)]
pub(super) struct RawFrame {
    time: u64,
    size: (u32, u32),
    pixels: Arc<[u8]>,
}

// Media Foundation reads packed RGB from the bottom row first; capture textures are top-down.
fn packed_bgra(data: &[u8], pitch: usize, width: u32, height: u32) -> Arc<[u8]> {
    let row = width as usize * 4;
    let mut packed = Vec::with_capacity(row * height as usize);
    for line in data.chunks_exact(pitch).take(height as usize).rev() {
        packed.extend_from_slice(&line[..row]);
    }
    packed.into()
}

#[derive(Default)]
pub(super) struct History(VecDeque<RawFrame>);
impl History {
    pub fn first(&self) -> Option<u64> {
        self.0.front().map(|f| f.time)
    }
    pub fn push(&mut self, time: u64, frame: &mut Frame, seconds: u32) -> Result<(), Error> {
        let size = (frame.width(), frame.height());
        // A raw replay can exceed physical memory before its configured window fills.
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut mem = MEMORYSTATUSEX::default();
        mem.dwLength = std::mem::size_of_val(&mem) as _;
        let need = u64::from(size.0) * u64::from(size.1) * 4;
        if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0
            && mem.ullAvailPhys < 256 * 1024 * 1024 + need * 3
        {
            return Err(
                "Для RAM-буфера недостаточно памяти. Уменьшите длительность или выберите GPU/CPU."
                    .into(),
            );
        }
        let mut buffer = frame.buffer()?;
        let pitch = buffer.row_pitch() as usize;
        let cutoff = time.saturating_sub(u64::from(seconds) * TICKS);
        while self.0.get(1).is_some_and(|f| f.time <= cutoff) {
            self.0.pop_front();
        }
        self.0.push_back(RawFrame {
            time,
            size,
            pixels: packed_bgra(buffer.as_raw_buffer(), pitch, size.0, size.1),
        });
        Ok(())
    }
    pub fn clip(&self, start: u64, end: u64) -> Vec<RawFrame> {
        let first = self
            .0
            .partition_point(|f| f.time <= start)
            .saturating_sub(1);
        self.0
            .iter()
            .skip(first)
            .take_while(|f| f.time < end)
            .cloned()
            .collect()
    }
    pub fn saved(&mut self, end: u64) {
        // Keep a still desktop available after saving until the next capture callback.
        while self.0.get(1).is_some_and(|f| f.time <= end) {
            self.0.pop_front();
        }
        if let Some(f) = self.0.front_mut() {
            f.time = f.time.max(end);
        }
    }
}
pub(super) fn encode(cfg: &Config, clip: Clip, path: &Path) -> Result<(), Error> {
    let _com = crate::com::Apartment::init()?;
    let frames = clip.raw;
    let mut encoder = VideoEncoder::new(
        recorder::video_settings(cfg, frames[0].size),
        AudioSettingsBuilder::default().disabled(clip.audio.is_empty()),
        ContainerSettingsBuilder::default(),
        path,
    )?;
    let mut audio_frame = 0;
    let duration = clip.end - clip.start;
    let mut index = 0;
    let mut slot = 0;
    while pts(slot, cfg.fps) < duration {
        let t = pts(slot, cfg.fps);
        while index + 1 < frames.len() && frames[index + 1].time <= clip.start + t {
            index += 1;
        }
        slot += 1;
        let end = pts(slot, cfg.fps).min(duration);
        encoder.send_timed_buffer(frames[index].pixels.clone(), t as i64, end as i64)?;
        let limit = ((end * PCM_RATE / TICKS) as usize).min(clip.audio.len() / PCM_FRAME);
        if limit > audio_frame {
            encoder
                .send_audio_buffer(&clip.audio[audio_frame * PCM_FRAME..limit * PCM_FRAME], 0)?;
            audio_frame = limit;
        }
    }
    encoder.finish()?;
    timeline::trim(path, duration)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        Graphics::Imaging::*,
        Media::Editing::{MediaClip, MediaComposition, VideoFramePrecision},
        Storage::StorageFile,
        core::HSTRING,
    };
    #[test]
    fn ram_export_preserves_top_and_bottom() -> Result<(), Error> {
        let _com = crate::com::Apartment::init()?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("raw.mp4");
        let cfg = Config {
            fps: 8,
            resolution: 360,
            audio_enabled: false,
            ..Config::default()
        };
        let mut pixels = Vec::new();
        for y in 0..180 {
            for _ in 0..320 {
                pixels.extend_from_slice(if y < 90 {
                    &[0, 0, 240, 255]
                } else {
                    &[240, 0, 0, 255]
                });
            }
        }
        encode(
            &cfg,
            Clip {
                raw: vec![RawFrame {
                    time: 0,
                    size: (320, 180),
                    pixels: packed_bgra(&pixels, 320 * 4, 320, 180),
                }],
                audio: vec![],
                segments: vec![],
                start: 0,
                end: TICKS,
            },
            &path,
        )?;
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
        let composition = MediaComposition::new()?;
        composition
            .Clips()?
            .Append(&MediaClip::CreateFromFileAsync(&file)?.join()?)?;
        let image = composition
            .GetThumbnailAsync(
                windows::Foundation::TimeSpan {
                    Duration: TICKS as i64 / 2,
                },
                64,
                36,
                VideoFramePrecision::NearestFrame,
            )?
            .join()?;
        let data = BitmapDecoder::CreateAsync(&image)?
            .join()?
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Ignore,
                &BitmapTransform::new()?,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )?
            .join()?
            .DetachPixelData()?;
        for (y, red) in [(4, true), (30, false)] {
            let i = (64 * y + 16) * 4;
            assert_eq!(data[i + 2] > data[i], red, "RAM frame at row {y}");
        }
        Ok(())
    }
}
