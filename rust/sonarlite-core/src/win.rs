//! The few Win32 calls the core needs: killing processes by name and reading a file's
//! product version.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Ids of the running processes whose executable is `name` (without ".exe", any case).
pub fn find_processes(name: &str) -> Vec<u32> {
    let target = format!("{name}.exe").to_lowercase();
    let mut pids = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase() == target {
                pids.push(entry.th32ProcessID);
            }
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    pids
}

/// Terminates a process and waits up to `wait_ms` for it to go away. Errors (already gone,
/// access denied) are ignored, like in the .NET version.
pub fn kill_process(pid: u32, wait_ms: u32) {
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return;
        }
        if TerminateProcess(handle, 1) != 0 {
            WaitForSingleObject(handle, wait_ms);
        }
        CloseHandle(handle);
    }
}

/// The ProductVersion string of an executable, as .NET's FileVersionInfo reports it.
pub fn product_version(path: &Path) -> Option<String> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let block = block.as_ptr().cast::<c_void>();

        // Same lookup order as FileVersionInfo: the file's own translation, then the usual
        // English code pages.
        let mut candidates = Vec::new();
        let mut ptr = null_mut();
        let mut len = 0u32;
        if VerQueryValueW(block, wide("\\VarFileInfo\\Translation").as_ptr(), &mut ptr, &mut len) != 0
            && len >= 4
        {
            let pair = ptr.cast::<u16>();
            candidates.push(format!("{:04x}{:04x}", *pair, *pair.add(1)));
        }
        candidates.extend(["040904b0", "040904e4", "04090000"].map(String::from));

        for lang in candidates {
            let query = wide(&format!("\\StringFileInfo\\{lang}\\ProductVersion"));
            if VerQueryValueW(block, query.as_ptr(), &mut ptr, &mut len) != 0 && len > 0 {
                let chars = std::slice::from_raw_parts(ptr.cast::<u16>(), len as usize);
                let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
                return Some(String::from_utf16_lossy(&chars[..end]));
            }
        }
        None
    }
}
