use super::{Clip, PCM_FRAME, PCM_RATE, Segment, TICKS};
use crate::{Error, config::Config, recorder};
use std::path::Path;
use windows::{
    Media::MediaProperties::AudioEncodingProperties,
    Win32::Media::MediaFoundation::*,
    core::{HSTRING, Interface, PCWSTR},
};

// Balance Media Foundation startup on the export thread, including early returns.
struct MediaFoundation;
impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

fn finalized_stream(
    segment: &Segment,
) -> Result<windows::Storage::Streams::IRandomAccessStream, Error> {
    if let Some(done) = &segment.finalized {
        let result = done
            .1
            .wait_while(done.0.lock().unwrap(), |r| r.is_none())
            .unwrap();
        result.as_ref().unwrap().clone()?;
    }
    let stream = segment.stream.resolve()?.CloneStream()?;
    stream.Seek(0)?;
    Ok(stream)
}

fn reader(segment: &Segment) -> Result<IMFSourceReader, Error> {
    let stream = finalized_stream(segment)?;
    unsafe {
        Ok(MFCreateSourceReaderFromByteStream(
            &MFCreateMFByteStreamOnStreamEx(&stream)?,
            None,
        )?)
    }
}

// A cut inside a GOP needs a fresh independently decodable first frame.
fn trim_first_segment(segment: &mut Segment, start: u64, cfg: &Config) -> Result<(), Error> {
    use windows::{
        Foundation::TimeSpan,
        Media::{MediaProperties::MediaEncodingProfile, Transcoding::MediaTranscoder},
        Storage::Streams::InMemoryRandomAccessStream,
    };
    let source = finalized_stream(segment)?;
    let profile = MediaEncodingProfile::CreateFromStreamAsync(&source)?
        .join()
        .map_err(|e| format!("Профиль первого сегмента: {e}"))?;
    let video = profile.Video()?;
    profile.SetVideo(
        &recorder::video_settings(cfg, (video.Width()?, video.Height()?))
            .build()?
            .0,
    )?;
    source.Seek(0)?;
    let output = InMemoryRandomAccessStream::new()?;
    let transcoder = MediaTranscoder::new()?;
    transcoder.SetAlwaysReencode(true)?;
    transcoder
        .SetHardwareAccelerationEnabled(cfg.buffer_method == crate::config::BufferMethod::Gpu)?;
    transcoder.SetTrimStartTime(TimeSpan {
        Duration: (start - segment.start) as i64,
    })?;
    let prepared = transcoder
        .PrepareStreamTranscodeAsync(&source, &output, &profile)
        .map_err(|e| format!("Запуск обрезки: {e}"))?
        .join()
        .map_err(|e| format!("Подготовка обрезки: {e}"))?;
    if !prepared.CanTranscode()? {
        return Err(format!(
            "Не удалось подготовить первый сегмент: {:?}",
            prepared.FailureReason()?
        )
        .into());
    }
    prepared
        .TranscodeAsync()?
        .join()
        .map_err(|e| format!("Обрезка первого сегмента: {e}"))?;
    segment.start = start;
    segment.stream = windows::core::AgileReference::new(&output.cast()?)?;
    segment._file = None;
    segment.finalized = None;
    Ok(())
}

pub(super) fn write(cfg: &Config, mut clip: Clip, path: &Path) -> Result<(), Error> {
    let _apartment = crate::com::Apartment::init()?;
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
    }
    let _runtime = MediaFoundation;
    let requested_duration = clip
        .end
        .checked_sub(clip.start)
        .ok_or("Неверный интервал повтора")?;
    if requested_duration == 0 || requested_duration > u64::from(cfg.replay_seconds) * TICKS {
        return Err("Неверная длительность повтора".into());
    }
    let first = clip.segments.first().ok_or("Пустой буфер")?;
    if clip.start < first.start {
        return Err("Начало повтора отсутствует".into());
    }
    let mut edit_start = 0;
    if cfg.direct_nvenc
        && cfg.buffer_method == crate::config::BufferMethod::Gpu
        && clip.start > first.start
    {
        // Keep NVENC's original SPS/PPS and reference pictures. MP4 hides decode preroll.
        edit_start = clip.start - first.start;
        if !clip.audio.is_empty() {
            let prefix = (edit_start * PCM_RATE / TICKS) as usize * PCM_FRAME;
            let mut audio = vec![0; prefix];
            audio.append(&mut clip.audio);
            clip.audio = audio;
        }
        clip.start = first.start;
    } else if clip.start > first.start {
        if clip.segments.len() > 1 && first.end.saturating_sub(clip.start) < super::pts(1, cfg.fps)
        {
            // A sub-frame tail has no complete picture for the transcoder to return.
            clip.segments.remove(0);
        } else {
            trim_first_segment(&mut clip.segments[0], clip.start, cfg)?;
        }
    }
    let duration = clip.end - clip.start;
    let index = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    unsafe {
        let url = HSTRING::from(path.as_os_str());
        // Keep the sink's backpressure when the destination drive is slower than the reader.
        let writer = MFCreateSinkWriterFromURL(PCWSTR(url.as_ptr()), None, None)?;
        let mut segments = clip.segments.into_iter().peekable();
        let first_reader = reader(segments.peek().unwrap())?;
        let native = first_reader.GetNativeMediaType(index, 0)?;
        let video = writer.AddStream(&native)?;
        writer.SetInputMediaType(video, &native, None)?;
        let audio = if clip.audio.is_empty() {
            None
        } else {
            let target = recorder::audio_settings(cfg).build()?.0;
            let id = writer.AddStream(&MFCreateMediaTypeFromProperties(&target)?)?;
            let pcm = AudioEncodingProperties::CreatePcm(PCM_RATE as u32, 2, 16)?;
            writer.SetInputMediaType(id, &MFCreateMediaTypeFromProperties(&pcm)?, None)?;
            Some(id)
        };
        writer.BeginWriting()?;
        let mut audio_pos = 0;
        let started = std::time::Instant::now();
        let mut next_batch = 0;
        let mut initial = Some(first_reader);
        let mut packet_index = 0;
        let mut pending_video = None;
        for seg in segments {
            let input = match initial.take() {
                Some(r) => r,
                None => reader(&seg)?,
            };
            let media = input.GetNativeMediaType(index, 0)?;
            input.SetCurrentMediaType(index, None, &media)?;
            let offset = (seg.start - clip.start) as i64;
            let mut first_packet = true;
            let mut origin = 0;
            while let Some((time, sample)) = read_frame(&input, index)? {
                if first_packet {
                    if sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 0 {
                        return Err("Сегмент повтора начинается без ключевого кадра".into());
                    }
                    origin = time;
                    first_packet = false;
                }
                let span = sample.GetSampleDuration()?;
                if time < 0 || span <= 0 || sample.GetTotalLength()? == 0 {
                    return Err("Некорректный пакет видео в повторе".into());
                }
                let slot = ((time - origin) * i64::from(cfg.fps) + TICKS as i64 / 2) / TICKS as i64;
                let presentation = offset + super::pts(slot.max(0) as u64, cfg.fps) as i64;
                let limit = (seg.end.min(clip.end) - clip.start) as i64;
                if presentation >= limit {
                    continue;
                }
                sample.SetSampleTime(presentation + origin)?;
                sample.SetSampleDuration(span.min(limit - presentation))?;
                // DTS follows packet order. B-frame PTS can go backwards within a GOP.
                // Independent chunk clocks must never give two packets the same DTS.
                sample.SetUINT64(
                    &MFSampleExtension_DecodeTimestamp,
                    super::pts(packet_index, cfg.fps),
                )?;
                packet_index += 1;
                if let Some(previous) = pending_video.replace(sample) {
                    writer.WriteSample(video, &previous)?;
                }
                // Pace packet bursts so export leaves CPU time for the game and capture.
                if presentation >= next_batch {
                    let deadline = std::time::Duration::from_nanos(presentation as u64 * 100 / 12);
                    if let Some(wait) = deadline.checked_sub(started.elapsed()) {
                        std::thread::sleep(wait);
                    }
                    next_batch = presentation + TICKS as i64 / 5;
                }
                if let Some(audio) = audio {
                    let until = (presentation as u64) * PCM_RATE / TICKS;
                    let limit = (until as usize).min(clip.audio.len() / PCM_FRAME);
                    if limit.saturating_sub(audio_pos) >= 4096 {
                        submit_audio(
                            &writer,
                            audio,
                            &clip.audio[audio_pos * PCM_FRAME..limit * PCM_FRAME],
                            audio_pos,
                            limit,
                        )?;
                        audio_pos = limit;
                    }
                }
            }
            if first_packet {
                return Err("Пустой сегмент повтора".into());
            }
        }
        let last = pending_video.ok_or("Нет кадров в интервале повтора")?;
        let last_dts = last.GetUINT64(&MFSampleExtension_DecodeTimestamp)?;
        // The hotkey can fall between frames. Close the final time-to-sample entry
        // at the requested instant, even for a video-only file.
        last.SetSampleDuration(duration.saturating_sub(last_dts).max(1) as i64)?;
        writer.WriteSample(video, &last)?;
        if let Some(audio) = audio {
            let limit = clip.audio.len() / PCM_FRAME;
            if limit > audio_pos {
                submit_audio(
                    &writer,
                    audio,
                    &clip.audio[audio_pos * PCM_FRAME..],
                    audio_pos,
                    limit,
                )?;
            }
        }
        writer.Finalize()?;
    }
    super::timeline::trim_window(path, requested_duration, edit_start)?;
    Ok(())
}

unsafe fn read_frame(
    reader: &IMFSourceReader,
    index: u32,
) -> Result<Option<(i64, IMFSample)>, Error> {
    loop {
        let (mut flags, mut time, mut sample) = (0, 0, None);
        unsafe {
            reader.ReadSample(
                index,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )?;
        }
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err("Ошибка чтения кадров повтора".into());
        }
        if let Some(frame) = sample {
            return Ok(Some((time, frame)));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
    }
}

unsafe fn submit_audio(
    writer: &IMFSinkWriter,
    stream: u32,
    bytes: &[u8],
    first: usize,
    last: usize,
) -> windows::core::Result<()> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        let start = first as u64 * TICKS / PCM_RATE;
        sample.SetSampleTime(start as i64)?;
        sample.SetSampleDuration((last as u64 * TICKS / PCM_RATE - start) as i64)?;
        writer.WriteSample(stream, &sample)
    }
}
