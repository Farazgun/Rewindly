use crate::Error;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, MouseButton, MouseEventKind,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Write},
    num::NonZeroIsize,
    os::windows::io::{AsHandle, AsRawHandle},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    System::{Console::*, LibraryLoader::GetModuleHandleW},
    UI::WindowsAndMessaging::*,
};
use winit::raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct View {
    pub language: String,
    pub colors: [[u8; 3]; 2],
    pub angle: f32,
    pub gradient: bool,
    pub text_color: [u8; 3],
    pub hardware: Vec<crate::metrics::Metric>,
    pub home: Option<Home>,
    pub hotkeys: [String; 2],
    pub files: Vec<(String, String, String)>,
    pub page: String,
    pub gallery_tab: Option<usize>,
    pub rows: Vec<String>,
    pub selected: usize,
    pub message: String,
    pub status: String,
    pub accent: String,
    pub show_logo: bool,
    pub rounded_borders: bool,
    pub editing: bool,
    pub binding: bool,
    pub logo_art_width: usize,
    pub logo_mode: crate::logo_art::Mode,
    #[serde(with = "crate::logo_art::wire")]
    pub custom_logo_art: Option<Vec<crate::logo_art::StyledChar>>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Home {
    pub video: String,
    pub seconds: u32,
    pub recording: bool,
    pub replay_enabled: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Action {
    Theme(usize),
    Home,
    Back,
    Gallery,
    Settings,
    Record,
    Replay,
    RecordKey,
    ReplayKey,
    Hide,
    Row(usize),
    Tab(usize),
    Open(String),
}
#[derive(Serialize, Deserialize)]
pub enum Input {
    Owner(DialogOwner),
    Terminal(Event),
    Click(Action),
}
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct DialogOwner(NonZeroIsize);

impl HasWindowHandle for DialogOwner {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = std::ptr::without_provenance_mut(self.0.get() as usize);
        if unsafe { IsWindow(hwnd) } == 0 {
            return Err(HandleError::Unavailable);
        }
        let raw = RawWindowHandle::Win32(Win32WindowHandle::new(self.0));
        // The console process reports its window handle before forwarding any user input.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}
#[derive(Serialize, Deserialize)]
enum Request {
    Draw(Box<View>),
    Logo(Option<std::sync::Arc<crate::logo_art::Animation>>),
    Open,
}
fn write_message(writer: &mut impl Write, value: &impl Serialize) -> Result<(), Error> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}
pub struct Console {
    child: Child,
    keys: mpsc::Receiver<Input>,
    dialog_owner: Option<DialogOwner>,
    last: Option<View>,
    animation: Option<std::sync::Arc<crate::logo_art::Animation>>,
    requests: Option<mpsc::SyncSender<Request>>,
    writer: Option<thread::JoinHandle<()>>,
    reader: Option<thread::JoinHandle<()>>,
}
impl Console {
    pub fn open() -> Result<Self, Error> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--console")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = child
            .stdout
            .take()
            .ok_or("Не удалось открыть канал консоли")?;
        let (tx, keys) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(k) = serde_json::from_str(&line)
                    && tx.send(k).is_err()
                {
                    break;
                }
            }
        });
        let pipe = child
            .stdin
            .take()
            .ok_or("Не удалось открыть канал отрисовки")?;
        let mut pipe = BufWriter::with_capacity(64 * 1024, pipe);
        let (requests, pending) = mpsc::sync_channel(2);
        let writer = thread::spawn(move || {
            for request in pending {
                if write_message(&mut pipe, &request).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            keys,
            dialog_owner: None,
            last: None,
            animation: None,
            requests: Some(requests),
            writer: Some(writer),
            reader: Some(reader),
        })
    }
    pub fn key(&mut self) -> Option<Input> {
        loop {
            match self.keys.try_recv().ok()? {
                Input::Owner(owner) => self.dialog_owner = Some(owner),
                input => return Some(input),
            }
        }
    }
    pub fn dialog_owner(&self) -> Option<DialogOwner> {
        self.dialog_owner
    }
    pub fn closed(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_some()
    }
    fn send(&mut self, req: Request) -> io::Result<()> {
        self.requests
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Консоль закрыта"))?
            .try_send(req)
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => io::Error::from(io::ErrorKind::WouldBlock),
                mpsc::TrySendError::Disconnected(_) => io::Error::from(io::ErrorKind::BrokenPipe),
            })
    }

    pub fn show(&mut self) -> io::Result<()> {
        self.send(Request::Open)
    }
    pub fn update(
        &mut self,
        view: View,
        animation: Option<&std::sync::Arc<crate::logo_art::Animation>>,
    ) -> io::Result<()> {
        let same = match (&self.animation, animation) {
            (None, None) => true,
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        };
        if !same {
            match self.send(Request::Logo(animation.cloned())) {
                Ok(()) => self.animation = animation.cloned(),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        if self.last.as_ref() != Some(&view) {
            match self.send(Request::Draw(Box::new(view.clone()))) {
                Ok(()) => self.last = Some(view),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
impl Drop for Console {
    fn drop(&mut self) {
        self.requests.take();
        if self.writer.as_ref().is_some_and(|w| !w.is_finished()) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        if let Some(w) = self.writer.take() {
            let _ = w.join();
        }
        if let Some(w) = self.reader.take() {
            let _ = w.join();
        }
    }
}

pub fn frontend() -> Result<(), Error> {
    let input = File::from(io::stdin().as_handle().try_clone_to_owned()?);
    let mut output = BufWriter::with_capacity(
        16 * 1024,
        File::from(io::stdout().as_handle().try_clone_to_owned()?),
    );
    unsafe {
        if AllocConsole() == 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    let cin = OpenOptions::new().read(true).write(true).open("CONIN$")?;
    let mut cout = OpenOptions::new().read(true).write(true).open("CONOUT$")?;
    unsafe {
        SetStdHandle(STD_INPUT_HANDLE, cin.as_raw_handle());
        SetStdHandle(STD_OUTPUT_HANDLE, cout.as_raw_handle());
        SetStdHandle(STD_ERROR_HANDLE, cout.as_raw_handle());
        let mut font = CONSOLE_FONT_INFOEX::default();
        font.cbSize = std::mem::size_of_val(&font) as u32;
        if GetCurrentConsoleFontEx(cout.as_raw_handle(), 0, &mut font) != 0 {
            font.dwFontSize.Y = 20;
            font.dwFontSize.X = 0;
            font.FaceName = [0; 32];
            for (dest, ch) in font.FaceName.iter_mut().zip("Consolas".encode_utf16()) {
                *dest = ch;
            }
            SetCurrentConsoleFontEx(cout.as_raw_handle(), 0, &font);
        }
        SetConsoleTitleW(windows::core::w!("Rewindly").as_ptr());
        let hwnd = GetConsoleWindow();
        let icon = LoadIconW(
            GetModuleHandleW(std::ptr::null()),
            std::ptr::without_provenance(1),
        );
        for size in [ICON_SMALL, ICON_BIG] {
            SendMessageW(hwnd, WM_SETICON, size as usize, icon as isize);
        }
        if let Some(hwnd) = NonZeroIsize::new(hwnd as isize) {
            write_message(&mut output, &Input::Owner(DialogOwner(hwnd)))?;
        }
    }
    let mut window = crate::console_window::Window::new(&cout);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(input).lines().map_while(Result::ok) {
            match serde_json::from_str::<Request>(&line) {
                Ok(req) => {
                    if tx.send(req).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let mut terminal = ratatui::init();
    // Crossterm reads native console events; VT input turns special keys into escape sequences.
    let mut mode = 0;
    if unsafe { GetConsoleMode(cin.as_raw_handle(), &mut mode) } == 0
        || unsafe {
            SetConsoleMode(
                cin.as_raw_handle(),
                (mode | ENABLE_EXTENDED_FLAGS)
                    & !(ENABLE_VIRTUAL_TERMINAL_INPUT
                        | ENABLE_QUICK_EDIT_MODE
                        | ENABLE_INSERT_MODE),
            )
        } == 0
    {
        let error = io::Error::last_os_error();
        ratatui::restore();
        return Err(error.into());
    }
    if let Err(error) = crossterm::execute!(cout, EnableBracketedPaste, EnableMouseCapture) {
        let _ = crossterm::execute!(cout, DisableBracketedPaste, DisableMouseCapture);
        ratatui::restore();
        return Err(error.into());
    }
    let result = (|| -> Result<(), Error> {
        let mut current: Option<Box<View>> = None;
        let mut animation: Option<crate::logo_art::Player> = None;
        let mut logo_background: Option<(ratatui::buffer::Buffer, ratatui::layout::Rect)> = None;
        let mut paste_hotkey = false;
        let mut targets = Vec::new();
        let mut hover = None;
        let mut dirty = true;
        let mut last_window_tick = std::time::Instant::now() - Duration::from_secs(1);
        loop {
            if last_window_tick.elapsed() >= Duration::from_millis(100)
                && let Some(window) = &mut window
            {
                window.tick();
                last_window_tick = std::time::Instant::now();
            }
            loop {
                match rx.try_recv() {
                    Ok(Request::Logo(logo)) => {
                        animation =
                            logo.and_then(|logo| match crate::logo_art::Player::new(logo) {
                                Ok(player) => Some(player),
                                Err(error) => {
                                    log::warn!("GIF: {error}");
                                    None
                                }
                            });
                        dirty = true;
                    }
                    Ok(Request::Draw(v)) => {
                        dirty = true;
                        if current
                            .as_ref()
                            .is_some_and(|previous| previous.page != v.page)
                        {
                            hover = None;
                        }
                        if let Some(window) = &mut window {
                            window.bindings(&v.hotkeys, v.editing || v.binding);
                        }
                        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                            MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
                        };
                        if v.editing && !paste_hotkey {
                            paste_hotkey = unsafe {
                                RegisterHotKey(
                                    std::ptr::null_mut(),
                                    0x5245,
                                    MOD_CONTROL | MOD_NOREPEAT,
                                    u32::from(b'V'),
                                ) != 0
                            };
                        } else if !v.editing && paste_hotkey {
                            unsafe {
                                UnregisterHotKey(std::ptr::null_mut(), 0x5245);
                            }
                            paste_hotkey = false;
                        }
                        current = Some(v);
                    }
                    Ok(Request::Open) => unsafe {
                        dirty = true;
                        let hwnd = GetConsoleWindow();
                        ShowWindow(hwnd, SW_RESTORE);
                        SetForegroundWindow(hwnd);
                    },
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(_) => return Ok(()),
                }
            }
            {
                let mut msg = MSG::default();
                while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0
                {
                    if msg.message == WM_QUIT {
                        return Ok(());
                    }
                    if msg.message == WM_HOTKEY && msg.wParam == 0x5245 && paste_hotkey {
                        match arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.get_text())
                        {
                            Ok(text) => {
                                write_message(&mut output, &Input::Terminal(Event::Paste(text)))?;
                            }
                            Err(e) => log::warn!("Буфер обмена: {e}"),
                        }
                    } else {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
            }
            let native = window.as_ref().is_some_and(|window| window.has_logo());
            let mut raster = None;
            let mut failed_animation = false;
            if let (Some(player), Some(view)) = (&mut animation, &mut current)
                && view.show_logo
                && view.logo_mode != crate::logo_art::Mode::Standard
            {
                match player.frame(dirty, std::time::Instant::now()) {
                    Ok(Some(frame)) if native => raster = Some((frame, view.logo_mode)),
                    Ok(Some(frame)) => {
                        let (width, art) = crate::logo_art::preview(frame, view.logo_mode);
                        view.logo_art_width = width;
                        view.custom_logo_art = Some(art);
                        dirty = true;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        log::warn!("GIF: {error}");
                        failed_animation = true;
                        dirty = true;
                    }
                }
            }
            if dirty && let Some(view) = &current {
                let mut font = CONSOLE_FONT_INFOEX::default();
                font.cbSize = std::mem::size_of_val(&font) as u32;
                let aspect =
                    if unsafe { GetCurrentConsoleFontEx(cout.as_raw_handle(), 0, &mut font) } != 0
                        && font.dwFontSize.Y > 0
                        && font.dwFontSize.X > 0
                    {
                        f32::from(font.dwFontSize.X) / f32::from(font.dwFontSize.Y)
                    } else {
                        0.5
                    };
                let mut logo = ratatui::layout::Rect::default();
                let frame = terminal.draw(|f| {
                    (targets, logo) = crate::terminal_ui::draw_with_cell(
                        f,
                        view,
                        hover,
                        aspect,
                        raster.is_some(),
                    );
                })?;
                logo_background = raster.is_some().then(|| (frame.buffer.clone(), logo));
                dirty = window.as_mut().is_some_and(|window| {
                    !window.logo(frame.buffer, logo, raster) && raster.is_some()
                });
            } else if let (Some(raster), Some((buffer, area)), Some(window)) =
                (raster, &logo_background, &mut window)
            {
                dirty = !window.logo(buffer, *area, Some(raster));
            }
            if failed_animation {
                animation = None;
            }
            if event::poll(Duration::from_millis(10))? {
                for _ in 0..128 {
                    let input = event::read()?;
                    let input = match input {
                        Event::Mouse(mouse) if mouse.kind == MouseEventKind::Moved => {
                            let next =
                                Some(ratatui::layout::Position::new(mouse.column, mouse.row));
                            dirty |= hover != next;
                            hover = next;
                            None
                        }
                        Event::Mouse(mouse)
                            if mouse.kind == MouseEventKind::Down(MouseButton::Left) =>
                        {
                            crate::terminal_ui::hit(&targets, mouse.column, mouse.row)
                                .map(Input::Click)
                        }
                        Event::Resize(_, _) => {
                            dirty = true;
                            None
                        }
                        Event::Key(_) | Event::Paste(_) => {
                            dirty |= hover.is_some();
                            hover = None;
                            Some(Input::Terminal(input))
                        }
                        _ => None,
                    };
                    if let Some(input) = input {
                        write_message(&mut output, &input)?;
                    }
                    if !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
        }
    })();
    let _ = crossterm::execute!(cout, DisableBracketedPaste, DisableMouseCapture);
    ratatui::restore();
    unsafe {
        ShowWindow(GetConsoleWindow(), SW_HIDE);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opens file and folder dialogs on the Windows desktop"]
    fn native_pickers_open_above_the_owner() -> Result<(), Error> {
        let owner = unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                windows_sys::w!("Rewindly picker test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                80,
                80,
                640,
                480,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        let handle =
            DialogOwner(NonZeroIsize::new(owner as isize).ok_or("Test owner window unavailable")?);
        let result = (|| -> Result<(), Error> {
            for (folder, title) in [
                (false, "Rewindly file picker test"),
                (true, "Rewindly folder picker test"),
            ] {
                let fixture = tempfile::tempdir()?;
                let directory = fixture.path().to_owned();
                let picker = thread::spawn(move || {
                    let dialog = rfd::FileDialog::new()
                        .set_title(title)
                        .set_directory(directory)
                        .set_parent(&handle);
                    if folder {
                        dialog.pick_folder()
                    } else {
                        dialog.pick_file()
                    }
                });
                let title: Vec<_> = title.encode_utf16().chain([0]).collect();
                let start = std::time::Instant::now();
                let dialog = loop {
                    let mut msg = MSG::default();
                    while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) }
                        != 0
                    {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    let dialog = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
                    let mut pid = 0;
                    if !dialog.is_null()
                        && unsafe { GetWindowThreadProcessId(dialog, &mut pid) } != 0
                        && pid == std::process::id()
                        && unsafe { IsWindowVisible(dialog) } != 0
                    {
                        break dialog;
                    }
                    if start.elapsed() > Duration::from_secs(8) || picker.is_finished() {
                        return Err("The native picker did not become visible".into());
                    }
                    thread::sleep(Duration::from_millis(10));
                };
                let actual_owner = unsafe { GetWindow(dialog, GW_OWNER) };
                let mut below = unsafe { GetWindow(dialog, GW_HWNDNEXT) };
                while !below.is_null() && below != owner {
                    below = unsafe { GetWindow(below, GW_HWNDNEXT) };
                }
                let closed = unsafe { PostMessageW(dialog, WM_CLOSE, 0, 0) };
                assert_ne!(closed, 0);
                let closing = std::time::Instant::now();
                while !picker.is_finished() {
                    let mut msg = MSG::default();
                    while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) }
                        != 0
                    {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    if closing.elapsed() > Duration::from_secs(5) {
                        return Err("The test picker did not close".into());
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(picker.join().unwrap().is_none());
                assert_eq!(actual_owner, owner);
                assert_eq!(below, owner);
                println!(
                    "{} picker shown above its owner",
                    if folder { "Folder" } else { "File" }
                );
            }
            Ok(())
        })();
        unsafe {
            DestroyWindow(owner);
        }
        result
    }
    #[derive(Default)]
    struct Sink {
        bytes: Vec<u8>,
        writes: usize,
    }
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn complete_messages_are_flushed_in_one_pipe_write() -> Result<(), Error> {
        let input = Input::Click(Action::Settings);
        let mut raw = Sink::default();
        serde_json::to_writer(&mut raw, &input)?;
        let mut buffered = BufWriter::with_capacity(16 * 1024, Sink::default());
        write_message(&mut buffered, &input)?;
        assert_eq!(buffered.get_ref().writes, 1);
        assert!(raw.writes > buffered.get_ref().writes);
        assert_eq!(buffered.get_ref().bytes.last(), Some(&b'\n'));
        assert!(matches!(
            serde_json::from_slice::<Input>(&buffered.get_ref().bytes)?,
            Input::Click(Action::Settings)
        ));
        Ok(())
    }
}
