use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::UI::Controls::ShowScrollBar;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM},
    System::Console::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
static WHEEL_WINDOW: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
unsafe extern "system" fn wheel_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let target = WHEEL_WINDOW.load(std::sync::atomic::Ordering::Relaxed);
    if code >= 0
        && !target.is_null()
        && matches!(wp as u32, WM_MOUSEWHEEL | WM_MOUSEHWHEEL)
        && lp != 0
        && unsafe {
            GetAncestor(
                WindowFromPoint((*(lp as *const MSLLHOOKSTRUCT)).pt),
                GA_ROOT,
            )
        } == target
        && unsafe { GetAsyncKeyState(VK_CONTROL as i32) } < 0
    {
        return 1;
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
}
struct WheelBlock {
    thread: Option<std::thread::JoinHandle<()>>,
    id: u32,
}
impl WheelBlock {
    fn start(hwnd: HWND) -> Option<Self> {
        WHEEL_WINDOW.store(hwnd, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            let hook = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(wheel_hook),
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()),
                0,
            );
            if hook.is_null() {
                let _ = tx.send(None);
                return;
            }
            let id = windows_sys::Win32::System::Threading::GetCurrentThreadId();
            let _ = tx.send(Some(id));
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(hook);
        });
        if let Ok(Some(id)) = rx.recv() {
            Some(Self {
                thread: Some(thread),
                id,
            })
        } else {
            let _ = thread.join();
            log::warn!("Ctrl+колесо: hook недоступен, используется восстановление шрифта");
            None
        }
    }
}
impl Drop for WheelBlock {
    fn drop(&mut self) {
        WHEEL_WINDOW.store(std::ptr::null_mut(), std::sync::atomic::Ordering::Relaxed);
        unsafe { PostThreadMessageW(self.id, WM_QUIT, 0, 0) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Dpi(DPI_AWARENESS_CONTEXT);
impl Drop for Dpi {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}
pub struct Window {
    hwnd: HWND,
    output: HANDLE,
    rect: RECT,
    style: i32,
    focused: bool,
    registered: [bool; 2],
    ready: bool,
    capturing: bool,
    blocked: [bool; 2],
    font: CONSOLE_FONT_INFOEX,
    _wheel: Option<WheelBlock>,
    logo: Option<crate::console_bitmap::Logo>,
    _dpi: Dpi,
}
fn fixed_style(style: i32) -> i32 {
    (style | (WS_MINIMIZEBOX | WS_CLIPCHILDREN) as i32)
        & !((WS_MAXIMIZEBOX | WS_THICKFRAME | WS_VSCROLL | WS_HSCROLL) as i32)
}
impl Window {
    pub fn new(output: &std::fs::File) -> Option<Self> {
        let output = output.as_raw_handle();
        let hwnd = unsafe { GetConsoleWindow() };
        if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) } == 0 {
            log::warn!(
                "Внешний терминальный хост управляет своим окном; его разворачивание нельзя отключить через Console API"
            );
            return None;
        }
        unsafe {
            // A cross-process child must share conhost's DPI mode to avoid a process-wide reset.
            let dpi = Dpi(SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(
                hwnd,
            )));
            ShowWindow(hwnd, SW_RESTORE);
            let mut size = GetLargestConsoleWindowSize(output);
            size.X = size.X.clamp(1, 100);
            size.Y = size.Y.clamp(1, 28);
            let mut current = CONSOLE_SCREEN_BUFFER_INFO::default();
            if GetConsoleScreenBufferInfo(output, &mut current) != 0 {
                let shrink = SMALL_RECT {
                    Left: 0,
                    Top: 0,
                    Right: (current.srWindow.Right - current.srWindow.Left).min(size.X - 1),
                    Bottom: (current.srWindow.Bottom - current.srWindow.Top).min(size.Y - 1),
                };
                SetConsoleWindowInfo(output, 1, &shrink);
                SetConsoleScreenBufferSize(output, size);
                SetConsoleWindowInfo(
                    output,
                    1,
                    &SMALL_RECT {
                        Left: 0,
                        Top: 0,
                        Right: size.X - 1,
                        Bottom: size.Y - 1,
                    },
                );
            }
            let style = fixed_style(GetWindowLongW(hwnd, GWL_STYLE));
            SetWindowLongW(hwnd, GWL_STYLE, style);
            let menu = GetSystemMenu(hwnd, 0);
            EnableMenuItem(menu, SC_MAXIMIZE, MF_BYCOMMAND | MF_GRAYED);
            EnableMenuItem(menu, SC_SIZE, MF_BYCOMMAND | MF_GRAYED);
            EnableMenuItem(menu, SC_MINIMIZE, MF_BYCOMMAND | MF_ENABLED);
            ShowScrollBar(hwnd, SB_BOTH, 0);
            DrawMenuBar(hwnd);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let mut font = CONSOLE_FONT_INFOEX::default();
            font.cbSize = std::mem::size_of_val(&font) as u32;
            GetCurrentConsoleFontEx(output, 0, &mut font);
            if font.dwFontSize.X > 0 && font.dwFontSize.Y > 0 {
                let mut client = RECT {
                    left: 0,
                    top: 0,
                    right: i32::from(size.X) * i32::from(font.dwFontSize.X),
                    bottom: i32::from(size.Y) * i32::from(font.dwFontSize.Y),
                };
                if AdjustWindowRectEx(
                    &mut client,
                    style as u32,
                    0,
                    GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
                ) != 0
                {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        0,
                        0,
                        client.right - client.left,
                        client.bottom - client.top,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return None;
            }
            let mut window = Self {
                hwnd,
                output,
                rect,
                style,
                focused: false,
                registered: [false; 2],
                ready: false,
                capturing: false,
                blocked: [true; 2],
                font,
                _wheel: WheelBlock::start(hwnd),
                logo: match crate::console_bitmap::Logo::new(hwnd) {
                    Ok(logo) => Some(logo),
                    Err(error) => {
                        log::warn!(
                            "Логотип: bitmap недоступен, используются блоки терминала: {error}"
                        );
                        None
                    }
                },
                _dpi: dpi,
            };
            window.tick();
            Some(window)
        }
    }
    pub fn has_logo(&self) -> bool {
        self.logo.is_some()
    }

    pub fn logo(
        &mut self,
        buffer: &ratatui::buffer::Buffer,
        area: ratatui::layout::Rect,
        frame: Option<(&image::RgbaImage, crate::logo_art::Mode)>,
    ) -> bool {
        if let Some(logo) = &mut self.logo {
            let result = if frame.is_some() {
                logo.show_frame(buffer, area, self.font.dwFontSize, frame)
            } else {
                logo.show(buffer, area, self.font.dwFontSize)
            };
            let Err(error) = result else {
                return true;
            };
            log::warn!("Логотип: bitmap отключён после ошибки: {error}");
            self.logo = None;
        }
        false
    }
    pub fn bindings(&mut self, keys: &[String; 2], capturing: bool) {
        let blocked = blocked_keys(keys);
        if self.ready && self.capturing == capturing && self.blocked == blocked {
            return;
        }
        for (i, registered) in self.registered.iter_mut().enumerate() {
            if *registered {
                unsafe { UnregisterHotKey(std::ptr::null_mut(), 0x5250 + i as i32) };
                *registered = false;
            }
        }
        self.ready = true;
        self.focused = false;
        self.capturing = capturing;
        self.blocked = blocked;
    }
    pub fn tick(&mut self) {
        unsafe {
            let focused = self.ready && !self.capturing && GetForegroundWindow() == self.hwnd;
            if focused != self.focused {
                for (i, (mods, key)) in [
                    (MOD_NOREPEAT, u32::from(VK_F11)),
                    (MOD_ALT | MOD_NOREPEAT, u32::from(VK_RETURN)),
                ]
                .into_iter()
                .enumerate()
                {
                    let id = 0x5250 + i as i32;
                    if focused && self.blocked[i] {
                        self.registered[i] =
                            RegisterHotKey(std::ptr::null_mut(), id, mods, key) != 0;
                    } else if self.registered[i] {
                        UnregisterHotKey(std::ptr::null_mut(), id);
                        self.registered[i] = false;
                    }
                }
                self.focused = focused;
            }
            let mut mode = 0;
            if IsIconic(self.hwnd) != 0 {
                return;
            }
            let mut font = CONSOLE_FONT_INFOEX::default();
            font.cbSize = std::mem::size_of_val(&font) as u32;
            if self.font.dwFontSize.Y > 0
                && GetCurrentConsoleFontEx(self.output, 0, &mut font) != 0
                && (font.dwFontSize.X != self.font.dwFontSize.X
                    || font.dwFontSize.Y != self.font.dwFontSize.Y)
            {
                SetCurrentConsoleFontEx(self.output, 0, &self.font);
            }
            ShowScrollBar(self.hwnd, SB_BOTH, 0);
            GetConsoleDisplayMode(&mut mode);
            let mut rect = RECT::default();
            if GetWindowRect(self.hwnd, &mut rect) == 0 {
                return;
            }
            if IsZoomed(self.hwnd) != 0
                || mode & CONSOLE_FULLSCREEN != 0
                || rect.right - rect.left != self.rect.right - self.rect.left
                || rect.bottom - rect.top != self.rect.bottom - self.rect.top
            {
                SetConsoleDisplayMode(self.output, CONSOLE_WINDOWED_MODE, std::ptr::null_mut());
                ShowWindow(self.hwnd, SW_RESTORE);
                SetWindowLongW(self.hwnd, GWL_STYLE, self.style);
                SetWindowPos(
                    self.hwnd,
                    HWND_NOTOPMOST,
                    self.rect.left,
                    self.rect.top,
                    self.rect.right - self.rect.left,
                    self.rect.bottom - self.rect.top,
                    SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            } else {
                self.rect = rect;
            }
        }
    }
}
fn blocked_keys(keys: &[String; 2]) -> [bool; 2] {
    let names = keys
        .each_ref()
        .map(|s| s.to_ascii_lowercase().replace(' ', ""));
    [
        !names.iter().any(|s| s == "f11"),
        !names.iter().any(|s| s == "alt+enter" || s == "alt+return"),
    ]
}
impl Drop for Window {
    fn drop(&mut self) {
        for (i, registered) in self.registered.iter().enumerate() {
            if *registered {
                unsafe { UnregisterHotKey(std::ptr::null_mut(), 0x5250 + i as i32) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_fullscreen_key_bindings_are_not_stolen() {
        assert_eq!(
            blocked_keys(&["F11".into(), "Alt+Enter".into()]),
            [false, false]
        );
        assert_eq!(
            blocked_keys(&["Ctrl+F11".into(), "F10".into()]),
            [true, true]
        );
    }
    #[test]
    fn maximize_and_resize_styles_are_removed_without_losing_minimize() {
        let style = (WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_VSCROLL | WS_HSCROLL) as i32;
        let next = fixed_style(style);
        assert_eq!(next & (WS_MAXIMIZEBOX | WS_THICKFRAME) as i32, 0);
        assert_ne!(next & WS_MINIMIZEBOX as i32, 0);
        assert_ne!(next & WS_SYSMENU as i32, 0);
        assert_eq!(next & (WS_VSCROLL | WS_HSCROLL) as i32, 0);
        assert_ne!(fixed_style(WS_SYSMENU as i32) & WS_MINIMIZEBOX as i32, 0);
    }
}
