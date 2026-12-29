pub mod handoff;
mod net;
mod verify;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    Downloading(u64, u64),
    Verifying,
    Installing,
    Restarting,
    CheckFailed(String),
    Failed(String),
}
impl Phase {
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Downloading(..) | Self::Verifying | Self::Installing | Self::Restarting
        )
    }
}
#[derive(Clone, Default)]
pub struct View {
    pub automatic: bool,
    pub version: Option<String>,
    pub phase: Phase,
}
impl View {
    pub fn busy(&self) -> bool {
        self.phase.busy() || matches!(self.phase, Phase::Checking)
    }
    pub fn install_offered(&self) -> bool {
        self.version.is_some() && !matches!(self.phase, Phase::CheckFailed(_))
    }
}
pub enum Action {
    Check,
    Auto(bool),
    Install,
}
#[derive(Serialize, Deserialize)]
struct Cache {
    automatic: bool,
    checked: u64,
    offer: Option<String>,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            automatic: true,
            checked: 0,
            offer: None,
        }
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn cache_path() -> io::Result<std::path::PathBuf> {
    Ok(crate::storage::root().join("updates.json"))
}
impl Cache {
    fn delay(&self, now: u64) -> Duration {
        Duration::from_secs(if !self.automatic {
            86400
        } else if self.checked > now {
            0
        } else {
            86400u64.saturating_sub(now - self.checked)
        })
    }
    fn save(&self) -> io::Result<()> {
        let path = cache_path()?;
        let folder = path.parent().unwrap();
        fs::create_dir_all(folder)?;
        let tmp = folder.join(format!("updates-{}.tmp", std::process::id()));
        fs::write(&tmp, serde_json::to_vec(self)?)?;
        fs::rename(tmp, path)
    }
    fn idle(&self) -> Phase {
        if self.offer.is_some() {
            Phase::Available
        } else if self.checked != 0 {
            Phase::Current
        } else {
            Phase::Idle
        }
    }
}
fn check() -> io::Result<Option<String>> {
    let mut bytes = vec![];
    net::get("latest", 1024 * 1024, &mut bytes, &mut |_| {})?;
    verify::discover(&bytes)
}

#[test]
#[ignore = "Requires GitHub access"]
fn live_release_check() {
    println!(
        "GitHub offer for {} = {:?}",
        verify::CURRENT,
        check().unwrap()
    );
}
#[derive(Clone)]
pub struct Shared {
    pub view: Arc<Mutex<View>>,
    stage: Arc<Mutex<Option<handoff::Stage>>>,
    notify: Arc<dyn Fn() + Send + Sync>,
}
impl Shared {
    pub fn phase(&self, p: Phase) {
        self.view.lock().unwrap().phase = p;
        (self.notify)();
    }
    pub fn install(&self) -> io::Result<()> {
        self.stage
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| io::Error::other("Update expired. Please retry."))?
            .commit()
    }
    pub fn fail(&self, msg: String) {
        self.stage.lock().unwrap().take();
        self.phase(Phase::Failed(msg));
    }
    pub fn defer_restart(&self) {
        // Closing the helper's input without a commit cancels this handoff.
        // Keep the offer, but require another explicit install request.
        self.stage.lock().unwrap().take();
        self.phase(Phase::Available);
    }
}

pub fn start(notify: impl Fn() + Send + Sync + 'static) -> (Shared, mpsc::Sender<Action>) {
    let (tx, rx) = mpsc::channel();
    let shared = Shared {
        view: Default::default(),
        stage: Default::default(),
        notify: Arc::new(notify),
    };
    let worker = shared.clone();
    thread::spawn(move || {
        let mut cache: Cache = cache_path()
            .and_then(fs::read)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if cache.offer.as_deref().is_some_and(|v| !verify::newer(v)) {
            cache.offer = None;
            cache.checked = 0;
            let _ = cache.save();
        }
        let mut backoff = 0;
        let mut retry_after = std::time::Instant::now();
        *worker.view.lock().unwrap() = View {
            automatic: cache.automatic,
            version: cache.offer.clone(),
            phase: cache.idle(),
        };
        if std::env::args_os().any(|a| a == "--update-rollback") {
            worker
                .fail("Ion couldn’t start the update. Your previous version was restored.".into());
        } else {
            (worker.notify)();
        }
        loop {
            let phase = worker.view.lock().unwrap().phase.clone();
            let busy = phase.busy();
            let timeout = if matches!(phase, Phase::Failed(_)) {
                Duration::from_secs(86400)
            } else if busy {
                Duration::from_secs(300)
            } else {
                cache
                    .delay(now())
                    .max(retry_after.saturating_duration_since(std::time::Instant::now()))
            };
            let received = rx.recv_timeout(timeout);

            let manual = matches!(received, Ok(Action::Check));
            // Another instance may have changed the shared preference while we slept.
            if let Ok(bytes) = cache_path().and_then(fs::read)
                && let Ok(saved) = serde_json::from_slice::<Cache>(&bytes)
            {
                cache.automatic = saved.automatic;
                worker.view.lock().unwrap().automatic = cache.automatic;
                if received.is_err() && saved.checked > cache.checked && saved.checked <= now() {
                    cache.checked = saved.checked;
                    cache.offer = saved.offer.filter(|v| verify::newer(v));
                    worker.view.lock().unwrap().version = cache.offer.clone();
                    worker.phase(cache.idle());
                    continue;
                }
            }
            match received {
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ if worker.view.lock().unwrap().phase.busy() => {
                    if received.is_err() {
                        worker.fail("Ion did not complete the update.".into());
                    }
                }

                Ok(Action::Auto(on)) => {
                    let previous = cache.automatic;
                    cache.automatic = on;
                    if cache.save().is_err() {
                        cache.automatic = previous;
                        worker.phase(Phase::CheckFailed(
                            "Could not save the update preference.".into(),
                        ));
                    }
                    worker.view.lock().unwrap().automatic = cache.automatic;
                    (worker.notify)();
                }
                Ok(Action::Install) => {
                    let Some(v) = cache.offer.as_deref() else {
                        worker.fail("Check again for the latest release.".into());
                        continue;
                    };
                    worker.phase(Phase::Downloading(0, 0));
                    match handoff::prepare(v, &mut |p| worker.phase(p)) {
                        Ok(stage) => {
                            *worker.stage.lock().unwrap() = Some(stage);
                            worker.phase(Phase::Installing);
                            thread::sleep(Duration::from_millis(320));
                            worker.phase(Phase::Restarting);
                        }
                        Err(e) => worker.fail(format!("Update stopped. {e}")),
                    }
                }
                _ if manual || (cache.automatic && !matches!(phase, Phase::Failed(_))) => {
                    if manual {
                        worker.phase(Phase::Checking);
                    }
                    match check() {
                        Ok(version) => {
                            // Preserve an opt-out saved by another window during a network request.
                            if let Ok(bytes) = cache_path().and_then(fs::read)
                                && let Ok(saved) = serde_json::from_slice::<Cache>(&bytes)
                            {
                                cache.automatic = saved.automatic;
                                worker.view.lock().unwrap().automatic = cache.automatic;
                            }
                            cache.offer = version;
                            cache.checked = now();
                            backoff = 0;
                            retry_after = std::time::Instant::now();
                            worker.view.lock().unwrap().version = cache.offer.clone();
                            let _ = cache.save();
                            worker.phase(cache.idle());
                        }
                        Err(e) => {
                            backoff = (backoff * 2).clamp(300, 3600);
                            retry_after = std::time::Instant::now() + Duration::from_secs(backoff);
                            if manual {
                                worker.phase(Phase::CheckFailed(format!(
                                    "Couldn’t check GitHub. {e}"
                                )))
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    });
    (shared, tx)
}
#[test]
fn daily_and_opt_out() {
    let mut c = Cache {
        checked: 100,
        ..Default::default()
    };
    assert_eq!(c.delay(86499).as_secs(), 1);
    assert!(c.delay(86500).is_zero());
    assert!(c.delay(1).is_zero());
    c.automatic = false;
    assert!(!c.delay(999999).is_zero());
}
