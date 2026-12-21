//! Clean shutdown when Windows logs off or shuts down. Tauri has no event for it, so a hidden
//! top-level window on its own thread receives WM_QUERYENDSESSION / WM_ENDSESSION. On the
//! query it registers a shutdown block reason, so Windows waits for us; on the end it runs
//! the callback, which must return only once Sonar has stopped (or given up).

use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW, TranslateMessage,
    WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
};

static ON_SESSION_END: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn watch(on_session_end: impl Fn() + Send + Sync + 'static) {
    if ON_SESSION_END.set(Box::new(on_session_end)).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("session-end".into())
        .spawn(|| unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class_name = wide("SonarLiteSessionEnd");
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(window_proc);
            class.hInstance = instance;
            class.lpszClassName = class_name.as_ptr();
            RegisterClassW(&class);
            // Not a message-only window: those don't get the session broadcasts. It is
            // never shown.
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                wide("Sonar Lite").as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                tracing::warn!("Could not create the session-end window");
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .expect("could not start the session-end thread");
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_QUERYENDSESSION => {
            unsafe { ShutdownBlockReasonCreate(hwnd, wide("Cerrando Sonar…").as_ptr()) };
            1
        }
        WM_ENDSESSION => {
            if wparam != 0 {
                tracing::info!("Windows session ending");
                if let Some(callback) = ON_SESSION_END.get() {
                    callback();
                }
            }
            unsafe { ShutdownBlockReasonDestroy(hwnd) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
