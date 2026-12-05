use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{RwLock, mpsc},
    thread,
    time::Duration,
};
use steam_vdf_parser::{parse_appinfo, parse_text};
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

fn known_game(process: &str) -> Option<&'static str> {
    let process = process.to_ascii_lowercase();
    Some(match process.as_str() {
        "cs2.exe" | "csgo.exe" => "Counter-Strike 2",
        "valorant-win64-shipping.exe" => "Valorant",
        "robloxplayerbeta.exe" => "Roblox",
        "fortniteclient-win64-shipping.exe" => "Fortnite",
        "gta5.exe" | "gta5_enhanced.exe" => "Grand Theft Auto V",
        "dota2.exe" => "Dota 2",
        "discovery.exe" | "discovery-d.exe" | "discovery-e.exe" => "THE FINALS",
        _ => return None,
    })
}

fn folder(title: &str) -> String {
    let title: String = title
        .chars()
        .take(80)
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let title = title.trim_matches([' ', '.']);
    let reserved = title.split('.').next().unwrap_or("").to_ascii_uppercase();
    if title.is_empty() {
        "Desktop".into()
    } else if matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (reserved.len() == 4
            && (reserved.starts_with("COM") || reserved.starts_with("LPT"))
            && matches!(reserved.as_bytes()[3], b'1'..=b'9'))
    {
        format!("_{title}")
    } else {
        title.into()
    }
}

#[derive(Debug)]
struct Game {
    directory: PathBuf,
    title: String,
}

static GAMES: RwLock<Vec<Game>> = RwLock::new(Vec::new());

pub struct Catalog(mpsc::Sender<()>, Option<thread::JoinHandle<()>>);

impl Catalog {
    pub fn start() -> Self {
        let (stop, ending) = mpsc::channel();
        let worker = thread::spawn(move || {
            loop {
                let games = installed_games();
                log::debug!("Game catalog: {} installed games", games.len());
                if let Ok(mut catalog) = GAMES.write() {
                    *catalog = games;
                }
                if !matches!(
                    ending.recv_timeout(Duration::from_secs(60)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self(stop, Some(worker))
    }
}

impl Drop for Catalog {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(worker) = self.1.take() {
            let _ = worker.join();
        }
    }
}

fn read(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

fn text(path: &Path) -> Option<String> {
    String::from_utf8(read(path, 1024 * 1024)?).ok()
}

fn steam_games(root: &Path, games: &mut Vec<Game>) {
    let mut libraries = vec![root.to_path_buf()];
    if let Some(contents) = text(&root.join("steamapps/libraryfolders.vdf"))
        && let Ok(vdf) = parse_text(&contents)
        && let Some(entries) = vdf.as_obj()
    {
        for (index, entry) in entries.iter() {
            if index.parse::<u32>().is_ok()
                && let Some(path) = entry.get_str(&["path"]).or_else(|| entry.as_str())
            {
                libraries.push(PathBuf::from(path));
            }
        }
    }
    libraries.sort_by_key(|path| path.as_os_str().to_ascii_lowercase());
    libraries.dedup_by(|a, b| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()));
    let mut installed = Vec::new();
    for library in libraries {
        let steamapps = library.join("steamapps");
        for entry in fs::read_dir(&steamapps).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("appmanifest_")
                && name.ends_with(".acf")
                && let Some(contents) = text(&entry.path())
                && let Ok(vdf) = parse_text(&contents)
                && let (Some(id), Some(name), Some(directory)) = (
                    vdf.get_str(&["appid"])
                        .and_then(|id| id.parse::<u32>().ok()),
                    vdf.get_str(&["name"]),
                    vdf.get_str(&["installdir"]),
                )
                && Path::new(directory).components().count() == 1
                && matches!(
                    Path::new(directory).components().next(),
                    Some(std::path::Component::Normal(_))
                )
                && !directory.contains(['/', '\\', ':'])
            {
                installed.push((
                    id,
                    Game {
                        directory: steamapps.join("common").join(directory),
                        title: name.into(),
                    },
                ));
            }
        }
    }
    if installed.is_empty() {
        return;
    }
    let mut game_ids = HashSet::new();
    if let Some(bytes) = read(&root.join("appcache/appinfo.vdf"), 64 * 1024 * 1024) {
        match steam_types(&bytes, &installed.iter().map(|(id, _)| *id).collect()) {
            Some(ids) => game_ids.extend(ids),
            None => log::debug!("Steam game types: unsupported or incomplete appinfo cache"),
        }
    }
    // v42 stores game/application types in the shard index, without decoding the VDF payload.
    for entry in fs::read_dir(root.join("appcache/appinfo"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if entry.file_name().to_string_lossy().starts_with("appinfo_")
            && let Some(bytes) = read(&entry.path(), 64 * 1024 * 1024)
            && let Some(ids) = shard_games(&bytes)
        {
            game_ids.extend(ids);
        }
    }
    games.extend(installed.into_iter().filter_map(|(id, game)| {
        (game_ids.contains(&id) && game.directory.is_dir()).then_some(game)
    }));
}

fn is_game(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("game") || kind.eq_ignore_ascii_case("demo")
}

fn steam_types(bytes: &[u8], installed: &HashSet<u32>) -> Option<HashSet<u32>> {
    let version = u32_at(bytes, 0)?;
    let (header, end) = match version {
        0x07564428 => (8, bytes.len()),
        0x07564429 => (
            16,
            usize::try_from(u64::from_le_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        _ => return None,
    };
    if end > bytes.len() || end < header {
        return None;
    }
    // Decode only installed entries; a Steam cache also contains uninstalled games and large store metadata.
    let mut selected = bytes.get(..header)?.to_vec();
    let mut at = header;
    while at < end {
        let id = u32_at(bytes, at)?;
        if id == 0 {
            break;
        }
        let size = u32_at(bytes, at.checked_add(4)?)? as usize;
        let next = at.checked_add(8)?.checked_add(size)?;
        if size < 60 || next > end {
            return None;
        }
        if installed.contains(&id) {
            selected.extend_from_slice(bytes.get(at..next)?);
        }
        at = next;
    }
    // The parser expects a full entry-sized terminator, including for v40 without a string table.
    selected.extend_from_slice(&[0; 68]);
    if version == 0x07564429 {
        if u32_at(bytes, end)? as usize > bytes.len().saturating_sub(end + 4) {
            return None;
        }
        let offset = selected.len() as u64;
        selected[8..16].copy_from_slice(&offset.to_le_bytes());
        selected.extend_from_slice(bytes.get(end..)?);
    }
    let vdf = parse_appinfo(&selected).ok()?;
    Some(
        installed
            .iter()
            .copied()
            .filter(|id| {
                vdf.get(&id.to_string())
                    .and_then(|app| app.get_str(&["appinfo", "common", "type"]))
                    .is_some_and(is_game)
            })
            .collect(),
    )
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn shard_games(bytes: &[u8]) -> Option<Vec<u32>> {
    if u32_at(bytes, 0)? != 0x0756442a {
        return None;
    }
    let count = u32_at(bytes, 16)?;
    let end = 44usize.checked_add(u32_at(bytes, 20)? as usize)?;
    if end > bytes.len() {
        return None;
    }
    let mut at = 44usize;
    let mut games = Vec::new();
    for _ in 0..count {
        let id = u32_at(bytes, at)?;
        let summary = u32_at(bytes, at.checked_add(12)?)? as usize;
        let next = at.checked_add(16)?.checked_add(summary)?;
        if summary < 41 || next > end {
            return None;
        }
        if matches!(u32_at(bytes, at + 53)?, 1 | 8) {
            games.push(id);
        }
        at = next;
    }
    (at == end).then_some(games)
}

fn epic_game(value: &serde_json::Value) -> Option<Game> {
    if value.get("bIsIncompleteInstall").and_then(|v| v.as_bool()) == Some(true)
        || !value
            .get("AppCategories")?
            .as_array()?
            .iter()
            .any(|v| v.as_str() == Some("games"))
    {
        return None;
    }
    let directory = PathBuf::from(value.get("InstallLocation")?.as_str()?);
    let title = value.get("DisplayName")?.as_str()?.to_owned();
    (directory.is_absolute() && !title.trim().is_empty()).then_some(Game { directory, title })
}

fn installed_games() -> Vec<Game> {
    use winreg::{
        RegKey,
        enums::{
            HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        },
    };
    let mut games = Vec::new();
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let mut roots = Vec::new();
    if let Ok(key) = user.open_subkey("Software\\Valve\\Steam")
        && let Ok(path) = key.get_value::<String, _>("SteamPath")
    {
        roots.push(PathBuf::from(path.replace('/', "\\")));
    }
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        if let Ok(key) = machine.open_subkey_with_flags("Software\\Valve\\Steam", KEY_READ | view)
            && let Ok(path) = key.get_value::<String, _>("InstallPath")
        {
            roots.push(PathBuf::from(path.replace('/', "\\")));
        }
        if let Ok(key) = machine.open_subkey_with_flags("Software\\GOG.com\\Games", KEY_READ | view)
        {
            for name in key.enum_keys().flatten() {
                if let Ok(game) = key.open_subkey(name)
                    && let (Ok(path), Ok(title)) = (
                        game.get_value::<String, _>("path"),
                        game.get_value::<String, _>("gameName"),
                    )
                    && Path::new(&path).is_absolute()
                    && Path::new(&path).is_dir()
                    && !title.trim().is_empty()
                {
                    games.push(Game {
                        directory: path.into(),
                        title,
                    });
                }
            }
        }
    }
    roots.sort_by_key(|path| path.as_os_str().to_ascii_lowercase());
    roots.dedup_by(|a, b| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()));
    for root in roots {
        steam_games(&root, &mut games);
    }
    if let Some(program_data) = std::env::var_os("ProgramData") {
        let manifests = Path::new(&program_data).join("Epic/EpicGamesLauncher/Data/Manifests");
        for entry in fs::read_dir(manifests).into_iter().flatten().flatten() {
            if entry
                .path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("item"))
                && let Some(contents) = text(&entry.path())
                && let Ok(value) = serde_json::from_str(&contents)
                && let Some(game) = epic_game(&value)
                && game.directory.is_dir()
            {
                games.push(game);
            }
        }
    }
    // Match the most specific installation first (a game may be installed under another game's folder).
    games.sort_by_key(|game| std::cmp::Reverse(game.directory.as_os_str().len()));
    games
}

fn game_title<'a>(process: &Path, games: &'a [Game]) -> Option<&'a str> {
    games
        .iter()
        .find(|game| {
            let mut components = process.components();
            game.directory.components().all(|directory| {
                components.next().is_some_and(|component| {
                    component
                        .as_os_str()
                        .eq_ignore_ascii_case(directory.as_os_str())
                })
            })
        })
        .map(|game| game.title.as_str())
}

fn destination(process: &Path, games: &[Game]) -> String {
    let name = process
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    folder(
        known_game(name)
            .or_else(|| game_title(process, games))
            .unwrap_or("Desktop"),
    )
}

fn executable(pid: u32) -> Option<PathBuf> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            let mut buffer = vec![0u16; 32768];
            let mut length = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length);
            CloseHandle(handle);
            if ok != 0 {
                return Some(String::from_utf16_lossy(&buffer[..length as usize]).into());
            }
        }
        // Anti-cheat may deny the full path; Toolhelp can still supply an exact known-game EXE name.
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..std::mem::zeroed()
        };
        let mut found = Process32FirstW(snapshot, &mut entry);
        let mut result = None;
        while found != 0 {
            if entry.th32ProcessID == pid {
                let length = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                result = Some(String::from_utf16_lossy(&entry.szExeFile[..length]).into());
                break;
            }
            found = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        result
    }
}

pub fn current(base: &Path) -> PathBuf {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
    }
    let process = executable(pid);
    let Some(process) = process else {
        return base.join("Desktop");
    };
    let games = GAMES.try_read().ok();
    base.join(destination(
        &process,
        games.as_deref().map_or(&[], Vec::as_slice),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn appinfo(version: u32) -> Vec<u8> {
        let mut bytes = version.to_le_bytes().to_vec();
        bytes.extend_from_slice(&1u32.to_le_bytes());
        if version == 0x07564429 {
            bytes.extend_from_slice(&[0; 8]);
        }
        for (id, kind) in [(1u32, "Game"), (2, "Application"), (3, "Tool"), (4, "Demo")] {
            let mut payload = Vec::new();
            for (index, key, tag) in [(0u32, "appinfo", 0), (1, "common", 0), (2, "type", 1)] {
                payload.push(tag);
                if version == 0x07564429 {
                    payload.extend_from_slice(&index.to_le_bytes());
                } else {
                    payload.extend_from_slice(key.as_bytes());
                    payload.push(0);
                }
            }
            payload.extend_from_slice(kind.as_bytes());
            payload.extend_from_slice(&[0, 8, 8, 8]);
            bytes.extend_from_slice(&id.to_le_bytes());
            bytes.extend_from_slice(&(60u32 + payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&[0; 60]);
            bytes.extend_from_slice(&payload);
        }
        bytes.extend_from_slice(&[0; 4]);
        if version == 0x07564429 {
            let offset = bytes.len() as u64;
            bytes[8..16].copy_from_slice(&offset.to_le_bytes());
            bytes.extend_from_slice(&3u32.to_le_bytes());
            bytes.extend_from_slice(b"appinfo\0common\0type\0");
        }
        bytes
    }

    #[test]
    fn steam_types_exclude_software_tools_and_uninstalled_games() {
        for version in [0x07564428, 0x07564429] {
            assert_eq!(
                steam_types(&appinfo(version), &HashSet::from([1, 2, 3, 4, 5])),
                Some(HashSet::from([1, 4]))
            );
            assert_eq!(
                steam_types(&appinfo(version), &HashSet::from([2, 3])),
                Some(HashSet::new())
            );
        }
        let mut broken = appinfo(0x07564428);
        broken[12..16].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(steam_types(&broken, &HashSet::from([1])), None);
        for len in 0..appinfo(0x07564429).len() {
            let _ = steam_types(&appinfo(0x07564429)[..len], &HashSet::from([1]));
        }
    }

    #[test]
    fn steam_library_scan_routes_games_but_not_software() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("Steam");
        let library = fixture.path().join("second-library");
        fs::create_dir_all(root.join("appcache")).unwrap();
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(library.join("steamapps/common/Test Game")).unwrap();
        fs::create_dir_all(library.join("steamapps/common/wallpaper_engine")).unwrap();
        fs::write(root.join("appcache/appinfo.vdf"), appinfo(0x07564429)).unwrap();
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                r#""libraryfolders" {{ "0" {{ "path" "{}" }} }}"#,
                library.display().to_string().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        for (id, title, dir) in [
            (1, "Test Game", "Test Game"),
            (2, "Wallpaper Engine", "wallpaper_engine"),
            (5, "Unknown software", "wallpaper_engine"),
        ] {
            fs::write(
                library.join(format!("steamapps/appmanifest_{id}.acf")),
                format!(r#""AppState" {{ "appid" "{id}" "name" "{title}" "installdir" "{dir}" }}"#),
            )
            .unwrap();
        }
        let mut games = Vec::new();
        steam_games(&root, &mut games);
        assert_eq!(games.len(), 1);
        assert_eq!(
            destination(
                &library.join("steamapps/common/Test Game/bin/play.exe"),
                &games
            ),
            "Test Game"
        );
        assert_eq!(
            destination(
                &library.join("steamapps/common/wallpaper_engine/wallpaper64.exe"),
                &games
            ),
            "Desktop"
        );
    }

    #[test]
    fn catalog_matching_uses_full_components_and_windows_case() {
        let games = vec![Game {
            directory: r"E:\SteamLibrary\steamapps\common\Example".into(),
            title: "Example Game".into(),
        }];
        assert_eq!(
            destination(
                Path::new(r"e:\STEAMLIBRARY\steamapps\COMMON\example\bin\Play.exe"),
                &games
            ),
            "Example Game"
        );
        for path in [
            r"E:\SteamLibrary\steamapps\common\Example2\app.exe",
            r"C:\Apps\app.exe",
            r"C:\Windows\explorer.exe",
            "unknown.exe",
        ] {
            assert_eq!(destination(Path::new(path), &games), "Desktop");
        }
        assert_eq!(
            destination(
                Path::new(r"E:\Games\The Finals\Discovery\Binaries\Win64\Discovery-d.exe"),
                &[]
            ),
            "THE FINALS"
        );
    }

    #[test]
    fn epic_categories_exclude_editors_and_incomplete_installs() {
        let game = serde_json::json!({"AppCategories": ["games"], "InstallLocation": "E:\\Epic\\Example", "DisplayName": "Example"});
        assert_eq!(epic_game(&game).unwrap().title, "Example");
        let mut editor = game.clone();
        editor["AppCategories"] = serde_json::json!(["engines"]);
        assert!(epic_game(&editor).is_none());
        editor = game.clone();
        editor["bIsIncompleteInstall"] = true.into();
        assert!(epic_game(&editor).is_none());
        editor = game;
        editor["InstallLocation"] = "..\\Games".into();
        assert!(epic_game(&editor).is_none());
    }

    #[test]
    fn steam_shard_types_and_bounds() {
        let mut bytes = vec![0u8; 44];
        bytes[0..4].copy_from_slice(&0x0756442au32.to_le_bytes());
        bytes[16..20].copy_from_slice(&3u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&171u32.to_le_bytes());
        for (id, kind) in [(11u32, 1u32), (22, 2), (33, 8)] {
            let mut entry = vec![0; 57];
            entry[0..4].copy_from_slice(&id.to_le_bytes());
            entry[12..16].copy_from_slice(&41u32.to_le_bytes());
            entry[53..57].copy_from_slice(&kind.to_le_bytes());
            bytes.extend(entry);
        }
        assert_eq!(shard_games(&bytes), Some(vec![11, 33]));
        for len in 0..bytes.len() {
            assert!(shard_games(&bytes[..len]).is_none());
        }
        bytes[56..60].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(shard_games(&bytes).is_none());
    }

    #[test]
    #[ignore = "reads installed launcher catalogs on this PC"]
    fn local_catalog_smoke() {
        let games = installed_games();
        for game in &games {
            println!("{} | {}", game.title, game.directory.display());
            assert_eq!(
                destination(&game.directory.join("game-test.exe"), &games),
                folder(&game.title)
            );
        }
        for software in ["Wallpaper Engine", "Soundpad", "Blender", "OBS Studio"] {
            assert!(
                !games
                    .iter()
                    .any(|game| game.title.eq_ignore_ascii_case(software))
            );
        }
        println!(
            "{} games; foreground destination: {}",
            games.len(),
            current(Path::new("Videos")).display()
        );
        assert!(executable(std::process::id()).is_some());
        let _catalog = Catalog::start();
    }

    #[test]
    fn maps_games_and_keeps_paths_inside_the_library() {
        assert_eq!(known_game("CS2.EXE"), Some("Counter-Strike 2"));
        assert_eq!(known_game("RobloxPlayerBeta.exe"), Some("Roblox"));
        assert_eq!(known_game("Discovery-d.exe"), Some("THE FINALS"));
        for name in [
            "explorer.exe",
            "unknown-game.exe",
            "discord.exe",
            "WINWORD.EXE",
            "wallpaper64.exe",
            "steam.exe",
        ] {
            assert_eq!(known_game(name), None);
        }
        for name in ["../../bad.exe", "CON.exe", "...", "bad:name.exe"] {
            let component = folder(name);
            assert_eq!(Path::new(&component).components().count(), 1);
            assert!(!component.contains(['/', '\\', ':']));
        }
    }
}
