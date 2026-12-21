//! Sonar Lite on Tauri: the same lifecycle as the WPF app (App.xaml.cs) — single instance,
//! fake GG on a random port, Sonar supervised by SonarProcess, tray menu, autostart, clean
//! shutdown. The window's page (ui/) talks to `controller` through Tauri commands.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod controller;
mod icons;
mod instance;
mod session_end;
mod settings;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sonarlite_core::{GgHost, SonarProcess, SonarState};
use tauri::menu::{IconMenuItem, Menu, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent,
    Wry,
};
use tokio::sync::watch;
use tracing::{error, info};

use controller::Controller;
use instance::{Instance, Request};

const SONAR_DIRECTORY: &str = r"C:\Program Files\SteelSeries\GG\apps\sonar";
const DEFAULT_GG_COMMAND: &str = r#""C:\Program Files\SteelSeries\GG\SteelSeriesGGEZ.exe" -dataPath="C:\ProgramData\SteelSeries\GG" -dbEnv=production -auto=true"#;
const TRAY_ID: &str = "main";
const WINDOW_LABEL: &str = "main";
const SESSION_END_TIMEOUT: Duration = Duration::from_secs(20);

struct AppState {
    gg: Mutex<Option<GgHost>>,
    sonar: Mutex<Option<SonarProcess>>,
    status: Mutex<String>,
    exiting: AtomicBool,
    /// Set once Sonar and the fake GG are stopped, at the end of [`exit`].
    stopped: watch::Sender<bool>,
    tray_items: Mutex<Option<TrayItems>>,
    /// Where the window was when last closed, to reopen it there (for this run only).
    last_bounds: Mutex<Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>>,
}

fn data_directory() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    local.join("SonarLite")
}

fn main() {
    let has_arg = |name: &str| std::env::args().skip(1).any(|a| a == name);

    let signals = match Instance::acquire() {
        Instance::Second(signals) => {
            // Already running: forward the request to that instance (open its window, or --exit).
            signals.send(if has_arg("--exit") { Request::Exit } else { Request::Show });
            return;
        }
        Instance::First(signals) => signals,
    };
    if has_arg("--exit") {
        return;
    }

    init_logging(&data_directory().join("logs").join("sonarlite-rs.log"));

    if !SonarProcess::is_installed(Path::new(SONAR_DIRECTORY)) {
        message_box(&format!("No se encuentra SteelSeries Sonar en\n{SONAR_DIRECTORY}"));
        return;
    }

    // A GG update re-adds its autostart entry; park it again so both don't start at login.
    if autostart::is_enabled() && autostart::is_gg_autostart_active() {
        info!("GG autostart entry reappeared, parking it again");
        if let Err(e) = autostart::enable() {
            error!("Could not park GG's autostart entry: {e}");
        }
    }

    let minimized = has_arg("--minimized");
    let app = tauri::Builder::default()
        .manage(AppState {
            gg: Mutex::new(None),
            sonar: Mutex::new(None),
            status: Mutex::new("Iniciando Sonar…".into()),
            exiting: AtomicBool::new(false),
            stopped: watch::channel(false).0,
            tray_items: Mutex::new(None),
            last_bounds: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            controller::snapshot,
            controller::poll,
            controller::set_volume,
            controller::set_mute,
            controller::set_chat_mix,
            controller::set_output,
            controller::select_preset,
            controller::set_channel_enabled,
            controller::set_show_decibels,
            controller::app_channel_selected,
            controller::app_set_always,
            controller::app_remove,
            controller::app_add,
            controller::update_config,
            controller::create_config,
            controller::rename_config,
            controller::delete_config,
            controller::set_config_favorite,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let settings = settings::SettingsStore::load(data_directory().join("settings.json"));
            app.manage(Controller::new(handle.clone(), settings));
            create_tray(&handle)?;

            let for_signals = handle.clone();
            signals.listen(move |request| match request {
                Request::Show => {
                    let app = for_signals.clone();
                    let _ = for_signals.run_on_main_thread(move || open_window(&app));
                }
                Request::Exit => {
                    tauri::async_runtime::spawn(exit(for_signals.clone(), false));
                }
            });

            let for_session = handle.clone();
            session_end::watch(move || {
                tauri::async_runtime::spawn(exit(for_session.clone(), false));
                let mut stopped = for_session.state::<AppState>().stopped.subscribe();
                let _ = tauri::async_runtime::block_on(async {
                    tokio::time::timeout(SESSION_END_TIMEOUT, stopped.wait_for(|s| *s)).await
                });
            });

            if !minimized {
                open_window(&handle);
            }
            tauri::async_runtime::spawn(start_sonar(handle));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("could not build the Tauri app");

    app.run(|app, event| match event {
        // Closing the window keeps the app in the tray; only exit() ends it (with a code).
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { .. }, .. } if label == WINDOW_LABEL => {
            remember_bounds(app);
        }
        RunEvent::WindowEvent { label, event: WindowEvent::Destroyed, .. } if label == WINDOW_LABEL => {
            on_window_destroyed(app);
        }
        _ => {}
    });
}

#[tauri::command]
fn get_status(state: tauri::State<'_, AppState>) -> String {
    state.status.lock().unwrap().clone()
}

async fn start_sonar(app: AppHandle) {
    let state = app.state::<AppState>();
    let gg = match GgHost::start(0, Some(data_directory().join("sonar.json"))).await {
        Ok(gg) => gg,
        Err(e) => {
            error!("Startup failed: {e:#}");
            set_status(&app, format!("No se pudo iniciar Sonar: {e}"));
            return;
        }
    };
    let sonar = SonarProcess::new(gg.clone(), data_directory().join("logs"));
    *state.gg.lock().unwrap() = Some(gg);
    *state.sonar.lock().unwrap() = Some(sonar.clone());
    if state.exiting.load(Ordering::SeqCst) {
        return;
    }

    let mut states = sonar.subscribe_state();
    let for_states = app.clone();
    tauri::async_runtime::spawn(async move {
        while states.changed().await.is_ok() {
            let current = *states.borrow_and_update();
            on_sonar_state_changed(&for_states, current);
        }
    });
    sonar.start().await;
}

fn on_sonar_state_changed(app: &AppHandle, state: SonarState) {
    info!("Sonar state: {state:?}");
    let controller = app.state::<Arc<Controller>>();
    match (state, app.state::<AppState>().sonar.lock().unwrap().as_ref().and_then(SonarProcess::address)) {
        (SonarState::Running, Some(address)) => controller.attach(&address),
        _ => controller.detach(),
    }
    let status = match state {
        SonarState::Running => "Conectado".to_owned(),
        SonarState::Starting => "Iniciando Sonar…".to_owned(),
        SonarState::Restarting => "Sonar se ha cerrado, reiniciando…".to_owned(),
        SonarState::Failed => {
            format!("Sonar no arranca. Revisa los logs en {}", data_directory().join("logs").display())
        }
        SonarState::Stopped => "Sonar detenido".to_owned(),
    };
    set_status(app, status);
}

fn set_status(app: &AppHandle, status: String) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let tooltip: String = format!("Sonar Lite — {status}").chars().take(127).collect();
        let _ = tray.set_tooltip(Some(tooltip));
    }
    let _ = app.emit("status", &status);
    *app.state::<AppState>().status.lock().unwrap() = status;
}

/// The tray menu items with their glyphs, to redraw them when the theme changes.
struct TrayItems {
    items: Vec<(IconMenuItem<Wry>, char)>,
    autostart: IconMenuItem<Wry>,
    dark: bool,
}

fn autostart_glyph() -> char {
    if autostart::is_enabled() { icons::CHECKED } else { icons::UNCHECKED }
}

fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let dark = icons::menus_are_dark();
    let item = |id: &str, text: &str, glyph: char| IconMenuItem::with_id(app, id, text, true, icons::glyph(glyph, dark), None::<&str>);
    // Like the WPF menu, the autostart state is a check-box glyph rather than a check item.
    let autostart_item = item("autostart", "Iniciar con Windows (en lugar de GG)", autostart_glyph())?;
    let items = vec![
        (item("open", "Abrir", icons::OPEN)?, icons::OPEN),
        (item("restart", "Reiniciar Sonar", icons::RESTART)?, icons::RESTART),
        (item("gg", "Volver a SteelSeries GG", icons::SWITCH)?, icons::SWITCH),
        (item("exit", "Salir", icons::EXIT)?, icons::EXIT),
    ];
    let menu = Menu::with_items(
        app,
        &[
            &items[0].0,
            &items[1].0,
            &PredefinedMenuItem::separator(app)?,
            &autostart_item,
            &items[2].0,
            &PredefinedMenuItem::separator(app)?,
            &items[3].0,
        ],
    )?;
    *app.state::<AppState>().tray_items.lock().unwrap() = Some(TrayItems { items, autostart: autostart_item, dark });

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icons::tray_icon()?)
        .tooltip("Sonar Lite")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => open_window(app),
            "restart" => {
                let state = app.state::<AppState>();
                let sonar = state.sonar.lock().unwrap().clone();
                if let Some(sonar) = sonar.filter(|_| !state.exiting.load(Ordering::SeqCst)) {
                    tauri::async_runtime::spawn(async move { sonar.restart().await });
                }
            }
            "autostart" => toggle_autostart(app),
            "gg" => {
                tauri::async_runtime::spawn(exit(app.clone(), true));
            }
            "exit" => {
                tauri::async_runtime::spawn(exit(app.clone(), false));
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button, button_state: MouseButtonState::Up, .. } = event {
                let app = tray.app_handle();
                match button {
                    MouseButton::Left => open_window(app),
                    // The registry can change behind our back (the .NET app, GG's installer),
                    // and so can the theme the menu follows.
                    _ => refresh_tray_items(app),
                }
            }
        })
        .build(app)?;
    Ok(())
}

fn toggle_autostart(app: &AppHandle) {
    let result = if autostart::is_enabled() { autostart::disable() } else { autostart::enable() };
    if let Err(e) = result {
        error!("Could not change autostart: {e}");
    }
    refresh_tray_items(app);
}

fn refresh_tray_items(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut guard = state.tray_items.lock().unwrap();
    let Some(tray) = guard.as_mut() else { return };
    let dark = icons::menus_are_dark();
    if dark != tray.dark {
        tray.dark = dark;
        for (item, glyph) in &tray.items {
            let _ = item.set_icon(icons::glyph(*glyph, dark));
        }
    }
    let _ = tray.autostart.set_icon(icons::glyph(autostart_glyph(), dark));
}

fn open_window(app: &AppHandle) {
    if app.state::<AppState>().exiting.load(Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App("index.html".into()))
        .title("Sonar Lite")
        .inner_size(940.0, 600.0)
        .min_inner_size(700.0, 460.0)
        .visible(false)
        .build();
    let window = match built {
        Ok(window) => window,
        Err(e) => {
            error!("Could not open the window: {e}");
            return;
        }
    };
    let bounds = *app.state::<AppState>().last_bounds.lock().unwrap();
    if let Some((position, size)) = bounds {
        let _ = window.set_size(size);
        let _ = window.set_position(position);
    } else if let (Ok(Some(monitor)), Ok(size)) = (window.primary_monitor(), window.outer_size()) {
        // First show: bottom-right corner, next to the tray.
        let area = monitor.work_area();
        let margin = (12.0 * monitor.scale_factor()) as i32;
        let x = area.position.x + area.size.width as i32 - size.width as i32 - margin;
        let y = area.position.y + area.size.height as i32 - size.height as i32 - margin;
        let _ = window.set_position(PhysicalPosition::new(x.max(area.position.x), y.max(area.position.y)));
    }
    let _ = window.show();
    let _ = window.set_focus();
}

fn remember_bounds(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else { return };
    if window.is_minimized().unwrap_or(false) || window.is_maximized().unwrap_or(false) {
        return;
    }
    if let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) {
        *app.state::<AppState>().last_bounds.lock().unwrap() = Some((position, size));
    }
}

/// The window is destroyed on close, not hidden, to free WebView2; then the working set is
/// handed back to Windows, as the WPF app does after its GC.
fn on_window_destroyed(_app: &AppHandle) {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(500));
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
            SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    });
}

/// Stops Sonar through its own shutdown sequence, then ends the app. With `launch_gg` it
/// hands over to the official app (e.g. for firmware updates).
async fn exit(app: AppHandle, launch_gg: bool) {
    let state = app.state::<AppState>();
    if state.exiting.swap(true, Ordering::SeqCst) {
        return;
    }
    info!("Exiting");
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        let _ = window.destroy();
    }
    if let Some(tray) = app.remove_tray_by_id(TRAY_ID) {
        let _ = tray.set_visible(false);
    }

    app.state::<Arc<Controller>>().detach();
    let sonar = state.sonar.lock().unwrap().clone();
    if let Some(sonar) = sonar {
        sonar.stop().await;
    }
    let gg = state.gg.lock().unwrap().take();
    if let Some(gg) = gg {
        gg.stop();
    }
    state.stopped.send_replace(true);
    info!("Stopped");

    if launch_gg {
        let command = autostart::gg_command().unwrap_or_else(|| DEFAULT_GG_COMMAND.to_owned());
        let (exe, args) = autostart::split_command(&command);
        if let Err(e) = shell_execute(&exe, &args) {
            error!("Could not start SteelSeries GG ({exe}): {e}");
        }
    }
    app.exit(0);
}

fn init_logging(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(file) = File::create(path) else { return };
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .init();
}

/// Launches a program through the shell. GGEZ's manifest asks for `uiAccess`, which
/// `CreateProcess` (and so `std::process::Command`) refuses with ERROR_ELEVATION_REQUIRED.
fn shell_execute(exe: &str, args: &str) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, exe, args) = (wide("open"), wide(exe), wide(args));
    let result = unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), exe.as_ptr(), args.as_ptr(), std::ptr::null(), SW_SHOWNORMAL)
    };
    // Values up to 32 are error codes.
    if result as usize > 32 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

fn message_box(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Sonar Lite").as_ptr(), MB_OK | MB_ICONERROR);
    }
}
