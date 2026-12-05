#![windows_subsystem = "windows"]
mod bundled;
mod cache;
mod cloud;
mod console;
mod console_bitmap;
mod console_window;
mod i18n;
mod logo_art;
mod metrics;
mod startup;
mod terminal_ui;
mod theme;
mod tray;
#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static ALLOC: jemallocator::Jemalloc = jemallocator::Jemalloc;
mod audio;
mod com;
mod config;
mod destinations;
mod encoder;
mod hotkeys;
mod library;
mod notifications;
mod nvenc;
mod overlay;
mod recorder;
mod replay;
mod session;
mod singleton;

mod ui;
use std::time::Instant;
type Error = Box<dyn std::error::Error + Send + Sync>;
fn root() -> &'static std::path::Path {
    static ROOT: std::sync::LazyLock<std::path::PathBuf> = std::sync::LazyLock::new(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_else(|| std::path::PathBuf::from("."))
    });
    &ROOT
}
enum Event {
    Eof,
    Open,
    TrayRecord,
    RecordKey,
    CopyPath,
    ReplayKey(Instant),
    SaveReplay(Instant, std::path::PathBuf),
    Started(Instant),
    ReplaySaved(String),
    Picked(&'static str, Option<std::path::PathBuf>),
    LogoLoaded(Result<logo_art::Loaded, String>),
    Status(String),
    Notice(String),
    Finished(Result<Option<String>, String>),
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--console") {
        let _ = console::frontend();
        return;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--upload")) {
        let _ = notifications::init_log();
        let result = std::env::args_os()
            .nth(2)
            .ok_or_else(|| "Не указан файл".to_string())
            .and_then(|p| {
                let args: Vec<_> = std::env::args().collect();
                let service = args
                    .iter()
                    .position(|s| s == "--service")
                    .and_then(|i| args.get(i + 1));
                cloud::upload(&std::path::PathBuf::from(p), service.map(String::as_str))
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            log::error!("Загрузка: {e}");
        }
        return;
    }
    let _instance = match singleton::Instance::acquire() {
        Ok(Some(instance)) => instance,
        Ok(None) => {
            rfd::MessageDialog::new()
                .set_title("Rewindly")
                .set_description("Rewindly уже запущен. Откройте его через системный трей.")
                .show();
            return;
        }
        Err(e) => {
            rfd::MessageDialog::new()
                .set_title("Rewindly")
                .set_description(e.to_string())
                .show();
            return;
        }
    };
    if let Err(e) = notifications::init_log().and_then(|_| {
        std::thread::spawn(|| {
            use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind};
            let result = (|| -> windows::core::Result<_> {
                let _apartment = com::Apartment::init()?;
                let request = GraphicsCaptureAccess::RequestAccessAsync(
                    GraphicsCaptureAccessKind::Borderless,
                )?;
                while request.Status()?.0 == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                request.GetResults()
            })();
            match result {
                Ok(status) => log::info!("Доступ к захвату без рамки: {status:?}"),
                Err(error) => log::warn!("Доступ к захвату без рамки не получен: {error}"),
            }
        });
        ui::run()
    }) {
        log::error!("Rewindly: {e}");
    }
}
