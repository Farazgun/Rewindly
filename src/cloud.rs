use crate::{Error, config::Config};
use std::{fs::File, path::Path, time::Duration};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};
const KEY: &str = r"Software\Classes\*\shell\RewindlyUpload";
pub fn install_context_menu() -> Result<(), Error> {
    let exe = std::env::current_exe()?;
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = root.create_subkey(KEY)?;
    key.set_value("", &"Загрузить в Rewindly")?;
    let icon = exe.with_file_name("LogoRewindly.ico");
    let icon = if icon.is_file() { icon } else { exe.clone() };
    key.set_value("Icon", &icon.to_string_lossy().to_string())?;
    let (command, _) = key.create_subkey("command")?;
    command.set_value("", &format!("\"{}\" --upload \"%1\"", exe.display()))?;
    let _ = root
        .delete_subkey_all(r"Software\Classes\SystemFileAssociations\video\shell\RewindlyUpload");
    log::info!("Контекстное меню установлено в реестр");
    Ok(())
}
pub fn uninstall_context_menu() -> Result<(), Error> {
    let root = RegKey::predef(HKEY_CURRENT_USER);
    match root.delete_subkey_all(KEY) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn transfer(path: &Path, cfg: &Config, service: &str) -> Result<String, Error> {
    if !matches!(service, "Gofile" | "Filebin" | "Custom") {
        return Err("Сервис недоступен. Выберите Gofile, Filebin или Custom".into());
    }
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let name = path
        .file_name()
        .ok_or("Нет имени файла")?
        .to_string_lossy()
        .to_string();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()?;
    let mut filebin_link = None;
    let response = if service == "Filebin" {
        let bin = format!(
            "rewindly{:x}{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        );
        let mut url = reqwest::Url::parse("https://filebin.net/")?;
        url.path_segments_mut()
            .map_err(|_| "Некорректный адрес Filebin")?
            .push(&bin)
            .push(&name);
        filebin_link = Some(format!("https://filebin.net/{bin}"));
        client
            .post(url)
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", size)
            .body(reqwest::blocking::Body::new(file))
            .send()?
    } else {
        let (url, field) = if service == "Gofile" {
            ("https://upload.gofile.io/uploadfile", "file")
        } else {
            if cfg.cloud_field.trim().is_empty() {
                return Err("Укажите поле файла для Custom".into());
            }
            let url = reqwest::Url::parse(&cfg.cloud_url)?;
            if !matches!(url.scheme(), "http" | "https") {
                return Err("URL API должен начинаться с http:// или https://".into());
            }
            (cfg.cloud_url.as_str(), cfg.cloud_field.as_str())
        };
        let part =
            reqwest::blocking::multipart::Part::reader_with_length(file, size).file_name(name);
        let form = reqwest::blocking::multipart::Form::new().part(field.to_owned(), part);
        client.post(url).multipart(form).send()?
    };
    let status = response.status();
    log::info!("{service}: HTTP {status}");
    let body = response
        .text()
        .map_err(|e| format!("{service}: HTTP {status}, ошибка чтения ответа: {e}"))?;
    let mut diagnostic = serde_json::from_str::<serde_json::Value>(&body).ok();
    if let Some(data) = diagnostic
        .as_mut()
        .and_then(|v| v.get_mut("data"))
        .and_then(serde_json::Value::as_object_mut)
    {
        data.remove("guestToken");
    }
    log::debug!(
        "{service}: ответ {}",
        diagnostic.map_or_else(
            || body.chars().take(2000).collect::<String>(),
            |v| v.to_string()
        )
    );
    if !status.is_success() {
        return Err(format!(
            "{service}: HTTP {status}: {}",
            body.chars().take(500).collect::<String>()
        )
        .into());
    }
    let link = if let Some(link) = filebin_link {
        link
    } else if service == "Gofile" {
        let json: serde_json::Value = serde_json::from_str(&body)?;
        if json["status"] != "ok" {
            return Err(format!("Gofile: {}", json["status"]).into());
        }
        json["data"]["downloadPage"]
            .as_str()
            .ok_or("Gofile не вернул ссылку")?
            .to_owned()
    } else {
        body.trim().to_owned()
    };
    let url = reqwest::Url::parse(&link).map_err(|_| {
        format!(
            "{service}: HTTP {status}, некорректный ответ: {}",
            body.chars().take(300).collect::<String>()
        )
    })?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err("Некорректная ссылка".into());
    }
    log::info!("{service}: ссылка {link}");
    Ok(link)
}
pub fn upload(path: &Path, service: Option<&str>) -> Result<(), Error> {
    let mut cfg = Config::load()?;
    if let Some(service) = service {
        cfg.cloud_service = service.to_owned();
    }
    let path = path.to_owned();
    let notify = cfg.notify_upload;
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = upload_link(&path, &cfg).map_err(|e| e.to_string());
        let _ = tx.send(result);
    });
    let result = if notify {
        match crate::overlay::upload_progress(&rx) {
            Ok(result) => result,
            Err(error) => {
                log::warn!("Уведомление загрузки: {error}");
                rx.recv()?
            }
        }
    } else {
        rx.recv()?
    };
    worker.join().map_err(|_| "Сбой загрузки")?;
    result.map(|_| ()).map_err(Into::into)
}
fn upload_link(path: &Path, cfg: &Config) -> Result<String, Error> {
    let link = transfer(path, cfg, &cfg.cloud_service)?;
    arboard::Clipboard::new()?.set_text(&link)?;
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "отправляет C:/test.mp4 во внешние сервисы"]
    fn real_cloud_services() -> Result<(), Error> {
        let report = std::fs::File::create(crate::root().join("target/cloud-http.log"))?;
        let _ = env_logger::Builder::new()
            .filter_level(log::LevelFilter::Debug)
            .filter_module("reqwest", log::LevelFilter::Off)
            .filter_module("hyper", log::LevelFilter::Off)
            .filter_module("rustls", log::LevelFilter::Off)
            .target(env_logger::Target::Pipe(Box::new(report)))
            .try_init();
        let mut rows = Vec::new();
        for service in ["Gofile", "Filebin"] {
            let result = transfer(Path::new("C:/test.mp4"), &Config::default(), service)
                .map_err(|e| e.to_string());
            println!("{service}: {result:?}");
            rows.push(serde_json::json!({"service":service,"result":result}));
            std::fs::write(
                crate::root().join("target/cloud-results.json"),
                serde_json::to_vec_pretty(&rows)?,
            )?;
        }
        Ok(())
    }
    #[test]
    fn removed_services_fail_before_opening_file() {
        for service in ["Catbox", "Litterbox", "Savedly", "TmpBox", "unknown"] {
            let error = transfer(Path::new("missing"), &Config::default(), service).unwrap_err();
            assert!(error.to_string().contains("Сервис недоступен"));
        }
    }

    #[test]
    #[ignore = "отправляет созданный тестовый файл в Gofile"]
    fn gofile_upload_and_copy() -> Result<(), Error> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), vec![0u8; 1024 * 1024])?;
        let cfg = Config::default();
        let link = transfer(file.path(), &cfg, "Gofile")?;
        println!("Gofile HTTP 200: {link}");
        arboard::Clipboard::new()?.set_text(&link)?;
        assert_eq!(arboard::Clipboard::new()?.get_text()?, link);
        crate::overlay::upload_notice()?;
        Ok(())
    }
}
