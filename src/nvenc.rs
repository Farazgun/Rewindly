//! NVENC D3D11 input. Only compressed packets cross into system memory.
use crate::{
    Error,
    config::{Codec, Config},
    recorder,
};
use mini_nvcodec::{API_VERSION_LADDER, NvencApiVersion, guids::*, loader::NvencApi, nvenc_sys::*};
use std::{
    ffi::{CStr, c_void},
    mem::{ManuallyDrop, zeroed},
    path::Path,
    ptr,
};
use windows::{
    Storage::Streams::IRandomAccessStream,
    Win32::{
        Foundation::RECT,
        Graphics::{Direct3D11::*, Dxgi::Common::*},
        Media::MediaFoundation::*,
    },
    core::{HSTRING, Interface, PCWSTR},
};
use windows_capture::frame::Frame;

#[cfg(test)]
pub static ENCODED_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn available(cfg: &Config) -> bool {
    let probe = || -> Result<(), Error> {
        let _com = crate::com::Apartment::init()?;
        let (device, _) = windows_capture::d3d11::create_d3d_device()?;
        let mut texture = None;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 64,
            Height: 64,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            ..Default::default()
        };
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        }
        let encoder = Encoder::new(cfg, texture.as_ref().ok_or("Нет текстуры проверки")?, false)?;
        drop(encoder);
        Ok(())
    };
    match probe() {
        Ok(()) => true,
        Err(error) => {
            log::info!("Автовыбор: прямой NVENC недоступен: {error}");
            false
        }
    }
}

pub fn snapshot(frame: &Frame) -> Result<ID3D11Texture2D, Error> {
    let mut desc = *frame.desc();
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.CPUAccessFlags = 0;
    desc.BindFlags = (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32;
    desc.MiscFlags = 0;
    let mut texture = None;
    unsafe {
        frame
            .device()
            .CreateTexture2D(&desc, None, Some(&mut texture))
            .map_err(|e| format!("NVENC snapshot CreateTexture2D: {e}"))?;
    }
    let texture = texture.ok_or("D3D11: нет текстуры")?;
    unsafe {
        frame
            .device_context()
            .CopyResource(&texture, frame.as_raw_texture());
    }
    Ok(texture)
}

pub struct Encoder {
    api: &'static NvencApi,
    version: NvencApiVersion,
    session: *mut c_void,
    bitstream: NV_ENC_OUTPUT_PTR,
    registered: NV_ENC_REGISTERED_PTR,
    _device: ID3D11Device,
    video_device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    _texture: ID3D11Texture2D,
    output_view: ID3D11VideoProcessorOutputView,
    cfg: Config,
    size: (u32, u32),
    writer: Option<IMFSinkWriter>,
    video_id: u32,
    audio_id: Option<u32>,
    with_audio: bool,
    audio_samples: u64,
    frames: u32,
    force_idr: bool,
    mf_started: bool,
    finished: bool,
}

// Calls are serialized by the capture handler mutex; no session call runs concurrently.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(cfg: &Config, texture: &ID3D11Texture2D, audio: bool) -> Result<Self, Error> {
        let api = mini_nvcodec::try_init_nvenc().ok_or("Драйвер NVENC недоступен")?;
        let device = unsafe { texture.GetDevice()? };
        let (mut session, mut version) = (ptr::null_mut(), None);
        for rung in API_VERSION_LADDER {
            if rung > api.created_with {
                continue;
            }
            let mut params: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS = unsafe { zeroed() };
            params.version = rung.open_encode_session_ex_params_ver();
            params.deviceType = NV_ENC_DEVICE_TYPE::DIRECTX;
            params.device = device.as_raw();
            params.apiVersion = rung.nvencapi_version();
            let status = unsafe { (api.nvEncOpenEncodeSessionEx)(&mut params, &mut session) };
            if status == NVENCSTATUS::SUCCESS {
                version = Some(rung);
                break;
            }
            if !session.is_null() {
                unsafe {
                    (api.nvEncDestroyEncoder)(session);
                }
                session = ptr::null_mut();
            }
            if status != NVENCSTATUS::ERR_INVALID_VERSION {
                return Err(format!("NvEncOpenEncodeSessionEx: {status:?}").into());
            }
        }
        let version = version.ok_or("Драйвер не поддерживает NVENC API 12+")?;
        // The guard owns the session immediately, including all later error paths.
        let result = Self::initialize(api, version, session, cfg, texture, audio);
        if result.is_err() {
            unsafe {
                (api.nvEncDestroyEncoder)(session);
            }
        }
        result
    }

    fn initialize(
        api: &'static NvencApi,
        version: NvencApiVersion,
        session: *mut c_void,
        cfg: &Config,
        texture: &ID3D11Texture2D,
        audio: bool,
    ) -> Result<Self, Error> {
        let mut source = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            texture.GetDesc(&mut source);
        }
        let codec = match cfg.codec {
            Codec::H264 => NV_ENC_CODEC_H264_GUID,
            Codec::H265 => NV_ENC_CODEC_HEVC_GUID,
            Codec::AV1 => NV_ENC_CODEC_AV1_GUID,
        };
        let tuning = NV_ENC_TUNING_INFO::ULTRA_LOW_LATENCY;
        let mut preset: NV_ENC_PRESET_CONFIG = unsafe { zeroed() };
        preset.version = version.preset_config_ver();
        preset.presetCfg.version = version.config_ver();
        check(
            api,
            session,
            unsafe {
                (api.nvEncGetEncodePresetConfigEx)(
                    session,
                    codec,
                    NV_ENC_PRESET_P1_GUID,
                    tuning,
                    &mut preset,
                )
            },
            "NvEncGetEncodePresetConfigEx",
        )?;
        let mut config = preset.presetCfg;
        config.gopLength = cfg.fps * 2;
        config.frameIntervalP = 1;
        config.rcParams.rateControlMode = NV_ENC_PARAMS_RC_MODE::CBR;
        config.rcParams.averageBitRate = cfg.bitrate_mbps * 1_000_000;
        config.rcParams.maxBitRate = config.rcParams.averageBitRate;
        config.rcParams.set_enableLookahead(0);
        unsafe {
            let mut vui: NV_ENC_CONFIG_H264_VUI_PARAMETERS = zeroed();
            vui.videoSignalTypePresentFlag = 1;
            vui.videoFormat = NV_ENC_VUI_VIDEO_FORMAT::UNSPECIFIED;
            vui.colourDescriptionPresentFlag = 1;
            vui.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES::BT709;
            vui.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC::BT709;
            vui.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS::BT709;
            match cfg.codec {
                Codec::H264 => {
                    config.encodeCodecConfig.h264Config.h264VUIParameters = vui;
                    config.encodeCodecConfig.h264Config.idrPeriod = config.gopLength;
                    config.encodeCodecConfig.h264Config.set_repeatSPSPPS(1);
                }
                Codec::H265 => {
                    config.encodeCodecConfig.hevcConfig.hevcVUIParameters = vui;
                    config.encodeCodecConfig.hevcConfig.idrPeriod = config.gopLength;
                    config.encodeCodecConfig.hevcConfig.set_repeatSPSPPS(1);
                }
                Codec::AV1 => {
                    config.encodeCodecConfig.av1Config.colorPrimaries = vui.colourPrimaries;
                    config.encodeCodecConfig.av1Config.transferCharacteristics =
                        vui.transferCharacteristics;
                    config.encodeCodecConfig.av1Config.matrixCoefficients = vui.colourMatrix;
                    config.encodeCodecConfig.av1Config.colorRange = 0;
                    config.encodeCodecConfig.av1Config.idrPeriod = config.gopLength;
                    config.encodeCodecConfig.av1Config.set_repeatSeqHdr(1);
                }
            }
        }
        let size = recorder::output_size(cfg, (source.Width, source.Height));
        let mut init: NV_ENC_INITIALIZE_PARAMS = unsafe { zeroed() };
        init.version = version.initialize_params_ver();
        init.encodeGUID = codec;
        init.presetGUID = NV_ENC_PRESET_P1_GUID;
        init.encodeWidth = size.0;
        init.encodeHeight = size.1;
        init.darWidth = size.0;
        init.darHeight = size.1;
        init.frameRateNum = cfg.fps;
        init.frameRateDen = 1;
        init.enablePTD = 1;
        init.encodeConfig = &mut config;
        init.tuningInfo = tuning;
        check(
            api,
            session,
            unsafe { (api.nvEncInitializeEncoder)(session, &mut init) },
            "NvEncInitializeEncoder",
        )?;

        let device = unsafe { texture.GetDevice()? };
        let video_device: ID3D11VideoDevice = device.cast()?;
        let context: ID3D11VideoContext = unsafe { device.GetImmediateContext()? }.cast()?;
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: cfg.fps,
                Denominator: 1,
            },
            InputWidth: source.Width,
            InputHeight: source.Height,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: cfg.fps,
                Denominator: 1,
            },
            OutputWidth: size.0,
            OutputHeight: size.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc)? };
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0)? };
        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe {
            device.CreateTexture2D(&texture_desc, None, Some(&mut texture))?;
        }
        let texture = texture.ok_or("D3D11: нет NV12-текстуры")?;
        let mut output_view = None;
        unsafe {
            video_device.CreateVideoProcessorOutputView(
                &texture,
                &enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut output_view),
            )?;
            context.VideoProcessorSetStreamSourceRect(
                &processor,
                0,
                true,
                Some(&RECT {
                    left: 0,
                    top: 0,
                    right: source.Width as i32,
                    bottom: source.Height as i32,
                }),
            );
            context.VideoProcessorSetStreamDestRect(
                &processor,
                0,
                true,
                Some(&RECT {
                    left: 0,
                    top: 0,
                    right: size.0 as i32,
                    bottom: size.1 as i32,
                }),
            );
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            // RGB full-range input, BT.709 studio-range NV12 output.
            let color_context: ID3D11VideoContext1 = context.cast()?;
            color_context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            color_context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
        }
        let output_view = output_view.ok_or("D3D11: нет output view")?;
        let mut reg: NV_ENC_REGISTER_RESOURCE = unsafe { zeroed() };
        reg.version = version.register_resource_ver();
        reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE::DIRECTX;
        reg.width = size.0;
        reg.height = size.1;
        reg.resourceToRegister = texture.as_raw();
        reg.bufferFormat = NV_ENC_BUFFER_FORMAT::NV12;
        reg.bufferUsage = NV_ENC_BUFFER_USAGE::INPUT_IMAGE;
        check(
            api,
            session,
            unsafe { (api.nvEncRegisterResource)(session, &mut reg) },
            "NvEncRegisterResource",
        )?;
        let mut bits: NV_ENC_CREATE_BITSTREAM_BUFFER = unsafe { zeroed() };
        bits.version = version.create_bitstream_buffer_ver();
        let status = unsafe { (api.nvEncCreateBitstreamBuffer)(session, &mut bits) };
        if let Err(e) = check(api, session, status, "NvEncCreateBitstreamBuffer") {
            unsafe {
                (api.nvEncUnregisterResource)(session, reg.registeredResource);
            }
            return Err(e);
        }
        log::info!(
            "Прямой NVENC: D3D11 → NV12 → {:?}, {}×{}, {} FPS, ULL, API {:?}",
            cfg.codec,
            size.0,
            size.1,
            cfg.fps,
            version
        );
        Ok(Self {
            api,
            version,
            session,
            bitstream: bits.bitstreamBuffer,
            registered: reg.registeredResource,
            _device: device,
            video_device,
            context,
            enumerator,
            processor,
            _texture: texture,
            output_view,
            cfg: cfg.clone(),
            size,
            writer: None,
            video_id: 0,
            audio_id: None,
            with_audio: audio,
            audio_samples: 0,
            frames: 0,
            force_idr: true,
            mf_started: false,
            finished: false,
        })
    }

    pub fn open_file(&mut self, path: &Path) -> Result<(), Error> {
        unsafe {
            if !self.mf_started {
                MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
                self.mf_started = true;
            }
            let writer = MFCreateSinkWriterFromURL(
                PCWSTR(HSTRING::from(path.as_os_str()).as_ptr()),
                None,
                None,
            )?;
            self.open_writer(writer)
        }
    }
    pub fn open_stream(&mut self, stream: &IRandomAccessStream) -> Result<(), Error> {
        unsafe {
            if !self.mf_started {
                MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
                self.mf_started = true;
            }
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or("Нет атрибутов MP4")?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let writer = MFCreateSinkWriterFromURL(
                PCWSTR::null(),
                &MFCreateMFByteStreamOnStreamEx(stream)?,
                &attrs,
            )?;
            self.open_writer(writer)
        }
    }
    unsafe fn open_writer(&mut self, writer: IMFSinkWriter) -> Result<(), Error> {
        unsafe {
            let video = recorder::video_settings(&self.cfg, self.size).build()?.0;
            let media = MFCreateMediaTypeFromProperties(&video)?;
            self.video_id = writer.AddStream(&media)?;
            writer.SetInputMediaType(self.video_id, &media, None)?;
            if self.with_audio {
                let target = recorder::audio_settings(&self.cfg).build()?.0;
                let id = writer.AddStream(&MFCreateMediaTypeFromProperties(&target)?)?;
                let pcm = windows::Media::MediaProperties::AudioEncodingProperties::CreatePcm(
                    48_000, 2, 16,
                )?;
                writer.SetInputMediaType(id, &MFCreateMediaTypeFromProperties(&pcm)?, None)?;
                self.audio_id = Some(id);
            }
            writer.BeginWriting()?;
        }
        self.writer = Some(writer);
        Ok(())
    }

    pub fn send(&mut self, texture: &ID3D11Texture2D, start: i64, end: i64) -> Result<(), Error> {
        if end <= start || start < 0 {
            return Err("Неверный timestamp NVENC".into());
        }
        let mut input_view = None;
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(
                    texture,
                    &self.enumerator,
                    &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    },
                    Some(&mut input_view),
                )
                .map_err(|e| format!("NVENC CreateVideoProcessorInputView: {e}"))?;
        }
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(input_view),
            ..Default::default()
        };
        let scaled = unsafe {
            self.context.VideoProcessorBlt(
                &self.processor,
                &self.output_view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        unsafe {
            ManuallyDrop::drop(&mut stream.pInputSurface);
        }
        scaled.map_err(|e| format!("NVENC VideoProcessorBlt: {e}"))?;
        let mut map: NV_ENC_MAP_INPUT_RESOURCE = unsafe { zeroed() };
        map.version = self.version.map_input_resource_ver();
        map.registeredResource = self.registered;
        self.check(
            unsafe { (self.api.nvEncMapInputResource)(self.session, &mut map) },
            "NvEncMapInputResource",
        )?;
        let result = self.encode_mapped(map.mappedResource, start, end);
        let unmapped = self.check(
            unsafe { (self.api.nvEncUnmapInputResource)(self.session, map.mappedResource) },
            "NvEncUnmapInputResource",
        );
        result?;
        unmapped
    }
    fn encode_mapped(
        &mut self,
        input: NV_ENC_INPUT_PTR,
        start: i64,
        end: i64,
    ) -> Result<(), Error> {
        let mut pic: NV_ENC_PIC_PARAMS = unsafe { zeroed() };
        pic.version = self.version.pic_params_ver();
        pic.inputWidth = self.size.0;
        pic.inputHeight = self.size.1;
        pic.inputBuffer = input;
        pic.bufferFmt = NV_ENC_BUFFER_FORMAT::NV12;
        pic.outputBitstream = self.bitstream;
        pic.pictureStruct = NV_ENC_PIC_STRUCT::FRAME;
        pic.inputTimeStamp = start as u64;
        pic.inputDuration = (end - start) as u64;
        pic.frameIdx = self.frames;
        if self.force_idr {
            pic.encodePicFlags = NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS;
        }
        self.check(
            unsafe { (self.api.nvEncEncodePicture)(self.session, &mut pic) },
            "NvEncEncodePicture",
        )?;
        let mut bits: NV_ENC_LOCK_BITSTREAM = unsafe { zeroed() };
        bits.version = self.version.lock_bitstream_ver();
        bits.outputBitstream = self.bitstream;
        self.check(
            unsafe { (self.api.nvEncLockBitstream)(self.session, &mut bits) },
            "NvEncLockBitstream",
        )?;
        let result = (|| -> Result<(), Error> {
            unsafe {
                let bytes = std::slice::from_raw_parts(
                    bits.bitstreamBufferPtr.cast::<u8>(),
                    bits.bitstreamSizeInBytes as usize,
                );
                let sample = sample(bytes, start, end - start)?;
                sample.SetUINT32(
                    &MFSampleExtension_CleanPoint,
                    u32::from(
                        bits.pictureType == NV_ENC_PIC_TYPE::IDR
                            || bits.pictureType == NV_ENC_PIC_TYPE::I,
                    ),
                )?;
                self.writer
                    .as_ref()
                    .ok_or("MP4 writer не открыт")?
                    .WriteSample(self.video_id, &sample)
                    .map_err(|e| format!("NVENC MP4 WriteSample: {e}").into())
            }
        })();
        let unlocked = self.check(
            unsafe { (self.api.nvEncUnlockBitstream)(self.session, self.bitstream) },
            "NvEncUnlockBitstream",
        );
        result?;
        unlocked?;
        self.frames += 1;
        self.force_idr = false;
        #[cfg(test)]
        ENCODED_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
    pub fn audio(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let id = self.audio_id.ok_or("Аудио отключено")?;
        let count = (bytes.len() / 4) as u64;
        let pts = |n: u64| (n * 10_000_000 / 48_000) as i64;
        unsafe {
            self.writer
                .as_ref()
                .ok_or("MP4 writer не открыт")?
                .WriteSample(
                    id,
                    &sample(
                        bytes,
                        pts(self.audio_samples),
                        pts(self.audio_samples + count) - pts(self.audio_samples),
                    )?,
                )?;
        }
        self.audio_samples += count;
        Ok(())
    }
    fn check(&self, status: NVENCSTATUS, operation: &str) -> Result<(), Error> {
        check(self.api, self.session, status, operation)
    }
    pub fn detach_segment(&mut self) -> Result<IMFSinkWriter, Error> {
        self.force_idr = true;
        self.writer
            .take()
            .ok_or_else(|| "MP4 writer не открыт".into())
    }
    pub fn finish(&mut self) -> Result<(), Error> {
        if !self.finished {
            let mut eos: NV_ENC_PIC_PARAMS = unsafe { zeroed() };
            eos.version = self.version.pic_params_ver();
            eos.encodePicFlags = NV_ENC_PIC_FLAG_EOS;
            self.check(
                unsafe { (self.api.nvEncEncodePicture)(self.session, &mut eos) },
                "NvEncEncodePicture(EOS)",
            )?;
            if let Some(writer) = self.writer.take() {
                unsafe {
                    writer.Finalize()?;
                }
            }
            self.finished = true;
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.finish();
        unsafe {
            (self.api.nvEncDestroyBitstreamBuffer)(self.session, self.bitstream);
            (self.api.nvEncUnregisterResource)(self.session, self.registered);
            (self.api.nvEncDestroyEncoder)(self.session);
            if self.mf_started {
                let _ = MFShutdown();
            }
        }
    }
}

fn check(api: &NvencApi, session: *mut c_void, status: NVENCSTATUS, op: &str) -> Result<(), Error> {
    if status == NVENCSTATUS::SUCCESS {
        return Ok(());
    }
    let detail = unsafe {
        let text = (api.nvEncGetLastErrorString)(session);
        if text.is_null() {
            String::new()
        } else {
            CStr::from_ptr(text).to_string_lossy().into_owned()
        }
    };
    Err(format!("{op}: {status:?} {detail}").into())
}

unsafe fn sample(bytes: &[u8], pts: i64, duration: i64) -> Result<IMFSample, Error> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len().try_into()?)?;
        let mut data = ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes.len().try_into()?)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(pts)?;
        sample.SetSampleDuration(duration)?;
        Ok(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "требуется NVIDIA с доступным NVENC и захват рабочего стола"]
    fn direct_nvenc_recording_and_probe() -> Result<(), Error> {
        let _com = crate::com::Apartment::init()?;
        let cfg = Config {
            direct_nvenc: true,
            fps: 144,
            output_dir: crate::root()
                .join("target")
                .join("nvenc-live-check")
                .display()
                .to_string(),
            ..Config::default()
        };
        assert!(available(&cfg), "Проверка доступности NVENC не прошла");
        let before = ENCODED_FRAMES.load(std::sync::atomic::Ordering::Relaxed);
        let started = std::time::Instant::now();
        let path = recorder::record(
            cfg,
            || {},
            |wait| {
                std::thread::sleep(wait);
                started.elapsed().as_secs() >= 4
            },
            |_, _, _| {},
        )?;
        assert!(ENCODED_FRAMES.load(std::sync::atomic::Ordering::Relaxed) > before);
        let file =
            windows::Storage::StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_str()))?
                .join()?;
        let profile =
            windows::Media::MediaProperties::MediaEncodingProfile::CreateFromFileAsync(&file)?
                .join()?;
        assert_eq!(profile.Video()?.Height()?, 1080);
        assert_eq!(profile.Audio()?.ChannelCount()?, 2);
        let duration = windows::Media::Editing::MediaClip::CreateFromFileAsync(&file)?
            .join()?
            .OriginalDuration()?
            .Duration;
        assert!((3 * 10_000_000..=5 * 10_000_000).contains(&duration));
        println!(
            "Direct NVENC recording and probe passed, duration={:.3}s, {path}",
            duration as f64 / 10_000_000.0
        );
        Ok(())
    }
    #[test]
    #[ignore = "требуется NVIDIA с доступным NVENC и интерактивная Windows"]
    fn direct_nvenc_encodes_144fps_and_decodes() -> Result<(), Error> {
        let _com = crate::com::Apartment::init()?;
        let (device, context) = windows_capture::d3d11::create_d3d_device()?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1920,
            Height: 1080,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let (mut texture, mut view) = (None, None);
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            device.CreateRenderTargetView(texture.as_ref().unwrap(), None, Some(&mut view))?;
        }
        let texture = texture.unwrap();
        let cfg = Config {
            direct_nvenc: true,
            fps: 144,
            audio_enabled: false,
            ..Config::default()
        };
        let path = crate::root().join("target/nvenc-144fps-check.mp4");
        let mut encoder = Encoder::new(&cfg, &texture, false)?;
        encoder.open_file(&path)?;
        let started = std::time::Instant::now();
        for n in 0..4320 {
            let color = if n % 2 == 0 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 1.0, 0.0, 1.0]
            };
            unsafe {
                context.ClearRenderTargetView(view.as_ref().unwrap(), &color);
            }
            encoder.send(&texture, n * 10_000_000 / 144, (n + 1) * 10_000_000 / 144)?;
        }
        encoder.finish()?;
        println!(
            "NVENC: 4320 frames, 1080p 144 FPS, encoding {:.2}s, {}",
            started.elapsed().as_secs_f64(),
            path.display()
        );
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.unwrap();
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromURL(
                PCWSTR(HSTRING::from(path.as_os_str()).as_ptr()),
                &attrs,
            )?;
            let media = MFCreateMediaType()?;
            media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            let index = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            reader.SetCurrentMediaType(index, None, &media)?;
            let (mut count, mut last, mut repeated) = (0, None, 0);
            loop {
                let (mut flags, mut sample) = (0, None);
                reader.ReadSample(index, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                if let Some(sample) = sample {
                    let buffer = sample.ConvertToContiguousBuffer()?;
                    let mut data = ptr::null_mut();
                    buffer.Lock(&mut data, None, None)?;
                    let pixel = std::slice::from_raw_parts(data, 3).to_vec();
                    buffer.Unlock()?;
                    let expected = if count % 2 == 0 {
                        [0i16, 0, 255]
                    } else {
                        [0i16, 255, 0]
                    };
                    assert!(
                        pixel
                            .iter()
                            .zip(expected)
                            .all(|(&actual, expected)| (i16::from(actual) - expected).abs() <= 24),
                        "Неверный цвет кадра {count}: {pixel:?}"
                    );
                    if last.as_ref() == Some(&pixel) {
                        repeated += 1;
                    }
                    last = Some(pixel);
                    count += 1;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return Err("Ошибка декодирования теста NVENC".into());
                }
            }
            println!("NVENC decoded frames={count}, consecutive identical pixels={repeated}");
            assert_eq!(count, 4320);
            assert_eq!(repeated, 0);
        }
        Ok(())
    }
}
