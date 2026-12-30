//! Low-level keyboard hook: knows which bound keys are down, optionally hides
//! them from other programs, catches a key while binding, and handles the
//! Ctrl+F9 pause. Keys are scan codes, plus 0x100 for extended keys, and mouse
//! buttons follow from `MOUSE`.

use anyhow::{bail, Result};
use azoth_pad::binding::{MOUSE, MOUSE_NAMES};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::{ptr, sync::{mpsc, OnceLock}, thread, time::Duration};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE};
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

const BUTTONS: usize = MOUSE_NAMES.len();
const CODES: [u16; BUTTONS] = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2];
/// Mouse buttons the mouse hook has seen go down.
static CLICKED: [AtomicBool; BUTTONS] = [const { AtomicBool::new(false) }; BUTTONS];
static BOUND_BUTTONS: [AtomicBool; BUTTONS] = [const { AtomicBool::new(false) }; BUTTONS];
/// The mouse hook's thread, or 0 when there is none.
static MOUSE_THREAD: AtomicU32 = AtomicU32::new(0);

/// The hook knows about keys hidden from other programs, and Windows' own list
/// covers for it should the hook ever miss one.
pub fn down(scan: u16) -> bool {
    if let Some(button) = scan.checked_sub(MOUSE).map(usize::from).filter(|b| *b < BUTTONS) {
        return CLICKED[button].load(Relaxed) || unsafe { GetAsyncKeyState(CODES[button] as i32) } < 0;
    }
    DOWN.get(scan as usize).is_some_and(|d| d.load(Relaxed)) || windows_says_down(scan)
}

fn windows_says_down(scan: u16) -> bool {
    static CODES: OnceLock<Vec<u16>> = OnceLock::new();
    let codes = CODES.get_or_init(|| {
        (0..SCANS as u32).map(|s| {
            let scan = if s >= 0x100 { 0xE000 | (s & 0xFF) } else { s };
            unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) as u16 }
        }).collect()
    });
    let vk = codes.get(scan as usize).copied().unwrap_or(0);
    vk != 0 && unsafe { GetAsyncKeyState(vk as i32) } < 0
}

/// Windows doesn't call a program's keyboard hook while that program's own
/// window is focused and signed up for raw input. The window library
/// signs up when it starts, and nothing here needs it.
pub fn drop_raw_input() {
    let device = |usage| RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: RIDEV_REMOVE, hwndTarget: ptr::null_mut() };
    let (mouse, keyboard) = (2, 6);
    for usage in [mouse, keyboard] {
        unsafe { RegisterRawInputDevices(&device(usage), 1, size_of::<RAWINPUTDEVICE>() as u32) };
    }
}

pub fn take(scans: &[u16], block: bool) -> Result<()> {
    for (i, bound) in BOUND.iter().enumerate() {
        bound.store(scans.contains(&(i as u16)), Relaxed);
    }
    BLOCK.store(block, Relaxed);
    for (i, bound) in BOUND_BUTTONS.iter().enumerate() {
        bound.store(scans.contains(&(MOUSE + i as u16)), Relaxed);
    }
    // The mouse hook sees every movement, so only have one when it is needed.
    if block && scans.iter().any(|s| *s >= MOUSE) {
        hook_mouse()
    } else {
        release_mouse();
        Ok(())
    }
}

fn hook_mouse() -> Result<()> {
    if MOUSE_THREAD.load(Relaxed) != 0 {
        return Ok(());
    }
    let (tx, rx) = mpsc::channel();
    // A thread of its own, so nothing can hold up the pointer.
    thread::spawn(move || unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let mut msg: MSG = std::mem::zeroed();
        // Creates the message queue that `release_mouse` posts to.
        PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
        let h = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), GetModuleHandleW(ptr::null()), 0);
        let _ = tx.send((!h.is_null()).then(|| GetCurrentThreadId()));
        if !h.is_null() {
            while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {}
            UnhookWindowsHookEx(h);
        }
    });
    let Some(id) = rx.recv()? else { bail!("Windows refused the mouse hook") };
    MOUSE_THREAD.store(id, Relaxed);
    Ok(())
}

pub fn release_mouse() {
    let id = MOUSE_THREAD.swap(0, Relaxed);
    if id != 0 {
        unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
    }
    CLICKED.iter().for_each(|c| c.store(false, Relaxed));
}

/// Games hide the pointer while playing. When it shows, the user is in a menu
/// or on the desktop and has to be able to click.
fn pointer_hidden() -> bool {
    let mut info: CURSORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<CURSORINFO>() as u32;
    unsafe { GetCursorInfo(&mut info) != 0 && info.flags & CURSOR_SHOWING == 0 }
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let message = wparam as u32;
    if code == HC_ACTION as i32 && message != WM_MOUSEMOVE {
        let second = ((*(lparam as *const MSLLHOOKSTRUCT)).mouseData >> 16) as u16 == XBUTTON2;
        let change = match message {
            WM_LBUTTONDOWN => Some((0, true)),
            WM_LBUTTONUP => Some((0, false)),
            WM_RBUTTONDOWN => Some((1, true)),
            WM_RBUTTONUP => Some((1, false)),
            WM_MBUTTONDOWN => Some((2, true)),
            WM_MBUTTONUP => Some((2, false)),
            WM_XBUTTONDOWN => Some((3 + second as usize, true)),
            WM_XBUTTONUP => Some((3 + second as usize, false)),
            _ => None,
        };
        if let Some((button, pressed)) = change {
            CLICKED[button].store(pressed, Relaxed);
            if pressed
                && BOUND_BUTTONS[button].load(Relaxed)
                && ACTIVE.load(Relaxed)
                && !PAUSED.load(Relaxed)
                && BLOCK.load(Relaxed)
                && pointer_hidden()
            {
                return 1;
            }
        }
    }
    CallNextHookEx(ptr::null_mut(), code, wparam, lparam)
}

pub fn catch() {
    CAUGHT.store(0, Relaxed);
    CATCHING.store(true, Relaxed);
}

pub fn stop_catching() {
    CATCHING.store(false, Relaxed);
}

pub fn caught() -> Option<u16> {
    Some(CAUGHT.load(Relaxed) as u16)
        .filter(|s| *s != 0)
        .or_else(|| (1..SCANS as u16).find(|s| windows_says_down(*s)))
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

/// Presses keys with the program's own window focused and reports whether the
/// hook saw them. Run by `azoth-pad --check-keys` in the automatic build.
pub fn check() -> Result<(), String> {
    let press = |scan: u16, flags: u32| unsafe {
        let mut input: INPUT = std::mem::zeroed();
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki.wScan = scan;
        input.Anonymous.ki.dwFlags = KEYEVENTF_SCANCODE | flags;
        SendInput(1, &input, size_of::<INPUT>() as i32);
        thread::sleep(Duration::from_millis(200));
    };
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut owner) };
    if owner != unsafe { GetCurrentProcessId() } {
        return Err("the window isn't focused, so this proves nothing".into());
    }
    install().map_err(|e| e.to_string())?;
    let hook_says = |scan: usize| DOWN[scan].load(Relaxed);
    press(0x11, 0);
    press(0x20, 0);
    let both = (hook_says(0x11), hook_says(0x20), windows_says_down(0x11), windows_says_down(0x20));
    press(0x11, KEYEVENTF_KEYUP);
    press(0x20, KEYEVENTF_KEYUP);
    let released = (down(0x11), down(0x20));
    catch();
    press(0x39, 0);
    let caught = CAUGHT.load(Relaxed);
    press(0x39, KEYEVENTF_KEYUP);
    stop_catching();
    let result = format!("W+D (hook, hook, Windows, Windows) {both:?}, after release {released:?}, caught {caught:#x} {:?}", name(0x39));
    if both != (true, true, true, true) || released != (false, false) || caught != 0x39 {
        return Err(result);
    }

    // The same for a mouse button, with hiding on.
    let click = |flags: u32| unsafe {
        let mut input: INPUT = std::mem::zeroed();
        input.r#type = INPUT_MOUSE;
        input.Anonymous.mi.dwFlags = flags;
        input.Anonymous.mi.mouseData = XBUTTON2 as _;
        SendInput(1, &input, size_of::<INPUT>() as i32);
        thread::sleep(Duration::from_millis(200));
    };
    take(&[MOUSE + 4], true).map_err(|e| e.to_string())?;
    click(MOUSEEVENTF_XDOWN);
    let pressed = (CLICKED[4].load(Relaxed), down(MOUSE + 4), down(MOUSE + 3));
    click(MOUSEEVENTF_XUP);
    let after = down(MOUSE + 4);
    release_mouse();
    if pressed == (true, true, false) && !after { Ok(()) } else { Err(format!("mouse 5: {pressed:?}, after release {after}")) }
}
