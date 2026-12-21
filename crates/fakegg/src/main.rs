//! Standalone FakeGG for the scripts in /scripts: runs GgHost on a fixed port and publishes
//! Sonar's address in %LOCALAPPDATA%\SonarLite\sonar.json.
//!
//! With `--launch` it also starts SteelSeriesSonar.exe itself through SonarProcess, logs
//! Sonar's events and a summary of its state, and stops Sonar cleanly on Ctrl+C or on
//! `POST /_fakegg/shutdown`. That exercises the whole core against the real Sonar.
//!
//! Usage: fakegg [port] [--launch]

use std::path::PathBuf;

use anyhow::Context;
use sonarlite_core::{GgHost, SonarClient, SonarProcess, SonarState};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("debug,hyper=info,reqwest=info,tungstenite=info,tokio_tungstenite=info")))
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let mut port = 6399;
    let mut launch = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--launch" => launch = true,
            _ => port = arg.parse().with_context(|| format!("invalid port {arg:?}"))?,
        }
    }

    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?);
    let discovery_file = local.join("SonarLite").join("sonar.json");
    let host = GgHost::start(port, Some(discovery_file)).await?;

    if launch {
        run_sonar(&host, local.join("SonarLite").join("logs-fakegg")).await;
    } else {
        tokio::signal::ctrl_c().await?;
    }
    host.stop();
    Ok(())
}

async fn run_sonar(host: &GgHost, log_directory: PathBuf) {
    let shutdown_requests = host.intercept_shutdown_requests();
    let sonar = SonarProcess::new(host.clone(), log_directory);

    // Report every state change and, once Sonar is ready, what its API returns.
    let mut states = sonar.subscribe_state();
    let watcher = sonar.clone();
    let reporter = tokio::spawn(async move {
        let mut events: Option<tokio::task::JoinHandle<()>> = None;
        while states.changed().await.is_ok() {
            let state = *states.borrow_and_update();
            info!("Sonar state: {state:?}");
            if let Some(task) = events.take() {
                task.abort();
            }
            if state != SonarState::Running {
                continue;
            }
            let Some(address) = watcher.address() else { continue };
            let client = match SonarClient::new(&address) {
                Ok(client) => client,
                Err(e) => {
                    error!("client: {e:#}");
                    continue;
                }
            };
            if let Err(e) = summarize(&client).await {
                error!("Sonar API check failed: {e:#}");
            }
            events = Some(tokio::spawn(async move {
                client
                    .run_event_loop(|event| {
                        let data = event.data.to_string();
                        let data: String = data.chars().take(200).collect();
                        info!("Sonar event {} {data}", event.name);
                    })
                    .await;
            }));
        }
    });

    sonar.start().await;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => info!("Ctrl+C"),
        _ = shutdown_requests.next() => info!("Shutdown requested"),
    }
    sonar.stop().await;
    reporter.abort();
}

async fn summarize(client: &SonarClient) -> anyhow::Result<()> {
    let volumes = client.get_volumes().await?;
    info!(
        "master {:.2} ({:.1} dB), channels {:?}",
        volumes.master.volume,
        sonarlite_core::to_decibels(volumes.master.volume),
        volumes.devices.iter().map(|(k, v)| format!("{k}={:.2}", v.volume)).collect::<Vec<_>>()
    );
    let chat_mix = client.get_chat_mix().await?;
    info!("chatMix balance {} enabled {}", chat_mix.balance, chat_mix.is_enabled());
    let devices = client.get_audio_devices().await?;
    info!("{} audio devices, {} virtual", devices.len(), devices.iter().filter(|d| d.is_vad).count());
    for r in client.get_redirections().await? {
        info!("redirection {} -> {:?} running {}", r.id, r.device_id, r.is_running);
    }
    let routing = client.get_routing().await?;
    let sessions: usize = routing.iter().map(|d| d.audio_sessions.len()).sum();
    info!("routing: {} devices, {sessions} sessions", routing.len());
    for vad in ["game", "chatRender", "chatCapture", "media", "aux"] {
        info!("{vad}: {} configs", client.get_configs(vad).await?.len());
    }
    for config in client.get_selected_configs().await? {
        info!(
            "selected {} = {:?} (preset {}, gain {})",
            config.virtual_audio_device(),
            config.name(),
            config.is_preset(),
            config.get_number("generalGain", 0.0)
        );
    }
    Ok(())
}
