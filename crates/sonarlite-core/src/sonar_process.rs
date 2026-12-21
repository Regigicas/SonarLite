//! Launches the official SteelSeriesSonar.exe against our [`GgHost`], restarts it if it dies,
//! and shuts it down cleanly.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{Notify, watch};
use tracing::{error, info, warn};

use crate::GgHost;
use crate::win;

const LOG_TARGET: &str = "SonarProcess";

// GGEZ supervises the rest of the official stack, so it is stopped first or it respawns them.
const OFFICIAL_GG_PROCESSES: [&str; 5] =
    ["SteelSeriesGGEZ", "SteelSeriesGG", "SteelSeriesEngine", "SteelSeriesPrism", "SteelSeriesSonar"];

const READY_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESTARTS_IN_WINDOW: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(120);
const RESTART_DELAY: Duration = Duration::from_secs(2);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const DEFAULT_SONAR_DIRECTORY: &str = r"C:\Program Files\SteelSeries\GG\apps\sonar";
pub const DEFAULT_SONAR_DATA_DIRECTORY: &str = r"C:\ProgramData\SteelSeries\GG\apps\sonar";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SonarState {
    Stopped,
    Starting,
    Running,
    Restarting,
    Failed,
}

/// Cheap to clone; all clones control the same process.
#[derive(Clone)]
pub struct SonarProcess {
    inner: Arc<Inner>,
}

struct Inner {
    gg: GgHost,
    sonar_directory: PathBuf,
    sonar_data_directory: PathBuf,
    log_directory: PathBuf,
    state: watch::Sender<SonarState>,
    stopping: AtomicBool,
    /// Bumped on every launch, so a supervisor only reacts to the exit of its own process.
    generation: AtomicU64,
    child: Mutex<Option<ChildHandle>>,
    recent_restarts: Mutex<Vec<Instant>>,
}

/// The running SteelSeriesSonar.exe. Its supervisor task owns the `Child`; this side can
/// ask it to kill the process and watch for the exit.
#[derive(Clone)]
struct ChildHandle {
    pid: u32,
    exit: watch::Receiver<Option<i32>>,
    kill: Arc<Notify>,
}

impl ChildHandle {
    async fn wait(mut self) -> i32 {
        match self.exit.wait_for(Option::is_some).await {
            Ok(code) => (*code).unwrap_or(-1),
            // The supervisor is gone, so the process is too.
            Err(_) => -1,
        }
    }

    fn has_exited(&self) -> bool {
        self.exit.borrow().is_some()
    }
}

impl SonarProcess {
    pub fn new(gg: GgHost, log_directory: impl Into<PathBuf>) -> Self {
        Self::with_directories(gg, log_directory, DEFAULT_SONAR_DIRECTORY, DEFAULT_SONAR_DATA_DIRECTORY)
    }

    pub fn with_directories(
        gg: GgHost,
        log_directory: impl Into<PathBuf>,
        sonar_directory: impl Into<PathBuf>,
        sonar_data_directory: impl Into<PathBuf>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                gg,
                sonar_directory: sonar_directory.into(),
                sonar_data_directory: sonar_data_directory.into(),
                log_directory: log_directory.into(),
                state: watch::channel(SonarState::Stopped).0,
                stopping: AtomicBool::new(false),
                generation: AtomicU64::new(0),
                child: Mutex::new(None),
                recent_restarts: Mutex::new(Vec::new()),
            }),
        }
    }

    pub fn is_installed(sonar_directory: &Path) -> bool {
        sonar_directory.join("SteelSeriesSonar.exe").is_file()
    }

    pub fn stop_official_gg() {
        for name in OFFICIAL_GG_PROCESSES {
            for pid in win::find_processes(name) {
                win::kill_process(pid, 5000);
            }
        }
    }

    pub fn state(&self) -> SonarState {
        *self.inner.state.borrow()
    }

    /// Changes on every state change; [`Self::address`] is set while the state is Running.
    pub fn subscribe_state(&self) -> watch::Receiver<SonarState> {
        self.inner.state.subscribe()
    }

    /// Process id of the current SteelSeriesSonar.exe, while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.inner.child.lock().unwrap().as_ref().filter(|c| !c.has_exited()).map(|c| c.pid)
    }

    /// Sonar's REST address once it is ready.
    pub fn address(&self) -> Option<String> {
        let status = self.inner.gg.status();
        if status.ready { status.address } else { None }
    }

    pub async fn start(&self) {
        self.inner.stopping.store(false, Ordering::SeqCst);
        self.inner.set_state(SonarState::Starting);
        tokio::task::spawn_blocking(Self::stop_official_gg).await.ok();
        self.inner.clone().launch_and_wait_ready().await;
    }

    pub async fn restart(&self) {
        self.stop().await;
        self.start().await;
    }

    pub async fn stop(&self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
        let child = self.inner.child.lock().unwrap().clone();
        if let Some(child) = child.filter(|c| !c.has_exited()) {
            info!(target: LOG_TARGET, "Requesting Sonar shutdown");
            self.inner.gg.request_sonar_shutdown();
            if tokio::time::timeout(SHUTDOWN_TIMEOUT, child.clone().wait()).await.is_err() {
                warn!(target: LOG_TARGET, "Sonar did not exit in time, killing it");
                child.kill.notify_one();
                child.wait().await;
            }
        }
        self.inner.gg.reset_sonar();
        self.inner.set_state(SonarState::Stopped);
    }
}

type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

impl Inner {
    fn set_state(&self, state: SonarState) {
        self.state.send_if_modified(|current| {
            let changed = *current != state;
            *current = state;
            changed
        });
    }

    // Boxed because it recurses through the supervisor's restart.
    fn launch_and_wait_ready(self: Arc<Self>) -> BoxFuture {
        Box::pin(async move {
            self.gg.reset_sonar();
            let mut status = self.gg.subscribe_status();
            status.mark_unchanged();
            let child = match self.clone().launch() {
                Ok(child) => child,
                Err(e) => {
                    error!(target: LOG_TARGET, "Could not start SteelSeriesSonar.exe: {e}");
                    self.set_state(SonarState::Failed);
                    return;
                }
            };

            let reason = tokio::select! {
                _ = status.wait_for(|s| s.ready) => {
                    info!(target: LOG_TARGET, "Sonar ready at {:?}", self.gg.status().address);
                    self.set_state(SonarState::Running);
                    return;
                }
                code = child.clone().wait() => format!("exited with code {code}"),
                _ = tokio::time::sleep(READY_TIMEOUT) => "did not become ready in time".to_owned(),
            };
            error!(target: LOG_TARGET, "Sonar {reason}");
            if !child.has_exited() {
                child.kill.notify_one();
                child.wait().await;
            }
            self.set_state(SonarState::Failed);
        })
    }

    fn launch(self: Arc<Self>) -> anyhow::Result<ChildHandle> {
        let exe = self.sonar_directory.join("SteelSeriesSonar.exe");
        let gg_version = win::product_version(&self.sonar_directory.join(r"..\..\SteelSeriesGG.exe"));

        let mut command = Command::new(&exe);
        command
            // Sonar resolves driver\apoDriverPackage and db-migrations relative to the working directory.
            .current_dir(&self.sonar_directory)
            // Environment normally provided by GGEZ (see ApplicationConfigurationService).
            // Plain http/ws: Sonar only validates GG's certificate on https.
            .env("GG_SERVER_ADDRESS", self.gg.base_address())
            .env("GG_WS_ENDPOINT", self.gg.websocket_endpoint())
            .env("APP_DATA_PATH", &self.sonar_data_directory)
            .env("APP_INSTALL_PATH", &self.sonar_directory)
            .env("ENVIRONMENT", "production")
            .env("GG_VERSION", gg_version.unwrap_or_default())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(false);

        std::fs::create_dir_all(&self.log_directory)?;
        let sonar_log = Arc::new(Mutex::new(File::create(self.log_directory.join("sonar.log"))?));

        let mut child = command.spawn()?;
        let pid = child.id().unwrap_or_default();
        info!(target: LOG_TARGET, "Started SteelSeriesSonar.exe (pid {pid})");

        // Both pipes must be drained continuously or Sonar blocks once a buffer fills.
        tokio::spawn(drain(child.stdout.take().expect("piped"), sonar_log.clone()));
        tokio::spawn(drain(child.stderr.take().expect("piped"), sonar_log));

        let (exit_tx, exit_rx) = watch::channel(None);
        let kill = Arc::new(Notify::new());
        let handle = ChildHandle { pid, exit: exit_rx, kill: kill.clone() };
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *self.child.lock().unwrap() = Some(handle.clone());

        let inner = self.clone();
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                _ = kill.notified() => {
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            let code = status.ok().and_then(|s| s.code()).unwrap_or(-1);
            exit_tx.send_replace(Some(code));
            inner.on_process_exited(generation, code).await;
        });

        Ok(handle)
    }

    async fn on_process_exited(self: Arc<Self>, generation: u64, code: i32) {
        if self.stopping.load(Ordering::SeqCst)
            || generation != self.generation.load(Ordering::SeqCst)
            || *self.state.borrow() != SonarState::Running
        {
            return;
        }

        warn!(target: LOG_TARGET, "Sonar exited unexpectedly with code {code}");
        {
            let mut restarts = self.recent_restarts.lock().unwrap();
            restarts.retain(|t| t.elapsed() <= RESTART_WINDOW);
            if restarts.len() >= MAX_RESTARTS_IN_WINDOW {
                error!(target: LOG_TARGET, "Sonar keeps crashing, giving up after {} restarts", restarts.len());
                drop(restarts);
                self.gg.reset_sonar();
                self.set_state(SonarState::Failed);
                return;
            }
            restarts.push(Instant::now());
        }
        self.set_state(SonarState::Restarting);
        tokio::time::sleep(RESTART_DELAY).await;
        if !self.stopping.load(Ordering::SeqCst) {
            self.launch_and_wait_ready().await;
        }
    }
}

async fn drain(pipe: impl AsyncRead + Unpin, log: Arc<Mutex<File>>) {
    // Sonar's output is not guaranteed to be UTF-8, so lines are copied as raw bytes.
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if !line.ends_with(b"\n") {
                    line.push(b'\n');
                }
                let _ = log.lock().unwrap().write_all(&line);
            }
        }
    }
}
