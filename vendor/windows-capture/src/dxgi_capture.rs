use crate::{
    capture::{CaptureControl, Context, GraphicsCaptureApiError, GraphicsCaptureApiHandler},
    dxgi_duplication_api::{DxgiDuplicationApi, DxgiDuplicationFormat, Error},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
};
use parking_lot::Mutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use windows::Win32::{
    Graphics::{Direct3D11::*, Dxgi::*},
    System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
};

#[derive(Clone)]
struct Image {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    timestamp: i64,
    sequence: u64,
}
struct Source {
    duplication: DxgiDuplicationApi,
    pointer: Pointer,
    target: (u32, u32),
    monitor: Monitor,
    cursor: bool,
    latest: Option<Image>,
    recover_at: Option<std::time::Instant>,
}
impl Source {
    fn next(&mut self, seen: u64) -> Result<Option<Image>, Error> {
        if let Some(at) = self.recover_at {
            if std::time::Instant::now() < at {
                return Ok(None);
            }
            if self.duplication.recover(self.monitor).is_err() {
                self.recover_at = Some(std::time::Instant::now() + Duration::from_millis(200));
                return Ok(None);
            }
            self.pointer = Pointer::default();
            self.recover_at = None;
        }
        match self.duplication.acquire_next_frame(0) {
            Ok(mut desktop) => {
                let texture = match self
                    .pointer
                    .compose(&mut desktop, self.cursor, self.target)?
                {
                    Some(texture) => texture,
                    None => {
                        let mut desc = *desktop.texture_desc();
                        desc.Usage = D3D11_USAGE_DEFAULT;
                        desc.CPUAccessFlags = 0;
                        desc.MiscFlags = 0;
                        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
                        let mut texture = None;
                        unsafe {
                            desktop
                                .device()
                                .CreateTexture2D(&desc, None, Some(&mut texture))?;
                        }
                        let texture =
                            texture.ok_or(Error::UnexpectedNullResult("shared desktop texture"))?;
                        unsafe {
                            desktop
                                .device_context()
                                .CopyResource(&texture, desktop.texture());
                        }
                        texture
                    }
                };
                let (mut counter, mut frequency) = (0, 0);
                unsafe {
                    QueryPerformanceCounter(&mut counter)?;
                    QueryPerformanceFrequency(&mut frequency)?;
                }
                self.latest = Some(Image {
                    device: desktop.device().clone(),
                    context: desktop.device_context().clone(),
                    texture,
                    timestamp: (i128::from(counter) * 10_000_000 / i128::from(frequency)) as i64,
                    sequence: self.latest.as_ref().map_or(1, |image| image.sequence + 1),
                });
            }
            Err(Error::Timeout) => {}
            Err(Error::AccessLost) => {
                self.recover_at = Some(std::time::Instant::now());
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        Ok(self
            .latest
            .as_ref()
            .filter(|image| image.sequence != seen)
            .cloned())
    }
}

/// Starts a handler subscribed to the single DXGI source for its monitor.
pub fn start<T: GraphicsCaptureApiHandler + Send + 'static>(
    monitor: Monitor,
    flags: T::Flags,
    cursor: bool,
) -> Result<CaptureControl<T, T::Error>, GraphicsCaptureApiError<T::Error>> {
    use std::{
        collections::HashMap,
        sync::{OnceLock, Weak},
    };
    use windows::core::Interface;
    static SOURCES: OnceLock<Mutex<HashMap<usize, Weak<Mutex<Source>>>>> = OnceLock::new();
    let _winrt =
        crate::winrt::WinRT::new().map_err(|_| GraphicsCaptureApiError::FailedToInitWinRT)?;
    let source = {
        let mut sources = SOURCES.get_or_init(Default::default).lock();
        let id = monitor.as_raw_hmonitor() as usize;
        if let Some(source) = sources.get(&id).and_then(Weak::upgrade) {
            source
        } else {
            let duplication =
                DxgiDuplicationApi::new_options(monitor, &[DxgiDuplicationFormat::Bgra8])?;
            unsafe {
                let _ = duplication
                    .device_context()
                    .cast::<ID3D11Multithread>()?
                    .SetMultithreadProtected(true);
            }
            let target = (
                duplication.duplication_desc().ModeDesc.Width,
                duplication.duplication_desc().ModeDesc.Height,
            );
            let source = Arc::new(Mutex::new(Source {
                duplication,
                pointer: Pointer::default(),
                monitor,
                target,
                cursor,
                latest: None,
                recover_at: None,
            }));
            sources.insert(id, Arc::downgrade(&source));
            source
        }
    };
    let (device, device_context) = {
        let source = source.lock();
        (
            source.duplication.device().clone(),
            source.duplication.device_context().clone(),
        )
    };
    let handler = Arc::new(Mutex::new(
        T::new(Context {
            flags,
            device,
            device_context,
        })
        .map_err(GraphicsCaptureApiError::NewHandlerError)?,
    ));
    let stop = Arc::new(AtomicBool::new(false));
    let callback = handler.clone();
    let halt = stop.clone();
    let worker = thread::spawn(move || {
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::*;
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        }
        let mut seen = 0;
        while !halt.load(Ordering::Relaxed) {
            let image = match source.try_lock() {
                Some(mut source) => source.next(seen)?,
                None => None,
            };
            if let Some(mut image) = image {
                // A new subscriber starts now even when a static desktop image was cached earlier.
                if seen == 0 {
                    let (mut counter, mut frequency) = (0, 0);
                    unsafe {
                        QueryPerformanceCounter(&mut counter)?;
                        QueryPerformanceFrequency(&mut frequency)?;
                    }
                    image.timestamp = (i128::from(counter) * 10_000_000 / i128::from(frequency)) as i64;
                }
                seen = image.sequence;
                let mut frame = Frame::from_texture(
                    &image.device,
                    &image.context,
                    image.texture,
                    image.timestamp,
                )?;
                callback
                    .lock()
                    .on_frame_arrived(&mut frame, InternalCaptureControl::new(halt.clone()))
                    .map_err(GraphicsCaptureApiError::FrameHandlerError)?;
            } else {
                thread::sleep(Duration::from_millis(2));
            }
        }
        Ok(())
    });
    Ok(CaptureControl::new(worker, stop, handler))
}

#[derive(Default)]
struct Pointer {
    bytes: Vec<u8>,
    shape: DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    position: DXGI_OUTDUPL_POINTER_POSITION,
}
impl Pointer {
    fn compose(
        &mut self,
        frame: &mut crate::dxgi_duplication_api::DxgiDuplicationFrame<'_>,
        enabled: bool,
        target: (u32, u32),
    ) -> Result<Option<ID3D11Texture2D>, Error> {
        let info = *frame.frame_info();
        if info.LastMouseUpdateTime != 0 {
            self.position = info.PointerPosition;
        }
        if info.PointerShapeBufferSize > 0 {
            self.bytes.resize(info.PointerShapeBufferSize as usize, 0);
            let mut required = 0;
            unsafe {
                frame.duplication().GetFramePointerShape(
                    self.bytes.len() as u32,
                    self.bytes.as_mut_ptr().cast(),
                    &mut required,
                    &mut self.shape,
                )?;
            }
        }
        let visible = enabled && self.position.Visible.as_bool() && !self.bytes.is_empty();
        let (width, height) = (frame.width(), frame.height());
        if !visible && (width, height) == target {
            return Ok(None);
        }
        let mut storage = Vec::new();
        let mut pixels = {
            let buffer = frame.buffer()?;
            buffer.as_nopadding_buffer(&mut storage).to_vec()
        };
        let mono = self.shape.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
        let rows = if mono {
            self.shape.Height / 2
        } else {
            self.shape.Height
        };
        for y in 0..if visible { rows } else { 0 } {
            for x in 0..self.shape.Width {
                let dx = self.position.Position.x + x as i32;
                let dy = self.position.Position.y + y as i32;
                if dx < 0 || dy < 0 || dx >= width as i32 || dy >= height as i32 {
                    continue;
                }
                let dest = ((dy as u32 * width + dx as u32) * 4) as usize;
                if mono {
                    let offset = (y * self.shape.Pitch + x / 8) as usize;
                    let xor = offset + (rows * self.shape.Pitch) as usize;
                    if xor >= self.bytes.len() {
                        return Err(Error::WindowsError(windows::core::Error::from_hresult(
                            windows::core::HRESULT(0x8007000D_u32 as i32),
                        )));
                    }
                    let mask = 0x80 >> (x % 8);
                    for c in 0..3 {
                        pixels[dest + c] = (pixels[dest + c]
                            & if self.bytes[offset] & mask != 0 {
                                255
                            } else {
                                0
                            })
                            ^ if self.bytes[xor] & mask != 0 { 255 } else { 0 };
                    }
                } else {
                    let offset = (y * self.shape.Pitch + x * 4) as usize;
                    if offset + 4 > self.bytes.len() {
                        continue;
                    }
                    let alpha = self.bytes[offset + 3] as u32;
                    for c in 0..3 {
                        pixels[dest + c] = if self.shape.Type
                            == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32
                        {
                            if alpha == 0 {
                                self.bytes[offset + c]
                            } else {
                                pixels[dest + c] ^ self.bytes[offset + c]
                            }
                        } else {
                            ((self.bytes[offset + c] as u32 * alpha
                                + pixels[dest + c] as u32 * (255 - alpha))
                                / 255) as u8
                        };
                    }
                }
            }
        }
        if (width, height) != target {
            let mut scaled = vec![0; target.0 as usize * target.1 as usize * 4];
            for y in 0..target.1 {
                for x in 0..target.0 {
                    let source = (((y as u64 * height as u64 / target.1 as u64) * width as u64
                        + x as u64 * width as u64 / target.0 as u64)
                        * 4) as usize;
                    let dest = ((y * target.0 + x) * 4) as usize;
                    scaled[dest..dest + 4].copy_from_slice(&pixels[source..source + 4]);
                }
            }
            pixels = scaled;
        }
        let mut desc = *frame.texture_desc();
        desc.Width = target.0;
        desc.Height = target.1;
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.CPUAccessFlags = 0;
        desc.MiscFlags = 0;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        let mut texture = None;
        unsafe {
            frame
                .device()
                .CreateTexture2D(&desc, None, Some(&mut texture))?;
        }
        let texture = texture.ok_or(Error::UnexpectedNullResult("cursor texture"))?;
        unsafe {
            frame.device_context().UpdateSubresource(
                &texture,
                0,
                None,
                pixels.as_ptr().cast(),
                target.0 * 4,
                0,
            );
        }
        Ok(Some(texture))
    }
}
