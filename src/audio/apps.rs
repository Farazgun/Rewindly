use super::*;
use std::{collections::BTreeMap, sync::RwLock};
use windows::core::Interface;
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::*,
};

type Levels = BTreeMap<String, u8>;
static LIVE: RwLock<Option<Levels>> = RwLock::new(None);
pub fn can_exclude_feedback() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| unsafe {
        use windows_sys::{
            Wdk::System::SystemServices::RtlGetVersion,
            Win32::System::SystemInformation::OSVERSIONINFOW,
        };
        let mut version = OSVERSIONINFOW::default();
        version.dwOSVersionInfoSize = std::mem::size_of_val(&version) as u32;
        RtlGetVersion(&mut version) == 0 && version.dwBuildNumber >= 20348
    })
}

pub fn update(levels: &Levels) {
    *LIVE.write().unwrap() = Some(levels.clone());
}

fn processes() -> Result<BTreeMap<u32, (String, u32)>, Error> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as _;
        let mut ok = Process32FirstW(snapshot, &mut entry);
        let mut rows = BTreeMap::new();
        while ok != 0 {
            let n = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            rows.insert(
                entry.th32ProcessID,
                (
                    String::from_utf16_lossy(&entry.szExeFile[..n]),
                    entry.th32ParentProcessID,
                ),
            );
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        Ok(rows)
    }
}
pub fn active() -> Result<Vec<String>, Error> {
    let _com = Apartment::init()?;
    let procs = processes()?;
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let endpoint = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let sessions: IAudioSessionManager2 = endpoint.Activate(CLSCTX_ALL, None)?;
        let list = sessions.GetSessionEnumerator()?;
        let mut names = std::collections::BTreeSet::new();
        for i in 0..list.GetCount()? {
            let session = list.GetSession(i)?;
            if session.GetState()? == AudioSessionStateActive
                && let Some((name, _)) =
                    procs.get(&session.cast::<IAudioSessionControl2>()?.GetProcessId()?)
            {
                names.insert(name.clone());
            }
        }
        Ok(names.into_iter().collect())
    }
}

// Each key identifies either the default endpoint or one Windows process-tree tap.
type Tap = Option<(u32, bool)>;
fn routes(
    levels: &Levels,
    excluded: Option<u32>,
    devices: &IMMDeviceEnumerator,
    process_loopback: bool,
) -> Result<BTreeMap<Tap, f32>, Error> {
    let mut routes = BTreeMap::new();
    if !process_loopback {
        if levels.values().any(|&level| level != 100) {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| log::warn!("Микшер приложений недоступен на этой Windows; используется общий системный звук без отдельных уровней"));
        }
        routes.insert(None, 1.);
        return Ok(routes);
    }
    if levels.values().all(|&level| level == 100) {
        routes.insert(excluded.map(|pid| (pid, false)), 1.);
        return Ok(routes);
    }
    let procs = processes()?;
    let mut active = std::collections::BTreeSet::new();
    unsafe {
        let endpoint = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let sessions: IAudioSessionManager2 = endpoint.Activate(CLSCTX_ALL, None)?;
        let list = sessions.GetSessionEnumerator()?;
        for i in 0..list.GetCount()? {
            let session = list.GetSession(i)?;
            if session.GetState()? == AudioSessionStateActive {
                let pid = session.cast::<IAudioSessionControl2>()?.GetProcessId()?;
                if pid != 0 {
                    active.insert(pid);
                }
            }
        }
    }
    for &pid in &active {
        let mut cursor = pid;
        let mut gain = None;
        let mut has_active_parent = false;
        let mut skip = false;
        for _ in 0..64 {
            if Some(cursor) == excluded {
                skip = true;
                break;
            }
            let Some((name, parent)) = procs.get(&cursor) else {
                break;
            };
            if gain.is_none() {
                gain = levels.get(name).copied();
            }
            if cursor != pid && active.contains(&cursor) {
                has_active_parent = true;
            }
            if *parent == cursor || *parent == 0 {
                break;
            }
            cursor = *parent;
        }
        if !skip && !has_active_parent {
            routes.insert(Some((pid, true)), f32::from(gain.unwrap_or(100)) / 100.0);
        }
    }
    Ok(routes)
}

#[derive(Default)]
pub(super) struct SystemMix {
    sources: BTreeMap<Tap, Source>,
}
impl SystemMix {
    pub fn refresh(
        &mut self,
        devices: &IMMDeviceEnumerator,
        cfg: &Config,
        divisor: f32,
    ) -> Result<(), Error> {
        self.refresh_for(
            devices,
            cfg,
            divisor,
            can_exclude_feedback().then(std::process::id),
        )
    }
    fn refresh_for(
        &mut self,
        devices: &IMMDeviceEnumerator,
        cfg: &Config,
        divisor: f32,
        excluded: Option<u32>,
    ) -> Result<(), Error> {
        let live = LIVE.read().unwrap().clone();
        let targets = routes(
            live.as_ref().unwrap_or(&cfg.app_volumes),
            excluded,
            devices,
            can_exclude_feedback(),
        )?;
        for (&tap, &level) in &targets {
            let gain = level * cfg.system_volume / divisor;
            if let Some(source) = self.sources.get_mut(&tap) {
                source.gain = gain;
                continue;
            }
            let source = match tap {
                None => Source::open(
                    unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole)? },
                    true,
                    gain,
                )?,
                Some((pid, include)) => {
                    let client = wasapi::AudioClient::new_application_loopback_client(pid, include)
                        .map_err(|e| format!("Захват звука процесса {pid}: {e}"))?;
                    Source::from_client(client.as_iaudioclient().clone(), true, gain)?
                }
            };
            self.sources.insert(tap, source);
        }
        self.sources.retain(|k, _| targets.contains_key(k));
        Ok(())
    }
    pub fn collect(&mut self, mix: &mut Mixer, origin: i64, now: i64) -> Result<(), Error> {
        let mut lost = None;
        for (&id, source) in &mut self.sources {
            if let Err(e) = source.collect(mix, origin, now) {
                if e.downcast_ref::<windows::core::Error>()
                    .is_some_and(|e| e.code() == AUDCLNT_E_DEVICE_INVALIDATED)
                {
                    lost = Some(id);
                    break;
                }
                return Err(e);
            }
        }
        if let Some(id) = lost {
            self.sources.remove(&id);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_windows_uses_endpoint_loopback_even_with_custom_app_levels() -> Result<(), Error> {
        let _com = Apartment::init()?;
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let levels = Levels::from([("discord.exe".into(), 50), ("game.exe".into(), 0)]);
        for excluded in [None, Some(std::process::id())] {
            let actual = routes(&levels, excluded, &devices, false)?;
            assert_eq!(actual, BTreeMap::from([(None, 1.)]));
        }
        assert_eq!(
            routes(&Levels::new(), Some(123), &devices, true)?,
            BTreeMap::from([(Some((123, false)), 1.)])
        );
        Ok(())
    }
    #[test]
    #[ignore = "требуются Windows и устройство воспроизведения"]
    fn process_gain_scales_only_the_recorded_tone() -> Result<(), Error> {
        use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_LOOP, SND_MEMORY};
        let _com = Apartment::init()?;
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let rate = 48000;
        let wave = std::io::Cursor::new(Vec::new());
        let mut wave = wave;
        {
            let mut wav = hound::WavWriter::new(
                &mut wave,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: rate,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            for i in 0..rate {
                wav.write_sample(
                    ((i as f64 * std::f64::consts::TAU * 997. / rate as f64).sin() * 1200.) as i16,
                )?;
            }
            wav.finalize()?;
        }
        let data = wave.into_inner();
        struct Stop;
        impl Drop for Stop {
            fn drop(&mut self) {
                unsafe {
                    PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
                }
            }
        }
        assert_ne!(
            unsafe {
                PlaySoundW(
                    data.as_ptr().cast(),
                    std::ptr::null_mut(),
                    SND_MEMORY | SND_ASYNC | SND_LOOP,
                )
            },
            0
        );
        let _stop = Stop;
        let name = std::env::current_exe()?
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        std::thread::sleep(Duration::from_millis(200));
        assert!(active()?.contains(&name));
        let mut amplitudes = Vec::new();
        let mut freq = 0;
        unsafe {
            QueryPerformanceFrequency(&mut freq)?;
        }
        // Compare gain within one backend; endpoint effects can change its baseline amplitude.
        for (level, excluded, process) in [
            (100, None, false),
            (100, None, true),
            (25, None, true),
            (0, None, true),
            (100, Some(std::process::id()), true),
        ] {
            let mut cfg = Config::default();
            cfg.app_volumes.insert(name.clone(), level);
            if process {
                cfg.app_volumes
                    .insert("__force_process_capture__".into(), 99);
            }
            let mut system = SystemMix::default();
            system.refresh_for(&devices, &cfg, 1., excluded)?;
            let mut mixer = Mixer::default();
            let qpc = || -> Result<i64, Error> {
                let mut q = 0;
                unsafe {
                    QueryPerformanceCounter(&mut q)?;
                }
                Ok((q as i128 * TICKS as i128 / freq as i128) as i64)
            };
            let zero = qpc()?;
            let mut sine = 0.;
            let mut cosine = 0.;
            let mut ix = 0;
            // The desktop can be playing unrelated audio. Average over two seconds after startup.
            for _ in 0..150 {
                std::thread::sleep(Duration::from_millis(15));
                let now = (qpc()? - zero) * RATE / TICKS;
                system.collect(&mut mixer, zero, now)?;
                mixer.flush((now - MIX_DELAY).max(0), |bytes| {
                    for frame in bytes.as_chunks::<4>().0 {
                        let x = i16::from_le_bytes([frame[0], frame[1]]) as f64;
                        if ix > 9600 {
                            let a = ix as f64 * std::f64::consts::TAU * 997. / RATE as f64;
                            sine += x * a.sin();
                            cosine += x * a.cos();
                        }
                        ix += 1;
                    }
                    Ok(())
                })?;
            }
            amplitudes.push(2. * sine.hypot(cosine) / (ix - 9600) as f64);
        }
        eprintln!("Амплитуды: общий 100%, процесс 100/25/0%, исключённый процесс: {amplitudes:?}");
        assert!(amplitudes[0] > 10.);
        assert!(amplitudes[1] > 10.);
        assert!((0.17..0.33).contains(&(amplitudes[2] / amplitudes[1])));
        assert!(amplitudes[3] < amplitudes[1] * 0.05);
        assert!(
            amplitudes[4] < amplitudes[1] * 0.05,
            "Сигнал Rewindly слышен в loopback"
        );
        Ok(())
    }
}

pub(super) fn split_targets(
    cfg: &Config,
    devices: &IMMDeviceEnumerator,
) -> Result<Vec<(u32, String, f32)>, Error> {
    let mut levels = LIVE
        .read()
        .unwrap()
        .clone()
        .unwrap_or_else(|| cfg.app_volumes.clone());
    levels.insert("__force_process_capture__".into(), 99);
    let procs = processes()?;
    Ok(routes(
        &levels,
        Some(std::process::id()),
        devices,
        can_exclude_feedback(),
    )?
    .into_iter()
    .filter_map(|(tap, gain)| {
        let (pid, include) = tap?;
        include.then(|| {
            (
                pid,
                procs
                    .get(&pid)
                    .map_or_else(|| pid.to_string(), |p| p.0.clone()),
                gain * cfg.system_volume,
            )
        })
    })
    .collect())
}
