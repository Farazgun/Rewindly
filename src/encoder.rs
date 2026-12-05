use crate::{Error, config::Config, nvenc, recorder};
use std::{path::Path, sync::Arc};
use windows::{Storage::Streams::IRandomAccessStream, core::Interface};
use windows_capture::{
    encoder::{AudioSettingsBuilder, ContainerSettingsBuilder, VideoEncoder, VideoSnapshot},
    frame::Frame,
};

enum Destination {
    File(std::path::PathBuf),
    Stream(windows::core::AgileReference<IRandomAccessStream>),
}
type SegmentFinalizer = Box<dyn FnOnce() -> Result<(), Error> + Send>;

pub enum Snapshot {
    Foundation(VideoSnapshot),
    Nvidia(windows::Win32::Graphics::Direct3D11::ID3D11Texture2D),
}
impl Snapshot {
    pub fn track_queue(&mut self, token: &Arc<()>) {
        if let Self::Foundation(s) = self {
            s.track_queue(token);
        }
    }
}

pub struct Encoder {
    cfg: Config,
    source: (u32, u32),
    audio: bool,
    destination: Destination,
    foundation: Option<VideoEncoder>,
    nvidia: Option<nvenc::Encoder>,
}

impl Encoder {
    pub fn file(cfg: &Config, source: (u32, u32), path: &Path) -> Result<Self, Error> {
        Self::new(
            cfg,
            source,
            cfg.audio_enabled || cfg.mic_enabled,
            Destination::File(path.into()),
        )
    }
    pub fn stream(
        cfg: &Config,
        source: (u32, u32),
        stream: &IRandomAccessStream,
    ) -> Result<Self, Error> {
        Self::new(
            cfg,
            source,
            false,
            Destination::Stream(windows::core::AgileReference::new(stream)?),
        )
    }
    fn new(
        cfg: &Config,
        source: (u32, u32),
        audio: bool,
        destination: Destination,
    ) -> Result<Self, Error> {
        let mut encoder = Self {
            cfg: cfg.clone(),
            source,
            audio,
            destination,
            foundation: None,
            nvidia: None,
        };
        if !cfg.direct_nvenc || cfg.encoder == crate::config::Encoder::Cpu {
            encoder.start_foundation()?;
        }
        Ok(encoder)
    }
    fn start_foundation(&mut self) -> Result<(), Error> {
        let video = recorder::video_settings(&self.cfg, self.source);
        let audio = AudioSettingsBuilder::default().disabled(!self.audio);
        self.foundation = Some(match &self.destination {
            Destination::File(path) => {
                VideoEncoder::new(video, audio, ContainerSettingsBuilder::default(), path)?
            }
            Destination::Stream(stream) => VideoEncoder::new_from_stream(
                video,
                audio,
                ContainerSettingsBuilder::default(),
                stream.resolve()?.cast()?,
            )?,
        });
        Ok(())
    }
    pub fn snapshot(&mut self, frame: &Frame) -> Result<Snapshot, Error> {
        if self.foundation.is_none() && self.nvidia.is_none() {
            let result = self.start_nvidia(frame.as_raw_texture());
            match result {
                Ok(encoder) => self.nvidia = Some(encoder),
                Err(error) => {
                    log::warn!("Прямой NVENC: {error}; используется Media Foundation");
                    self.start_foundation()?;
                }
            }
        }
        match &mut self.foundation {
            Some(encoder) => Ok(Snapshot::Foundation(encoder.snapshot(frame)?)),
            None => Ok(Snapshot::Nvidia(nvenc::snapshot(frame)?)),
        }
    }
    pub fn send_snapshot(&mut self, image: &Snapshot, start: i64, end: i64) -> Result<(), Error> {
        if self.nvidia.is_none() && self.foundation.is_none() {
            if let Snapshot::Nvidia(texture) = image {
                self.nvidia = Some(self.start_nvidia(texture)?);
            } else {
                self.start_foundation()?;
            }
        }
        match image {
            Snapshot::Foundation(image) => self
                .foundation
                .as_mut()
                .ok_or("Другой энкодер снимка")?
                .send_snapshot(image, start, end)?,
            Snapshot::Nvidia(image) => self
                .nvidia
                .as_mut()
                .ok_or("NVENC не инициализирован")?
                .send(image, start, end)?,
        }
        Ok(())
    }
    fn start_nvidia(
        &self,
        texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    ) -> Result<nvenc::Encoder, Error> {
        let mut encoder = nvenc::Encoder::new(&self.cfg, texture, self.audio)?;
        match &self.destination {
            Destination::File(path) => encoder.open_file(path)?,
            Destination::Stream(stream) => encoder.open_stream(&stream.resolve()?)?,
        }
        Ok(encoder)
    }
    pub fn send_audio_buffer(&mut self, bytes: &[u8], timestamp: i64) -> Result<(), Error> {
        if let Some(encoder) = &mut self.foundation {
            encoder.send_audio_buffer(bytes, timestamp)?;
        } else if let Some(encoder) = &mut self.nvidia {
            encoder.audio(bytes)?;
        } else {
            return Err("Видео ещё не инициализировано".into());
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<(), Error> {
        if let Some(encoder) = self.foundation.take() {
            encoder.finish()?;
        }
        if let Some(mut encoder) = self.nvidia.take() {
            encoder.finish()?;
        }
        Ok(())
    }
    pub fn end_segment(mut self) -> Result<(Option<Self>, SegmentFinalizer), Error> {
        if let Some(encoder) = &mut self.nvidia {
            let writer = encoder.detach_segment()?;
            // Both capture and finalization use the MTA; ownership transfers without concurrent calls.
            let writer = windows_capture::d3d11::SendDirectX::new(writer);
            Ok((Some(self), Box::new(move || finalize_segment(writer))))
        } else {
            Ok((None, Box::new(move || self.finish())))
        }
    }
    pub fn next_stream(&mut self, stream: &IRandomAccessStream) -> Result<(), Error> {
        self.destination = Destination::Stream(windows::core::AgileReference::new(stream)?);
        self.nvidia
            .as_mut()
            .ok_or("Нет сессии NVENC")?
            .open_stream(stream)
    }
}

fn finalize_segment(
    writer: windows_capture::d3d11::SendDirectX<
        windows::Win32::Media::MediaFoundation::IMFSinkWriter,
    >,
) -> Result<(), Error> {
    let _com = crate::com::Apartment::init()?;
    unsafe {
        writer.0.Finalize()?;
    }
    Ok(())
}
