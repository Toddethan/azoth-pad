//! Low-level keyboard hook: knows which bound keys are down, optionally hides
//! them from other programs, catches a key while binding, and handles the
//! Ctrl+F9 pause. Keys are scan codes, plus 0x100 for extended keys.

use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::{ptr, sync::mpsc, thread};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, VK_CONTROL, VK_F9,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const SCANS: usize = 0x200;

/// The controller is running, so the bound keys belong to it.
pub static ACTIVE: AtomicBool = AtomicBool::new(false);
pub static PAUSED: AtomicBool = AtomicBool::new(false);
static BLOCK: AtomicBool = AtomicBool::new(false);
static F9_DOWN: AtomicBool = AtomicBool::new(false);
static DOWN: [AtomicBool; SCANS] = [const { AtomicBool::new(false) }; SCANS];
static BOUND: [AtomicBool; SCANS] = [const { AtomicBool::new(false) }; SCANS];
/// Waiting for a key to bind, and the scan code that came (0 until then).
static CATCHING: AtomicBool = AtomicBool::new(false);
static CAUGHT: AtomicU32 = AtomicU32::new(0);

pub fn down(scan: u16) -> bool {
    DOWN.get(scan as usize).is_some_and(|d| d.load(Relaxed))
}

pub fn take(scans: &[u16], block: bool) {
    for (i, bound) in BOUND.iter().enumerate() {
        bound.store(scans.contains(&(i as u16)), Relaxed);
    }
    BLOCK.store(block, Relaxed);
}

pub fn catch() {
    CAUGHT.store(0, Relaxed);
    CATCHING.store(true, Relaxed);
}

pub fn stop_catching() {
    CATCHING.store(false, Relaxed);
}

pub fn caught() -> Option<u16> {
    Some(CAUGHT.load(Relaxed) as u16).filter(|s| *s != 0)
}

/// The key's name in the user's keyboard layout.
pub fn name(scan: u16) -> String {
    let mut text = [0u16; 32];
    let code = ((scan as i32 & 0xFF) << 16) | ((scan as i32 >> 8 & 1) << 24);
    let n = unsafe { GetKeyNameTextW(code, text.as_mut_ptr(), text.len() as i32) };
    if n > 0 { String::from_utf16_lossy(&text[..n as usize]) } else { format!("Key {scan}") }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = &*(lparam as *const KBDLLHOOKSTRUCT);
        let pressed = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let extended = info.flags & LLKHF_EXTENDED != 0;
        let scan = (info.scanCode as usize & 0xFF) | if extended { 0x100 } else { 0 };
        let repeat = DOWN[scan].swap(pressed, Relaxed) && pressed;
        if CATCHING.load(Relaxed) && pressed {
            if !repeat && CAUGHT.load(Relaxed) == 0 {
                CAUGHT.store(scan as u32, Relaxed);
            }
            return 1;
        }
        let ctrl = GetAsyncKeyState(VK_CONTROL as i32) < 0;
        if info.vkCode == VK_F9 as u32 {
            let repeat = F9_DOWN.swap(pressed, Relaxed);
            if pressed && !repeat && ctrl && ACTIVE.load(Relaxed) {
                PAUSED.fetch_xor(true, Relaxed);
            }
        } else if pressed
            // Releases always go through, so no key can get stuck elsewhere.
            // Ctrl shortcuts such as Ctrl+S keep working too.
            && !ctrl
            && BOUND[scan].load(Relaxed)
            && ACTIVE.load(Relaxed)
            && !PAUSED.load(Relaxed)
            && BLOCK.load(Relaxed)
        {
            return 1;
        }
    }
    CallNextHookEx(ptr::null_mut(), code, wparam, lparam)
}

pub fn install() -> Result<()> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || unsafe {
        let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(ptr::null()), 0);
        let _ = tx.send(!h.is_null());
        // The hook only runs while this thread pumps messages.
        let mut msg: MSG = std::mem::zeroed();
        while !h.is_null() && GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {}
    });
    if !rx.recv()? {
        bail!("Windows refused the keyboard hook");
    }
    Ok(())
}
