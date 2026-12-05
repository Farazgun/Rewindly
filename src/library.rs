use crate::{Error, config::Config};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

pub fn free_space(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let mut path = path.to_path_buf();
    while !path.exists() {
        if !path.pop() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "Папка недоступна"));
        }
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0;
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}

fn video_files(dir: &Path) -> io::Result<Vec<(SystemTime, std::path::PathBuf)>> {
    fn visit(dir: &Path, files: &mut Vec<(SystemTime, std::path::PathBuf)>) -> io::Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path())?;
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                continue;
            }
            if metadata.is_dir() {
                visit(&entry.path(), files)?;
            } else if metadata.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("mp4"))
            {
                files.push((metadata.modified()?, entry.path()));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    visit(dir, &mut files)?;
    Ok(files)
}

#[cfg(test)]
pub fn gallery(dir: &Path, replay: bool) -> io::Result<Vec<String>> {
    let mut files = video_files(dir)?;
    files.retain(|(_, path)| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("Replay ") == replay)
    });
    files.sort_unstable_by(|a, b| b.cmp(a));
    files
        .into_iter()
        .map(|(_, path)| {
            path.strip_prefix(dir)
                .map(|p| p.to_string_lossy().into_owned())
                .map_err(io::Error::other)
        })
        .collect()
}
pub fn recent(dir: &Path) -> io::Result<Vec<String>> {
    let mut files = video_files(dir)?;
    files.sort_unstable_by(|a, b| b.cmp(a));
    files
        .into_iter()
        .take(12)
        .map(|(_, path)| {
            path.strip_prefix(dir)
                .map(|p| p.to_string_lossy().into_owned())
                .map_err(io::Error::other)
        })
        .collect()
}
pub fn browse(root: &Path, folder: &Path, replay: bool) -> io::Result<(Vec<String>, usize)> {
    if folder
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(io::Error::other("Недопустимая папка"));
    }
    let path = root.join(folder);
    if path.exists() && !path.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(io::Error::other("Папка находится вне библиотеки"));
    }
    let entries = match fs::read_dir(&path) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok((
                if folder.as_os_str().is_empty() {
                    vec![]
                } else {
                    vec!["../".into()]
                },
                0,
            ));
        }
        Err(e) => return Err(e),
    };
    let mut dirs = vec![];
    let mut files = vec![];
    let mut count = 0;
    for entry in entries {
        let entry = entry?;
        let m = fs::symlink_metadata(entry.path())?;
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 || entry.file_name().to_string_lossy().starts_with('.')
        {
            continue;
        }
        let name = folder
            .join(entry.file_name())
            .to_string_lossy()
            .into_owned();
        if m.is_dir() {
            dirs.push(format!("{name}/"));
        } else if m.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
        {
            count += 1;
            if entry.file_name().to_string_lossy().starts_with("Replay ") == replay {
                files.push((m.modified()?, name));
            }
        }
    }
    dirs.sort();
    files.sort_unstable_by(|a, b| b.cmp(a));
    if !folder.as_os_str().is_empty() {
        dirs.insert(0, "../".into());
    }
    dirs.extend(files.into_iter().map(|(_, n)| n));
    Ok((dirs, count))
}

// Record ownership on successful finalization. Never expire imported or replaced files.
#[derive(Serialize, Deserialize, PartialEq)]
struct Stamp {
    modified: SystemTime,
    bytes: u64,
}
fn stamp(path: &Path) -> io::Result<Stamp> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::other("Ожидался файл записи"));
    }
    Ok(Stamp {
        modified: meta.modified()?,
        bytes: meta.len(),
    })
}
fn index_path(dir: &Path) -> io::Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    let state = std::path::PathBuf::from(
        std::env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("Нет LOCALAPPDATA"))?,
    )
    .join("Rewindly")
    .join("library");
    fs::create_dir_all(&state)?;
    let id = dir
        .canonicalize()?
        .as_os_str()
        .encode_wide()
        .fold(0xcbf29ce484222325_u64, |hash, c| {
            (hash ^ u64::from(c)).wrapping_mul(0x100000001b3)
        });
    Ok(state.join(format!("{id:016x}.json")))
}
pub fn migrate(dir: &Path) -> Result<(), Error> {
    let legacy = dir.join(".rewindly-library.json");
    if legacy.try_exists()? {
        let index = index_path(dir)?;
        let mut owned: BTreeMap<String, Stamp> = serde_json::from_slice(&fs::read(&legacy)?)?;
        if index.try_exists()? {
            owned.extend(serde_json::from_slice::<BTreeMap<String, Stamp>>(
                &fs::read(&index)?,
            )?);
        }
        write_index(&index, &owned)?;
        fs::remove_file(legacy)?;
    }
    Ok(())
}
fn write_index(index: &Path, owned: &BTreeMap<String, Stamp>) -> Result<(), Error> {
    let mut tmp = tempfile::NamedTempFile::new_in(index.parent().unwrap())?;
    serde_json::to_writer(&mut tmp, owned)?;
    tmp.as_file().sync_all()?;
    tmp.persist(index)?;
    Ok(())
}
pub fn track_recording(path: &Path, cfg: &Config) -> Result<(), Error> {
    static INDEX: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INDEX.lock().map_err(|_| "Ошибка индекса библиотеки")?;
    let parent = path.parent().ok_or("Нет папки записи")?;
    let root = crate::root().join(&cfg.output_dir);
    let dir = if path.starts_with(&root) {
        root.as_path()
    } else {
        parent
    };
    migrate(dir)?;
    let index = index_path(dir)?;
    let mut owned: BTreeMap<String, Stamp> = match fs::read(&index) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(e.into()),
    };
    let name = path.strip_prefix(dir)?.to_string_lossy().into_owned();
    owned.insert(name, stamp(path)?);
    let days = cfg
        .auto_delete_days
        .or(cfg.auto_delete.then_some(cfg.retention_days));
    owned.retain(|name, record| {
        let relative = Path::new(name);
        let file_name = relative.file_name().unwrap_or_default().to_string_lossy();
        if !(file_name.starts_with("Desktop ") || file_name.starts_with("Replay "))
            || !relative
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("mp4"))
            || !relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return false;
        }
        let path = dir.join(name);
        match stamp(&path) {
            Ok(current) if &current != record => false,
            Ok(_)
                if days.is_some_and(|days| {
                    record
                        .modified
                        .elapsed()
                        .is_ok_and(|d| d >= Duration::from_secs(u64::from(days) * 86400))
                }) && !cfg.clip_marks.get(&path).is_some_and(|mark| mark.favorite) =>
            {
                if let Err(e) = fs::remove_file(&path) {
                    log::warn!("Не удалось удалить {}: {e}", path.display());
                    true
                } else {
                    false
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            _ => true,
        }
    });
    if let Some(gb) = cfg.max_storage_gb {
        let mut files: Vec<_> = owned
            .iter()
            .map(|(name, stamp)| (stamp.modified, name.clone(), stamp.bytes))
            .collect();
        files.sort();
        let mut total: u64 = files.iter().map(|v| v.2).sum();
        let max = (f64::from(gb) * 1_000_000_000.0) as u64;
        for (_, name, bytes) in files {
            if total <= max {
                break;
            }
            let candidate = dir.join(&name);
            if cfg.clip_marks.get(&candidate).is_some_and(|m| m.favorite) {
                continue;
            }
            if stamp(&candidate).ok().as_ref() != owned.get(&name) {
                continue;
            }
            if fs::remove_file(&candidate).is_ok() {
                owned.remove(&name);
                total = total.saturating_sub(bytes);
            }
        }
    }
    write_index(&index, &owned)
}
#[cfg(test)]
mod tests {
    #[test]
    fn folders_are_browsed_one_level_at_a_time() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("Game"))?;
        std::fs::write(dir.path().join("Desktop root.mp4"), b"x")?;
        std::fs::write(dir.path().join("Game/Desktop clip.mp4"), b"x")?;
        std::fs::write(dir.path().join("Game/Replay clip.mp4"), b"x")?;
        let (root, count) = super::browse(dir.path(), std::path::Path::new(""), false)?;
        assert_eq!(count, 1);
        assert_eq!(root, ["Game/", "Desktop root.mp4"]);
        let (files, count) = super::browse(dir.path(), std::path::Path::new("Game"), true)?;
        assert_eq!(count, 2);
        assert_eq!(files[0], "../");
        assert!(files[1].ends_with("Replay clip.mp4"));
        assert_eq!(files.len(), 2);
        assert!(super::browse(dir.path(), std::path::Path::new("../"), false).is_err());
        Ok(())
    }
    use super::*;
    use std::fs::File;

    #[test]
    fn gallery_and_storage_include_game_subfolders() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let game = dir.path().join("Counter-Strike 2");
        fs::create_dir(&game)?;
        let recording = game.join("Desktop old.mp4");
        let replay = game.join("Replay new.mp4");
        fs::write(&recording, [0; 20])?;
        fs::write(&replay, [0; 20])?;
        assert_eq!(
            gallery(dir.path(), false)?,
            [std::path::Path::new("Counter-Strike 2")
                .join("Desktop old.mp4")
                .to_string_lossy()]
        );
        let mut cfg = Config {
            output_dir: dir.path().display().to_string(),
            ..Config::default()
        };
        track_recording(&recording, &cfg)?;
        cfg.max_storage_gb = Some(0.000000025);
        track_recording(&replay, &cfg)?;
        assert!(!recording.exists());
        assert!(replay.exists());
        Ok(())
    }

    #[test]
    fn storage_limit_removes_oldest_but_preserves_favorite() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("Desktop old.mp4");
        let favorite = dir.path().join("Desktop favorite.mp4");
        let new = dir.path().join("Replay new.mp4");
        let mut cfg = Config::default();
        for (path, age) in [(&old, 3), (&favorite, 2), (&new, 1)] {
            fs::write(path, b"1234567890")?;
            File::options()
                .write(true)
                .open(path)?
                .set_modified(SystemTime::now() - Duration::from_secs(age))?;
            track_recording(path, &cfg)?;
        }
        cfg.clip_marks.insert(
            favorite.clone(),
            crate::config::ClipMark {
                created: SystemTime::now(),
                favorite: true,
                trashed: false,
            },
        );
        cfg.max_storage_gb = Some(0.000000021);
        track_recording(&new, &cfg)?;
        assert!(!old.exists());
        assert!(favorite.exists() && new.exists());
        Ok(())
    }

    #[test]
    fn gallery_filters_tabs_and_orders_by_modified_time() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let now = SystemTime::now();
        for (name, age) in [
            ("Desktop old.mp4", 4),
            ("Desktop new.MP4", 1),
            ("Replay one.mp4", 3),
            (".tmp.mp4", 0),
            ("notes.txt", 0),
        ] {
            File::create(dir.path().join(name))?.set_modified(now - Duration::from_secs(age))?;
        }
        assert_eq!(
            gallery(dir.path(), false)?,
            ["Desktop new.MP4", "Desktop old.mp4"]
        );
        assert_eq!(gallery(dir.path(), true)?, ["Replay one.mp4"]);
        Ok(())
    }
    #[test]
    fn expires_only_owned_unchanged_recordings() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let mut cfg = Config {
            retention_days: 1,
            ..Config::default()
        };
        let old = SystemTime::now() - Duration::from_secs(2 * 86400);
        let expired = dir.path().join("Desktop expired.mp4");
        let imported = dir.path().join("Desktop imported.mp4");
        let replaced = dir.path().join("Desktop replaced.mp4");
        for path in [&expired, &imported, &replaced] {
            File::create(path)?.set_modified(old)?;
        }
        track_recording(&expired, &cfg)?;
        track_recording(&replaced, &cfg)?;
        fs::write(&replaced, b"replacement")?;
        let new = dir.path().join("Desktop new.mp4");
        File::create(&new)?;
        cfg.auto_delete = true;
        track_recording(&new, &cfg)?;
        assert!(!expired.exists());
        assert!(imported.exists() && replaced.exists() && new.exists());
        Ok(())
    }
}
