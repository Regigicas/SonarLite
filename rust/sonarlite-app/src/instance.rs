//! Single instance, with the same named objects as the .NET app (so `SonarLite.exe --exit`
//! and `sonarlite-rs --exit` stop either one): the mutex `Local\SonarLite`, plus the
//! auto-reset events `Local\SonarLite.Show` and `Local\SonarLite.Exit` that a second launch
//! sets to forward its request to the running instance.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, SetEvent, WaitForMultipleObjects,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Kernel handles; they stay open for the life of the process, which releases them on exit.
#[derive(Clone, Copy)]
struct Handle(*mut c_void);

// Kernel object handles can be used from any thread.
unsafe impl Send for Handle {}

pub struct Signals {
    show: Handle,
    exit: Handle,
}

pub enum Instance {
    /// This process owns the mutex.
    First(Signals),
    /// Another instance is running; use the signals to forward the request to it.
    Second(Signals),
}

pub enum Request {
    Show,
    Exit,
}

impl Instance {
    pub fn acquire() -> Instance {
        unsafe {
            let _mutex = CreateMutexW(std::ptr::null(), 1, wide(r"Local\SonarLite").as_ptr());
            let first = GetLastError() != ERROR_ALREADY_EXISTS;
            let signals = Signals {
                show: Handle(CreateEventW(std::ptr::null(), 0, 0, wide(r"Local\SonarLite.Show").as_ptr())),
                exit: Handle(CreateEventW(std::ptr::null(), 0, 0, wide(r"Local\SonarLite.Exit").as_ptr())),
            };
            if first { Instance::First(signals) } else { Instance::Second(signals) }
        }
    }
}

impl Signals {
    pub fn send(&self, request: Request) {
        let handle = match request {
            Request::Show => self.show,
            Request::Exit => self.exit,
        };
        unsafe {
            SetEvent(handle.0);
        }
    }

    /// Calls `on_request` from a background thread for every request other launches send.
    pub fn listen(self, on_request: impl Fn(Request) + Send + 'static) {
        let handles = [self.show, self.exit];
        std::thread::Builder::new()
            .name("instance-signals".into())
            .spawn(move || {
                let handles = handles.map(|h| h.0);
                loop {
                    let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                    match result.wrapping_sub(WAIT_OBJECT_0) {
                        0 => on_request(Request::Show),
                        1 => on_request(Request::Exit),
                        _ => break,
                    }
                }
            })
            .expect("could not start the instance-signals thread");
    }
}
