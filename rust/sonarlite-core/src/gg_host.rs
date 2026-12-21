//! Minimal stand-in for the SteelSeries GG core, just enough for SteelSeriesSonar.exe
//! to start, register and stay alive without GG/GGEZ/Engine.
//!
//! Sonar reads GG's location from env vars (GG_SERVER_ADDRESS, GG_WS_ENDPOINT, ...),
//! registers via POST /subApps/register + /subApps/ready, polls GET /healthCheck every
//! 5 s (exits after 3 failures) and keeps a websocket open for events.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Json, Response};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Notify, broadcast, oneshot, watch};
use tracing::{debug, enabled, info, Level};

const LOG_TARGET: &str = "FakeGG";

/// What GG knows about the Sonar sub-app.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SonarStatus {
    /// Sonar's REST address, set when it registers.
    pub address: Option<String>,
    /// Set when Sonar reports ready; its API is usable from then on.
    pub ready: bool,
}

/// Cheap to clone; all clones share the same server.
#[derive(Clone)]
pub struct GgHost {
    inner: Arc<Inner>,
}

struct Inner {
    base_address: String,
    discovery_file: Option<PathBuf>,
    status: watch::Sender<SonarStatus>,
    ws_tx: broadcast::Sender<String>,
    ws_count: AtomicUsize,
    intercept_shutdown: AtomicBool,
    shutdown_requested: Notify,
    stop_server: std::sync::Mutex<Option<oneshot::Sender<()>>>,
}

impl GgHost {
    /// Starts listening on 127.0.0.1. `port` 0 picks a free port. `discovery_file` is an
    /// optional JSON file kept up to date with the GG/Sonar addresses, for external tools.
    pub async fn start(port: u16, discovery_file: Option<PathBuf>) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let port = listener.local_addr()?.port();
        let (stop_tx, stop_rx) = oneshot::channel();
        let host = GgHost {
            inner: Arc::new(Inner {
                base_address: format!("http://127.0.0.1:{port}"),
                discovery_file,
                status: watch::channel(SonarStatus::default()).0,
                ws_tx: broadcast::channel(16).0,
                ws_count: AtomicUsize::new(0),
                intercept_shutdown: AtomicBool::new(false),
                shutdown_requested: Notify::new(),
                stop_server: std::sync::Mutex::new(Some(stop_tx)),
            }),
        };

        // All requests go through one handler that matches paths case-insensitively,
        // like the ASP.NET routing of the .NET version.
        let app = Router::new().fallback(dispatch).with_state(host.clone());
        tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async {
                let _ = stop_rx.await;
            });
            if let Err(e) = server.await {
                tracing::error!(target: LOG_TARGET, "server failed: {e}");
            }
        });

        info!(target: LOG_TARGET, "FakeGG listening on {}", host.inner.base_address);
        Ok(host)
    }

    pub fn base_address(&self) -> &str {
        &self.inner.base_address
    }

    pub fn websocket_endpoint(&self) -> String {
        self.inner.base_address.replacen("http://", "ws://", 1) + "/ws"
    }

    pub fn status(&self) -> SonarStatus {
        self.inner.status.borrow().clone()
    }

    /// Changes on every register, ready and reset.
    pub fn subscribe_status(&self) -> watch::Receiver<SonarStatus> {
        self.inner.status.subscribe()
    }

    /// Asks Sonar to run its own shutdown stack (it also disables its virtual devices cleanly).
    pub fn request_sonar_shutdown(&self) -> usize {
        self.broadcast("EVENT_SHUTDOWN", Value::Null)
    }

    /// Makes `POST /_fakegg/shutdown` notify the returned handle instead of stopping Sonar
    /// directly, so that whoever supervises Sonar can stop it without restarting it.
    pub fn intercept_shutdown_requests(&self) -> ShutdownRequests {
        self.inner.intercept_shutdown.store(true, Ordering::SeqCst);
        ShutdownRequests(self.inner.clone())
    }

    /// Forgets the registered Sonar instance, e.g. after it exited.
    pub fn reset_sonar(&self) {
        self.inner.status.send_replace(SonarStatus::default());
        self.write_discovery_file();
    }

    /// Sends an event to every connected websocket; returns how many were connected.
    pub fn broadcast(&self, event: &str, data: Value) -> usize {
        let message = json!({ "event": event, "data": data }).to_string();
        // An error only means nobody is connected.
        let _ = self.inner.ws_tx.send(message);
        self.inner.ws_count.load(Ordering::SeqCst)
    }

    /// Stops the server and removes the discovery file.
    pub fn stop(&self) {
        if let Some(tx) = self.inner.stop_server.lock().unwrap().take() {
            let _ = tx.send(());
        }
        if let Some(file) = &self.inner.discovery_file {
            let _ = std::fs::remove_file(file);
        }
    }

    fn update_status(&self, f: impl FnOnce(&mut SonarStatus)) {
        self.inner.status.send_modify(f);
        self.write_discovery_file();
    }

    fn write_discovery_file(&self) {
        let Some(file) = &self.inner.discovery_file else { return };
        let status = self.status();
        let content = json!({
            "ggAddress": self.inner.base_address,
            "sonarAddress": status.address,
            "sonarReady": status.ready,
        });
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(file, content.to_string()) {
            tracing::warn!(target: LOG_TARGET, "could not write {}: {e}", file.display());
        }
    }
}

/// Requests made through `POST /_fakegg/shutdown`, see [`GgHost::intercept_shutdown_requests`].
pub struct ShutdownRequests(Arc<Inner>);

impl ShutdownRequests {
    pub async fn next(&self) {
        self.0.shutdown_requested.notified().await;
    }
}

async fn dispatch(
    State(host): State<GgHost>,
    method: Method,
    uri: Uri,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    body: Bytes,
) -> Response {
    let path = uri.path().trim_end_matches('/').to_ascii_lowercase();
    match (&method, path.as_str()) {
        (&Method::GET, "/healthcheck") => {
            Json(json!({ "healthCheck": { "status": true, "db_read": true } })).into_response()
        }
        (&Method::POST, "/subapps/register") => {
            let body = parse(&body);
            let address = body["metadata"]["webServerAddress"].as_str().map(str::to_owned);
            info!(target: LOG_TARGET, "Sub-app registered: {} at {:?}", body["name"], address);
            host.update_status(|s| {
                s.address = address;
                s.ready = false;
            });
            Json(json!({})).into_response()
        }
        (&Method::POST, "/subapps/ready") => {
            info!(target: LOG_TARGET, "Sub-app ready: {}", parse(&body)["name"]);
            host.update_status(|s| s.ready = true);
            Json(json!({})).into_response()
        }
        // Same shape as the real GG /subApps, so clients written against GG keep working.
        // Engine is reported as not ready: Sonar then skips hardware (Engine) integration.
        (&Method::GET, "/subapps") => {
            let status = host.status();
            Json(json!({
                "subApps": {
                    "sonar": {
                        "name": "sonar",
                        "isEnabled": true,
                        "isReady": status.ready,
                        "isRunning": status.address.is_some(),
                        "metadata": {
                            "webServerAddress": status.address.unwrap_or_default(),
                            "encryptedWebServerAddress": "",
                        },
                    },
                    "engine": {
                        "name": "engine",
                        "isEnabled": false,
                        "isReady": false,
                        "isRunning": false,
                        "metadata": { "encryptedWebServerAddress": "" },
                    },
                },
            }))
            .into_response()
        }
        (&Method::GET, "/user") => {
            Json(json!({ "user": { "loggedIn": false, "loginSkipped": true } })).into_response()
        }
        (&Method::GET, "/keyboardshortcuts") => Json(json!({ "keyboardShortcuts": [] })).into_response(),
        (&Method::POST, "/_fakegg/shutdown") => {
            let sent = if host.inner.intercept_shutdown.load(Ordering::SeqCst) {
                host.inner.shutdown_requested.notify_waiters();
                host.inner.ws_count.load(Ordering::SeqCst)
            } else {
                host.request_sonar_shutdown()
            };
            Json(json!({ "sent": sent })).into_response()
        }
        (_, "/ws") => match ws {
            Ok(ws) => ws.on_upgrade(move |socket| handle_socket(host, socket)).into_response(),
            Err(_) => StatusCode::BAD_REQUEST.into_response(),
        },
        // Anything else Sonar asks GG for (analytics, overlays, quickset/loadouts, alerts...).
        // Writes are acknowledged, reads report 404, which Sonar treats as "feature unavailable".
        _ => {
            if enabled!(target: LOG_TARGET, Level::DEBUG) {
                let body = String::from_utf8_lossy(&body);
                debug!(target: LOG_TARGET, "Unhandled {method} {uri} {}", truncate(&body, 200));
            }
            if method == Method::GET {
                StatusCode::NOT_FOUND.into_response()
            } else {
                Json(json!({})).into_response()
            }
        }
    }
}

async fn handle_socket(host: GgHost, socket: WebSocket) {
    let count = host.inner.ws_count.fetch_add(1, Ordering::SeqCst) + 1;
    info!(target: LOG_TARGET, "Websocket connected ({count} open)");
    let mut outgoing = host.inner.ws_tx.subscribe();
    let (mut sink, mut stream) = socket.split();
    loop {
        tokio::select! {
            message = outgoing.recv() => match message {
                Ok(text) => {
                    if sink.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    debug!(target: LOG_TARGET, "WS <- {}", truncate(&text, 300));
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let count = host.inner.ws_count.fetch_sub(1, Ordering::SeqCst) - 1;
    info!(target: LOG_TARGET, "Websocket closed ({count} open)");
}

fn parse(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_owned(),
    }
}
