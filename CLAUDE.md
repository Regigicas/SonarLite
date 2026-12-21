# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

SonarLite replaces the SteelSeries GG desktop app for controlling **Sonar**. It keeps the official
backend (`SteelSeriesSonar.exe`, plus its driver and APO, which must already be installed under
`C:\Program Files\SteelSeries\GG\apps\sonar`) and drops GGEZ / GG / Engine / Prism. SonarLite
pretends to be the GG core that Sonar talks to, then drives Sonar through Sonar's local REST API.
Don't reimplement mixing, the APO or the driver. Build on the REST API.

## Commands

Requires stable Rust (MSVC toolchain); the project is Windows-only (Tauri 2 + WebView2). It is
built with plain cargo: no npm, no Tauri CLI.

```powershell
cargo build --release --manifest-path rust\Cargo.toml   # what CI runs (.github/workflows/build.yml), plus cargo test
cargo test --manifest-path rust\Cargo.toml
scripts\publish.ps1 [-Start]                    # build, cleanly stop a running instance, copy SonarLite.exe to %LOCALAPPDATA%\Programs\SonarLite, restart it
scripts\start-headless.ps1 / stop-headless.ps1  # run Sonar against the standalone fakegg on port 6399, no UI (for API experiments)
scripts\restore-gg.ps1                          # go back to the official GG stack
scripts\make-icon.ps1                           # regenerate rust\sonarlite-app\icons\icon.ico
```

- clippy and rustfmt are not installed for the toolchain. To check a change, build and test it,
  then publish and exercise the real app.
- `publish.ps1` stops a running SonarLite with `SonarLite.exe --exit`, which shuts Sonar down
  through its own sequence. Don't kill the processes: that leaves Sonar's virtual devices in a bad
  state, and the user loses audio while the app is down.
- Logs: `%LOCALAPPDATA%\SonarLite\logs\sonarlite.log` (the app) and `sonar.log` (Sonar's
  stdout/stderr). Settings: `%LOCALAPPDATA%\SonarLite\settings.json`. Sonar's REST address once
  it registers: `%LOCALAPPDATA%\SonarLite\sonar.json`. `fakegg` writes the same `sonar.json`, so
  stop SonarLite (`--exit`) before running it.

## Architecture

`rust/` is a Cargo workspace (edition 2024; tokio, axum, reqwest, tungstenite, `windows-sys`,
winreg) with three crates (`rust/README.md` has more detail):

- **`sonarlite-core`**:
  - `GgHost` is a minimal fake GG server. Sonar calls `POST /subApps/register` and `/subApps/ready`,
    polls `GET /healthCheck` every 5 s (it exits after 3 failures) and keeps the `/ws` websocket open.
    If any of these fail, Sonar exits. Paths match case-insensitively. Unknown GETs return 404
    ("feature unavailable") and unknown writes return 200. `EVENT_SHUTDOWN` on the websocket
    triggers Sonar's clean shutdown.
  - `SonarProcess` kills the official GG processes (GGEZ first, because it respawns the others).
    It launches Sonar with the environment variables GGEZ normally sets (`GG_SERVER_ADDRESS`,
    `GG_WS_ENDPOINT`, `APP_DATA_PATH`, …) and with the working directory set to the Sonar install
    folder, which Sonar needs for its relative paths. It waits for "ready", then restarts Sonar if
    it crashes (at most 3 times in 2 minutes). Both output pipes must be drained continuously.
  - `SonarClient` is the typed client for Sonar's REST API and its `/sock` event websocket.
    `SonarConfig` keeps a preset as raw JSON, because `PUT /configs` replaces the whole config
    and must send back fields this client doesn't model.
  - `volume_curve` holds a measured table of the Windows audio taper, used for the dB display. It
    is not 20·log10.
- **`sonarlite-app`** (`SonarLite.exe`, Tauri 2 tray app):
  - `main.rs` owns the lifecycle: single instance through `instance.rs` (mutex `Local\SonarLite`,
    plus auto-reset events `Local\SonarLite.Show` and `Local\SonarLite.Exit` that let a second
    launch forward `--exit` / show to the running instance). It runs `GgHost` on a random port,
    then `SonarProcess`, and attaches or detaches the controller as Sonar's state changes.
    Startup shows the window unless `--minimized` is passed.
  - The tray menu's icons are Segoe Fluent Icons glyphs drawn with GDI (`icons.rs`), in the
    theme's colour; the tray icon is the `.ico` frame for `SM_CXSMICON`. "Volver a SteelSeries
    GG" must launch GGEZ with `ShellExecute`: its manifest asks for `uiAccess`, which
    `CreateProcess` refuses.
  - `controller.rs` holds the non-visual state (mixer, ChatMix, devices, presets, channel
    enable/disable, per-app routing) and outlives the window. It listens to Sonar's `/sock`
    events at all times, restores lost outputs and applies saved routing rules when Sonar raises
    `SONAR_EVENT_AUDIO_SESSION_OPENED_DATA`. Windows ignores per-app endpoint changes until the
    process has opened audio, and it stores the choice per executable path.
  - `settings.rs` reads and writes `settings.json`, keeping fields it doesn't model (the format
    comes from the former .NET app, so existing files keep working).
  - `autostart.rs` uses the HKCU Run key. Enabling it moves GG's own `SteelSeriesGG` Run entry to
    `HKCU\Software\SonarLite\ParkedRun` (the app re-parks it if a GG update adds it back).
    "Volver a SteelSeries GG" relaunches GG from that entry.
  - `session_end.rs` is a hidden window that handles `WM_QUERYENDSESSION` / `WM_ENDSESSION`, so
    log-off and shutdown stop Sonar cleanly.
  - The page in `ui/` is plain HTML/JS (no npm): `main.js` (mixer, apps, status; polls every 2 s
    while the window is open; `LatestValueSender` sends only the latest slider value, with at most
    one request in flight), `presets.js` (the "Presets" editor) and `eq.js` (bands and curve).
    The editor edits the selected preset of one channel (each change is a `PUT` of the whole
    config) and creates, renames, resets and deletes presets following GG's rules. The ranges
    come from GG's UI (see `docs/sonar-api.md`). Never delete a built-in preset: Sonar can't
    recreate it. The EQ curve draws the summed RBJ biquad response of the 10 bands.
  - The window is destroyed on close so WebView2 exits, then the working set is trimmed.
    A small memory footprint is an explicit goal.
- **`fakegg`** wraps `GgHost` on a fixed port, used by the headless scripts. `fakegg --launch`
  also runs Sonar through `SonarProcess` and checks the API.

**`docs/sonar-api.md` is the reference** for how Sonar depends on GG, the REST endpoints, the
websocket events and the routing and channel-disable behaviour verified against the running
process. Check it before adding API calls, and update it with anything new you verify.
`_decompiled/` (git-ignored) holds decompiled SteelSeries code for local reference only. Never
commit, quote at length or redistribute it.

## Conventions

- UI text, README, docs and commit messages are in **Spanish**. Code identifiers and code
  comments are in English.
- Commit each distinct change on its own, matching the style of the existing commit history.
  Prefix commits that only touch docs, the README or CI with `docs:`, `README:` or `CI:`.
