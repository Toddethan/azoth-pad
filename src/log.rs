//! A small startup log beside the program (or in the temp folder), because a
//! windowed program has no console to show errors in.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::OnceLock;
use windows_sys::Win32::System::Diagnostics::Debug::{
    SetUnhandledExceptionFilter, EXCEPTION_POINTERS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};

static LOG: OnceLock<Option<(PathBuf, File)>> = OnceLock::new();

fn open() -> Option<(PathBuf, File)> {
    let beside = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_path_buf()));
    beside.into_iter().chain([std::env::temp_dir()]).find_map(|dir| {
        let path = dir.join("azoth-pad.log");
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(&path).ok()?;
        Some((path, file))
    })
}

pub fn line(text: &str) {
    if let Some((_, file)) = LOG.get_or_init(open) {
        let mut file = file;
        let _ = writeln!(file, "{text}");
    }
}

pub fn once(done: &AtomicBool, text: &str) {
    if !done.swap(true, Relaxed) {
        line(text);
    }
}

pub fn show_error(text: &str) {
    let place = match LOG.get_or_init(open) {
        Some((path, _)) => format!("\n\nDetails are in {}", path.display()),
        None => String::new(),
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(&format!("{text}{place}")), wide("Azoth Pad"));
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR) };
}

unsafe extern "system" fn crashed(info: *const EXCEPTION_POINTERS) -> i32 {
    let record = &*(*info).ExceptionRecord;
    let code = record.ExceptionCode as u32;
    line(&format!("crashed: code {code:08X} at {:p}", record.ExceptionAddress));
    show_error("Azoth Pad crashed.");
    1 // EXCEPTION_EXECUTE_HANDLER: end the process
}

pub fn start() {
    line(&format!("Azoth Pad {} starting", env!("CARGO_PKG_VERSION")));
    std::panic::set_hook(Box::new(|info| {
        line(&format!("panic: {info}\n{}", std::backtrace::Backtrace::force_capture()));
        show_error("Azoth Pad hit a problem.");
    }));
    unsafe { SetUnhandledExceptionFilter(Some(crashed)) };
}
