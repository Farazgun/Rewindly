use crate::{Error, Event, config::Config, recorder};
use std::{
    sync::mpsc::{self, RecvTimeoutError},
    thread,
};
pub struct Job {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Job {
    pub fn start(cfg: Config, events: mpsc::Sender<Event>) -> Self {
        let destination = crate::destinations::current(&crate::root().join(&cfg.output_dir));
        let (stop, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let run = || -> Result<Option<String>, Error> {
                for n in (1..=cfg.countdown_seconds).rev() {
                    let s = format!("{n}...");
                    let _ = events.send(Event::Status(s.clone()));

                    log::info!(target:"status","{s}");
                    if !matches!(
                        rx.recv_timeout(std::time::Duration::from_secs(1)),
                        Err(RecvTimeoutError::Timeout)
                    ) {
                        return Ok(None);
                    }
                }
                if rx.try_recv().is_ok() {
                    return Ok(None);
                }
                let mut recording = cfg.clone();
                recording.output_dir = destination.to_string_lossy().into_owned();
                let path = recorder::record(
                    recording,
                    || {
                        let _ = events.send(Event::Started(std::time::Instant::now()));
                        let _ = events.send(Event::Status(
                            "[REC] Запись пошла... Нажмите Enter для остановки.".into(),
                        ));

                        log::info!("Запись началась");
                    },
                    |timeout| !matches!(rx.recv_timeout(timeout), Err(RecvTimeoutError::Timeout)),
                    |elapsed, fps, bytes| {
                        let t = elapsed.as_secs();
                        let s = format!(
                            "[REC] {:02}:{:02} | {fps} FPS | {:.1} MB",
                            t / 60,
                            t % 60,
                            bytes as f64 / 1_000_000.0
                        );
                        let _ = events.send(Event::Status(s.clone()));

                        log::info!(target:"status","{s}");
                    },
                )?;
                if let Err(e) = crate::library::track_recording(std::path::Path::new(&path), &cfg) {
                    log::warn!("Учёт сохранённой записи: {e}");
                }
                Ok(Some(path))
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
                .map_err(|_| "Сбой потока записи".to_owned())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = events.send(Event::Finished(result));
        });
        Self {
            stop: Some(stop),
            worker: Some(worker),
        }
    }
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
