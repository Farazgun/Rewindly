use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::System::Performance::*;
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE},
    System::{Diagnostics::ToolHelp::*, ProcessStatus::*, Threading::*},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Metric {
    pub name: String,
    pub value: String,
    pub percent: Option<f64>,
}
pub struct Worker {
    rx: mpsc::Receiver<Vec<Metric>>,
    stop: Option<mpsc::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Worker {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let (stop, ending) = mpsc::channel();
        let root = std::process::id();
        let thread = thread::spawn(move || {
            let mut sampler = Sampler::new(root);
            loop {
                let tick = Instant::now();
                if matches!(
                    tx.try_send(sampler.sample()),
                    Err(mpsc::TrySendError::Disconnected(_))
                ) {
                    break;
                }
                if !matches!(
                    ending.recv_timeout(Duration::from_secs(1).saturating_sub(tick.elapsed())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self {
            rx,
            stop: Some(stop),
            thread: Some(thread),
        }
    }
    pub fn latest(&self) -> Option<Vec<Metric>> {
        self.rx.try_iter().last()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn owned(handle: HANDLE) -> Option<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        None
    } else {
        Some(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}
fn descendants(root: u32, parents: &[(u32, u32)]) -> HashSet<u32> {
    let mut ids = HashSet::from([root]);
    loop {
        let before = ids.len();
        for &(pid, parent) in parents {
            if ids.contains(&parent) {
                ids.insert(pid);
            }
        }
        if ids.len() == before {
            return ids;
        }
    }
}
fn processes(root: u32) -> HashSet<u32> {
    let Some(snapshot) = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return HashSet::from([root]);
    };
    let mut entry = PROCESSENTRY32W::default();
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    let mut parents = vec![];
    let mut ok = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while ok != 0 {
        parents.push((entry.th32ProcessID, entry.th32ParentProcessID));
        ok = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    descendants(root, &parents)
}
#[derive(Default)]
struct Usage {
    created: u64,
    cpu: u64,
    ram: u64,
    private: u64,
    read: u64,
    write: u64,
}
fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}
fn usage(pid: u32) -> Option<Usage> {
    let handle =
        owned(unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) })?;
    let h = handle.as_raw_handle();
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
    mem.cb = std::mem::size_of_val(&mem) as u32;
    let mut io = IO_COUNTERS::default();
    if unsafe { GetProcessTimes(h, &mut created, &mut exit, &mut kernel, &mut user) } == 0
        || unsafe {
            K32GetProcessMemoryInfo(
                h,
                (&mut mem as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
                mem.cb,
            )
        } == 0
        || unsafe { GetProcessIoCounters(h, &mut io) } == 0
    {
        return None;
    }
    Some(Usage {
        created: ticks(created),
        cpu: ticks(kernel) + ticks(user),
        ram: mem.WorkingSetSize as u64,
        private: mem.PrivateUsage as u64,
        read: io.ReadTransferCount,
        write: io.WriteTransferCount,
    })
}
struct Gpu {
    query: PDH_HQUERY,
    engine: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
}
impl Gpu {
    fn new() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        if unsafe { PdhOpenQueryW(windows::core::PCWSTR::null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut gpu = Self {
            query,
            engine: PDH_HCOUNTER::default(),
            memory: PDH_HCOUNTER::default(),
        };
        let a = unsafe {
            PdhAddEnglishCounterW(
                query,
                windows::core::w!("\\GPU Engine(*)\\Utilization Percentage"),
                0,
                &mut gpu.engine,
            )
        };
        let b = unsafe {
            PdhAddEnglishCounterW(
                query,
                windows::core::w!("\\GPU Process Memory(*)\\Dedicated Usage"),
                0,
                &mut gpu.memory,
            )
        };
        if a != 0 {
            gpu.engine = PDH_HCOUNTER::default();
        }
        if b != 0 {
            gpu.memory = PDH_HCOUNTER::default();
        }
        unsafe { PdhCollectQueryData(query) };
        Some(gpu)
    }
    fn sample(&self, ids: &HashSet<u32>) -> (Option<f64>, Option<f64>) {
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return (None, None);
        }
        let engine = counter(self.engine).map(|values| gpu_load(&values, ids));
        let memory = counter(self.memory).map(|values| {
            values
                .iter()
                .filter(|(name, _)| instance(name).is_some_and(|(pid, _)| ids.contains(&pid)))
                .map(|(_, value)| *value)
                .sum()
        });
        (engine, memory)
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}
fn instance(name: &str) -> Option<(u32, &str)> {
    let rest = name.strip_prefix("pid_")?;
    let (pid, engine) = rest.split_once('_')?;
    Some((pid.parse().ok()?, engine))
}
fn gpu_load(values: &[(String, f64)], ids: &HashSet<u32>) -> f64 {
    let mut engines = HashMap::<&str, f64>::new();
    for (name, value) in values {
        if let Some((pid, engine)) = instance(name)
            && ids.contains(&pid)
        {
            *engines.entry(engine).or_default() += value;
        }
    }
    engines.values().copied().fold(0., f64::max).clamp(0., 100.)
}
fn counter(handle: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
    if handle.is_invalid() {
        return None;
    }
    let (mut bytes, mut count) = (0, 0);
    if unsafe { PdhGetFormattedCounterArrayW(handle, PDH_FMT_DOUBLE, &mut bytes, &mut count, None) }
        != PDH_MORE_DATA
    {
        return None;
    }
    for _ in 0..3 {
        if bytes == 0 || bytes > 64 * 1024 * 1024 {
            return None;
        }
        let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                handle,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                Some(buffer.as_mut_ptr().cast()),
            )
        };
        if status == PDH_MORE_DATA {
            continue;
        }
        if status != 0
            || count as usize
                > buffer.len() * 8 / std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>()
        {
            return None;
        }
        let items = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                count as usize,
            )
        };
        let mut values = vec![];
        for item in items {
            if item.FmtValue.CStatus <= 1 && !item.szName.is_null() {
                let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                if value.is_finite() && value >= 0. {
                    values.push((unsafe { item.szName.to_string() }.ok()?, value));
                }
            }
        }
        if !items.is_empty() && values.is_empty() {
            return None;
        }
        return Some(values);
    }
    None
}
struct Sampler {
    root: u32,
    last: Instant,
    previous: HashMap<u32, Usage>,
    gpu: Option<Gpu>,
}
impl Sampler {
    fn new(root: u32) -> Self {
        Self {
            root,
            last: Instant::now(),
            previous: HashMap::new(),
            gpu: Gpu::new(),
        }
    }
    fn sample(&mut self) -> Vec<Metric> {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64().max(0.001);
        let ids = processes(self.root);
        let current: HashMap<_, _> = ids
            .iter()
            .filter_map(|&pid| usage(pid).map(|u| (pid, u)))
            .collect();
        let (mut cpu, mut read, mut write, mut comparable) = (0u64, 0u64, 0u64, false);
        for (pid, u) in &current {
            if let Some(old) = self
                .previous
                .get(pid)
                .filter(|old| old.created == u.created)
            {
                cpu += u.cpu.saturating_sub(old.cpu);
                read += u.read.saturating_sub(old.read);
                write += u.write.saturating_sub(old.write);
                comparable = true;
            }
        }
        let cpu = comparable.then(|| {
            (cpu as f64
                / 1e7
                / elapsed
                / std::thread::available_parallelism().map_or(1, usize::from) as f64
                * 100.)
                .clamp(0., 100.)
        });
        let ram: u64 = current.values().map(|u| u.ram).sum();
        let private: u64 = current.values().map(|u| u.private).sum();
        let (gpu, vram) = self
            .gpu
            .as_ref()
            .map_or((None, None), |gpu| gpu.sample(&ids));
        let percent = |name: &str, value: Option<f64>| Metric {
            name: name.into(),
            value: value.map_or_else(|| "N/A".into(), |v| format!("{v:.1}%")),
            percent: value,
        };
        let bytes = |name: &str, value: Option<f64>| Metric {
            name: name.into(),
            value: value.map_or_else(
                || "N/A".into(),
                |v| format!("{:.1} MiB", (v + 0.0) / 1048576.),
            ),
            percent: None,
        };
        let result = vec![
            percent("CPU", cpu),
            percent("GPU", gpu),
            bytes("RAM", (!current.is_empty()).then_some(ram as f64)),
            bytes("VRAM", vram),
            bytes("Private", (!current.is_empty()).then_some(private as f64)),
            Metric {
                name: "I/O".into(),
                value: if comparable {
                    format!(
                        "R {:.2} / W {:.2} MiB/s",
                        read as f64 / 1048576. / elapsed,
                        write as f64 / 1048576. / elapsed
                    )
                } else {
                    "N/A".into()
                },
                percent: None,
            },
            Metric {
                name: "Processes".into(),
                value: format!("{} / {} sampled", current.len(), ids.len()),
                percent: None,
            },
        ];
        self.previous = current;
        self.last = now;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_refreshes_once_a_second_and_stops_cleanly() {
        let worker = Worker::start();
        let first = worker.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first[0].value, "N/A");
        let start = Instant::now();
        let second = worker.rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(700));
        assert!(second[0].percent.is_some());
        drop(worker);
    }
    #[test]
    fn only_application_tree_and_its_gpu_engines_are_counted() {
        let ids = descendants(10, &[(11, 10), (12, 11), (90, 1)]);
        assert_eq!(ids, HashSet::from([10, 11, 12]));
        let values = vec![
            ("pid_10_luid_a_eng_0_engtype_3D".into(), 12.),
            ("pid_11_luid_a_eng_0_engtype_3D".into(), 8.),
            ("pid_12_luid_a_eng_1_engtype_VideoEncode".into(), 30.),
            ("pid_90_luid_a_eng_0_engtype_3D".into(), 99.),
        ];
        assert_eq!(gpu_load(&values, &ids), 30.);
    }
    #[test]
    fn live_process_memory_is_measured() {
        let own = usage(std::process::id()).unwrap();
        assert!(own.ram > 0);
        assert!(own.private > 0);
        let mut sampler = Sampler::new(std::process::id());
        let first = sampler.sample();
        assert_eq!(first[0].value, "N/A");
        thread::sleep(Duration::from_millis(30));
        let second = sampler.sample();
        assert!(
            second[0]
                .percent
                .is_some_and(|n| (0.0..=100.0).contains(&n))
        );
        println!("{second:?}");
    }
}
