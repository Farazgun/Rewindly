use std::{
    collections::VecDeque,
    io, ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

unsafe extern "system" fn paint(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return HTTRANSPARENT as LRESULT;
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

struct Window(HWND, crate::theme::Notice);
impl Window {
    fn new(width: i32, top: i32) -> io::Result<Self> {
        unsafe {
            let class = windows_sys::w!("Rewindly.Feedback");
            let instance = GetModuleHandleW(ptr::null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(paint),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class,
                ptr::null(),
                WS_POPUP,
                (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
                top,
                width,
                40,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            let colors = crate::config::Config::load()
                .ok()
                .map(|cfg| crate::theme::Notice::from_config(&cfg))
                .unwrap_or_default();
            let win = Self(hwnd, colors);
            log::info!("Окно оверлея создано: {hwnd:?}");
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                let error = io::Error::last_os_error();
                log::warn!(
                    "Исключение оверлея из захвата недоступно: {error}; пробуем WDA_MONITOR"
                );
                if SetWindowDisplayAffinity(hwnd, WDA_MONITOR) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(win)
        }
    }
    fn show(&self, text: &str) {
        let wide: Vec<_> = text.encode_utf16().chain(Some(0)).collect();
        unsafe {
            SetWindowTextW(self.0, wide.as_ptr());
            let dc = GetDC(self.0);
            let font = CreateFontW(
                -20,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                4,
                0,
                windows_sys::w!("Inter"),
            );
            let old = SelectObject(dc, font.cast());
            let mut bounds = RECT {
                left: 0,
                top: 0,
                right: 268,
                bottom: 0,
            };
            DrawTextW(
                dc,
                wide.as_ptr(),
                (wide.len() - 1) as i32,
                &mut bounds,
                DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
            );
            SelectObject(dc, old);
            DeleteObject(font.cast());
            ReleaseDC(self.0, dc);
            let mut current = RECT::default();
            GetClientRect(self.0, &mut current);
            SetWindowPos(
                self.0,
                ptr::null_mut(),
                0,
                0,
                current.right,
                (bounds.bottom + 16).max(40),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.render(255);
        unsafe {
            ShowWindow(self.0, SW_SHOWNOACTIVATE);
            SetWindowPos(
                self.0,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
    fn render(&self, alpha: u8) -> bool {
        unsafe {
            use windows_sys::Win32::Foundation::{POINT, SIZE};
            let mut rect = RECT::default();
            GetClientRect(self.0, &mut rect);
            let (w, h) = (rect.right, rect.bottom);
            let screen = GetDC(ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut bits = ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                ReleaseDC(ptr::null_mut(), screen);
                return false;
            }
            let old = SelectObject(dc, bitmap.cast());
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            pixels.fill(0);
            let font = CreateFontW(
                -20,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                4,
                0,
                windows_sys::w!("Inter"),
            );
            let old_font = SelectObject(dc, font.cast());
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0xffffff);
            let mut text = vec![0u16; (GetWindowTextLengthW(self.0) + 1) as usize];
            let len = GetWindowTextW(self.0, text.as_mut_ptr(), text.len() as i32);
            let timer = text
                .first()
                .is_some_and(|c| (b'0' as u16..=b'9' as u16).contains(c));
            let mut bounds = RECT::default();
            DrawTextW(
                dc,
                text.as_ptr(),
                len,
                &mut bounds,
                DT_CALCRECT | DT_SINGLELINE,
            );
            let left = (w - bounds.right - if timer { 16 } else { 0 }) / 2;
            let mut area = if timer {
                RECT {
                    left,
                    top: 0,
                    right: w,
                    bottom: h,
                }
            } else {
                RECT {
                    left: 16,
                    top: 8,
                    right: w - 16,
                    bottom: h - 8,
                }
            };
            DrawTextW(
                dc,
                text.as_ptr(),
                len,
                &mut area,
                if timer {
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER
                } else {
                    DT_CENTER | DT_WORDBREAK | DT_NOPREFIX
                },
            );
            GdiFlush();
            for y in 0..h {
                for x in 0..w {
                    let pixel = &mut pixels[(y * w + x) as usize];
                    let text_level = (*pixel & 255) as f32 / 255.0;
                    let mut coverage = 0;
                    for sy in 0..4 {
                        for sx in 0..4 {
                            let px = x as f32 + (sx as f32 + 0.5) / 4.0;
                            let py = y as f32 + (sy as f32 + 0.5) / 4.0;
                            let dx = (20.0 - px).max(0.0).max(px - (w as f32 - 20.0));
                            let dy = (20.0 - py).max(0.0).max(py - (h as f32 - 20.0));
                            if dx * dx + dy * dy <= 400.0 {
                                coverage += 1;
                            }
                        }
                    }
                    let a = coverage as u32 * 255 / 16;
                    let edge = coverage < 16 || x == 0 || y == 0 || x == w - 1 || y == h - 1;
                    let bg = crate::theme::background(
                        self.1.colors,
                        self.1.angle,
                        x as f32 / (w - 1).max(1) as f32,
                        y as f32 / (h - 1).max(1) as f32,
                        self.1.gradient,
                    );
                    let channel = |i: usize| {
                        let base = f32::from(bg[i]) + if edge { 8. } else { 0. };
                        ((base + (f32::from(self.1.text[i]) - base) * text_level) * a as f32 / 255.)
                            .clamp(0., 255.) as u32
                    };
                    *pixel = (a << 24) | (channel(0) << 16) | (channel(1) << 8) | channel(2);
                }
            }
            if timer {
                let cx = left + bounds.right + 11;
                for y in 16..24 {
                    for x in cx - 4..cx + 4 {
                        if x >= 0 && x < w && (x - cx) * (x - cx) + (y - 20) * (y - 20) <= 16 {
                            pixels[(y * w + x) as usize] = 0xffff0000;
                        }
                    }
                }
            }
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let presented = UpdateLayeredWindow(
                self.0,
                screen,
                ptr::null(),
                &size,
                dc,
                &src,
                0,
                &blend,
                ULW_ALPHA,
            );
            if presented == 0 {
                log::warn!("UpdateLayeredWindow: {}", io::Error::last_os_error());
            }
            SelectObject(dc, old_font);
            DeleteObject(font.cast());
            SelectObject(dc, old);
            DeleteObject(bitmap.cast());
            DeleteDC(dc);
            ReleaseDC(ptr::null_mut(), screen);
            presented != 0
        }
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

struct Notification {
    window: Window,
    created: Instant,
    y: f32,
    updated: Instant,
}

#[derive(Default)]
struct NotificationManager {
    active: VecDeque<Notification>,
}

impl NotificationManager {
    fn push(&mut self, text: &str) -> io::Result<()> {
        let window = Window::new(300, 60)?;
        let now = Instant::now();
        window.show(text);
        window.render(0);
        log::info!("Уведомление создано: {text}");
        self.active.push_back(Notification {
            window,
            created: now,
            y: 60.0,
            updated: now,
        });
        Ok(())
    }

    fn tick(&mut self) {
        let now = Instant::now();
        self.active
            .retain(|n| now.duration_since(n.created) < Duration::from_secs(4));
        let mut target = 80.0;
        for n in self.active.iter_mut() {
            let age = now.duration_since(n.created).as_secs_f32();
            let elapsed = now.duration_since(n.updated).as_secs_f32();
            n.updated = now;
            n.y += (target - n.y) * (elapsed * 8.0).min(1.0);
            let fade = (age.mul_add(4.0, 0.0).min((4.0 - age) * 4.0).clamp(0.0, 1.0) * 255.0) as u8;
            unsafe {
                n.window.render(fade);
                if SetWindowPos(
                    n.window.0,
                    HWND_TOPMOST,
                    (GetSystemMetrics(SM_CXSCREEN) - 300) / 2,
                    n.y.round() as i32,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                ) == 0
                {
                    log::warn!(
                        "Не удалось разместить уведомление: {}",
                        io::Error::last_os_error()
                    );
                }
                let mut rect = RECT::default();
                GetClientRect(n.window.0, &mut rect);
                target += rect.bottom as f32 + 8.0;
            }
        }
    }
}

#[derive(Default)]
pub struct Overlay {
    timer: Option<(Window, Instant, Option<u64>)>,
    closing: Option<(Window, Instant)>,
    banner: NotificationManager,
}
impl Overlay {
    pub fn start(&mut self, since: Instant) -> io::Result<()> {
        self.timer = Some((Window::new(220, 32)?, since, None));
        self.tick();
        Ok(())
    }
    pub fn stop(&mut self) {
        if let Some((window, _, _)) = self.timer.take() {
            self.closing = Some((window, Instant::now()));
        }
    }
    pub fn notice(&mut self, text: &str) -> io::Result<()> {
        self.banner.push(text)
    }
    pub fn tick(&mut self) {
        if let Some((win, since, last)) = &mut self.timer {
            let s = since.elapsed().as_secs();
            let slide = (since.elapsed().as_secs_f32() * 4.0).min(1.0);
            unsafe {
                SetWindowPos(
                    win.0,
                    ptr::null_mut(),
                    (GetSystemMetrics(SM_CXSCREEN) - 220) / 2,
                    (32.0 - 20.0 * (1.0 - slide)) as i32,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if *last != Some(s) {
                win.show(&format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60));
                *last = Some(s);
            }
        }
        if let Some((window, since)) = &self.closing {
            let alpha = ((1.0 - since.elapsed().as_secs_f32() * 4.0).clamp(0.0, 1.0) * 255.0) as u8;
            window.render(alpha);
            if since.elapsed() >= Duration::from_millis(250) {
                self.closing = None;
            }
        }
        self.banner.tick();
    }
}

#[cfg(test)]
pub fn upload_notice() -> io::Result<()> {
    upload_message("Ссылка скопирована")
}

pub fn upload_progress(
    rx: &std::sync::mpsc::Receiver<Result<String, String>>,
) -> io::Result<Result<String, String>> {
    let window = Window::new(300, 60)?;
    let started = Instant::now();
    let mut phase = None;
    let mut result = None;
    let mut finished = None;
    loop {
        if result.is_none() {
            match rx.try_recv() {
                Ok(value) => {
                    window.show(&match &value {
                        Ok(url) => format!("✅ Ссылка скопирована: {url}"),
                        Err(error) => format!("❌ Ошибка загрузки: {error}"),
                    });
                    result = Some(value);
                    finished = Some(Instant::now());
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    window.show("❌ Ошибка загрузки: поток завершён");
                    result = Some(Err("Поток загрузки завершён".into()));
                    finished = Some(Instant::now());
                }
                _ => {
                    let next = (started.elapsed().as_millis() / 500 % 4) as usize;
                    if phase != Some(next) {
                        window.show(&format!("Идет загрузка{}", ".".repeat(next)));
                        phase = Some(next);
                    }
                }
            }
        }
        let enter = (started.elapsed().as_secs_f32() / 0.25).clamp(0.0, 1.0);
        let fade = finished.map_or(1.0, |time: Instant| {
            ((4.0 - time.elapsed().as_secs_f32()) / 0.25).clamp(0.0, 1.0)
        });
        unsafe {
            SetWindowPos(
                window.0,
                ptr::null_mut(),
                (GetSystemMetrics(SM_CXSCREEN) - 300) / 2,
                (60.0 + 20.0 * (1.0 - (1.0 - enter).powi(3))) as i32,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        }
        window.render((enter * fade * 255.0) as u8);
        if finished.is_some_and(|time| time.elapsed() >= Duration::from_secs(4)) {
            return Ok(result.unwrap());
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[cfg(test)]
pub fn upload_message(text: &str) -> io::Result<()> {
    let mut overlay = Overlay::default();
    overlay.notice(text)?;
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        }
        overlay.tick();
        std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{Graphics::Imaging::*, Media::Editing::*, Storage::StorageFile, core::HSTRING};

    #[test]
    #[ignore = "показывает уведомление на интерактивном рабочем столе Windows"]
    fn notification_window_is_visible_and_topmost() -> Result<(), crate::Error> {
        let mut overlay = Overlay::default();
        overlay.notice("Rewindly: проверка уведомлений")?;
        for _ in 0..30 {
            overlay.tick();
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        let window = &overlay
            .banner
            .active
            .front()
            .ok_or("Нет уведомления")?
            .window;
        assert!(
            window.render(255),
            "UpdateLayeredWindow не отрисовал уведомление"
        );
        unsafe {
            assert_ne!(IsWindowVisible(window.0), 0);
            assert_ne!(
                GetWindowLongW(window.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST,
                0
            );
            let mut affinity = 0;
            assert_ne!(GetWindowDisplayAffinity(window.0, &mut affinity), 0);
            assert!(matches!(affinity, WDA_EXCLUDEFROMCAPTURE | WDA_MONITOR));
            let mut rect = RECT::default();
            assert_ne!(GetWindowRect(window.0, &mut rect), 0);
            assert!(rect.bottom > rect.top && rect.right > rect.left);
        }
        Ok(())
    }

    #[test]
    #[ignore = "проверка MP4 требует интерактивного монитора Windows"]
    fn protected_feedback_is_absent_from_recorded_pixels() -> Result<(), crate::Error> {
        let _apartment = crate::com::Apartment::init()?;
        let dir = tempfile::tempdir()?;
        let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        // A white reference behind both dark windows makes a capture leak measurable.
        let reference = Window(
            unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    windows_sys::w!("STATIC"),
                    ptr::null(),
                    WS_POPUP | 6, /* SS_WHITERECT */
                    width / 2 - 160,
                    4,
                    320,
                    112,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    GetModuleHandleW(ptr::null()),
                    ptr::null(),
                )
            },
            crate::theme::Notice::default(),
        );
        assert!(!reference.0.is_null());
        unsafe {
            ShowWindow(reference.0, SW_SHOWNOACTIVATE);
        }
        let mut overlay = Overlay::default();
        overlay.start(Instant::now())?;
        overlay.notice("Повтор сохранён")?;
        for hwnd in [
            overlay.timer.as_ref().unwrap().0.0,
            overlay.banner.active.front().unwrap().window.0,
        ] {
            let mut affinity = 0;
            unsafe {
                assert_ne!(IsWindowVisible(hwnd), 0);
                assert_ne!(GetWindowDisplayAffinity(hwnd, &mut affinity), 0);
            }
            assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE);
        }
        let cfg = crate::config::Config {
            fps: 12,
            resolution: height as u32,
            output_dir: dir.path().display().to_string(),
            audio_enabled: false,
            capture_cursor: false,
            ..Default::default()
        };
        let mut start = None;
        let path = crate::recorder::record(
            cfg,
            || {},
            |delay| {
                let elapsed = start.get_or_insert_with(Instant::now).elapsed();
                unsafe {
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&message);
                    }
                }
                overlay.tick();
                std::thread::sleep(delay);
                elapsed >= Duration::from_millis(1600)
            },
            |_, _, _| {},
        )?;
        drop(overlay);
        drop(reference);
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
        let composition = MediaComposition::new()?;
        composition
            .Clips()?
            .Append(&MediaClip::CreateFromFileAsync(&file)?.join()?)?;
        let image = composition
            .GetThumbnailAsync(
                windows::Foundation::TimeSpan {
                    Duration: 7_000_000,
                },
                width,
                height,
                VideoFramePrecision::NearestFrame,
            )?
            .join()?;
        let pixels = BitmapDecoder::CreateAsync(&image)?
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
        for y in [50, 95] {
            for x in [width / 2 - 80, width / 2, width / 2 + 80] {
                let i = ((y * width + x) * 4) as usize;
                assert!(
                    pixels[i..i + 3].iter().all(|v| *v > 220),
                    "overlay captured at {x},{y}: {:?}",
                    &pixels[i..i + 3]
                );
            }
        }
        Ok(())
    }
}
