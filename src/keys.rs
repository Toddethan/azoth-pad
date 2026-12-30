//! Low-level keyboard hook: tracks WASD as on/off keys, optionally hides them
//! from other programs, and handles the Ctrl+F9 pause.

use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::{ptr, sync::mpsc, thread};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_F9};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The controller is running, so WASD belongs to the stick.
pub static ACTIVE: AtomicBool = AtomicBool::new(false);
pub static PAUSED: AtomicBool = AtomicBool::new(false);
pub static BLOCK: AtomicBool = AtomicBool::new(false);
static F9_DOWN: AtomicBool = AtomicBool::new(false);
static DOWN: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];

pub fn down() -> [bool; 4] {
    std::array::from_fn(|i| DOWN[i].load(Relaxed))
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let vk = (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode;
        let pressed = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let ctrl = GetAsyncKeyState(VK_CONTROL as i32) < 0;
        if vk == VK_F9 as u32 {
            let repeat = F9_DOWN.swap(pressed, Relaxed);
            if pressed && !repeat && ctrl && ACTIVE.load(Relaxed) {
                PAUSED.fetch_xor(true, Relaxed);
            }
        } else if let Some(i) = b"WASD".iter().position(|&k| k as u32 == vk) {
            DOWN[i].store(pressed, Relaxed);
            // Releases always go through, so no key can get stuck elsewhere.
            // Ctrl shortcuts such as Ctrl+S keep working too.
            if pressed && !ctrl && ACTIVE.load(Relaxed) && !PAUSED.load(Relaxed) && BLOCK.load(Relaxed) {
                return 1;
            }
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
