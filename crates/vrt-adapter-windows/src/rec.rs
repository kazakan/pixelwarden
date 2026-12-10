//! Recording what the user does in the target window, with low-level mouse
//! and keyboard hooks on a thread of their own.
//!
//! Only input that lands in a window of the target's process is kept (mouse
//! presses over it, keys while it is in the foreground). Input sent by
//! software (`SendInput`, including our own replay) is marked injected by
//! Windows and skipped. Mouse positions are converted to the target's client
//! coordinates, the same ones the steps use.
//!
//! `VRT_RECORD_INJECTED=1` keeps injected input too. It exists for automated
//! tests, where the "user" is another program sending input.

use crate::keys::name_of;
use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Instant;
use vrt_core::adapter::RecordedEvent;
use vrt_core::model::MouseButton;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ToUnicode};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetAncestor, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WindowFromPoint, GA_ROOT, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

const LLMHF_INJECTED: u32 = 0x01;
const LLKHF_INJECTED: u32 = 0x10;

struct State {
    hwnd: isize,
    pid: u32,
    t0: Instant,
    events: Vec<RecordedEvent>,
    /// ctrl, alt, shift, win
    mods: [bool; 4],
    /// A press of this button started in the target, so its release is kept too.
    pressed: [bool; 3],
    /// Wheel deltas not yet a whole notch (touchpads send small steps): x, y.
    wheel: [i32; 2],
    /// High surrogate of a character that arrives as two VK_PACKET events.
    surrogate: Option<u16>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static KEEP_INJECTED: AtomicBool = AtomicBool::new(false);

pub struct Recorder {
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

impl Recorder {
    pub fn start(hwnd: HWND) -> Result<Recorder> {
        let pid = pid_of(hwnd);
        KEEP_INJECTED.store(std::env::var("VRT_RECORD_INJECTED").is_ok_and(|v| v == "1"), Ordering::Relaxed);
        *STATE.lock().unwrap() =
            Some(State { hwnd: hwnd.0 as isize, pid, t0: Instant::now(), events: vec![], mods: [false; 4], pressed: [false; 3], wheel: [0; 2], surrogate: None });
        let (tx, rx) = mpsc::channel::<Result<u32, String>>();
        let thread = std::thread::spawn(move || unsafe {
            let module = GetModuleHandleW(None).ok().map(|m| m.into());
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
            let (mouse, keyboard) = match (mouse, keyboard) {
                (Ok(m), Ok(k)) => (m, k),
                (m, k) => {
                    if let Ok(m) = m {
                        let _ = UnhookWindowsHookEx(m);
                    }
                    if let Ok(k) = k {
                        let _ = UnhookWindowsHookEx(k);
                    }
                    let _ = tx.send(Err("could not install the input hooks".into()));
                    return;
                }
            };
            let _ = tx.send(Ok(GetCurrentThreadId()));
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
            let _ = UnhookWindowsHookEx(mouse);
            let _ = UnhookWindowsHookEx(keyboard);
        });
        let thread_id = rx.recv().map_err(|_| anyhow!("recorder thread died"))?.map_err(|e| anyhow!(e))?;
        Ok(Recorder { thread: Some(thread), thread_id })
    }

    pub fn poll(&self) -> Vec<RecordedEvent> {
        STATE.lock().unwrap().as_mut().map(|s| std::mem::take(&mut s.events)).unwrap_or_default()
    }

    pub fn stop(mut self) -> Vec<RecordedEvent> {
        self.shutdown();
        STATE.lock().unwrap().take().map(|s| s.events).unwrap_or_default()
    }

    fn shutdown(&mut self) {
        if let Some(t) = self.thread.take() {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn in_target(s: &State, pt: POINT) -> bool {
    unsafe {
        let h = WindowFromPoint(pt);
        if h.0.is_null() {
            return false;
        }
        let root = GetAncestor(h, GA_ROOT);
        root.0 as isize == s.hwnd || pid_of(root) == s.pid
    }
}

fn to_client(s: &State, pt: POINT) -> (i32, i32) {
    let mut p = pt;
    unsafe {
        let _ = ScreenToClient(HWND(s.hwnd as *mut _), &mut p);
    }
    (p.x, p.y)
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lp.0 as *const MSLLHOOKSTRUCT);
        if info.flags & LLMHF_INJECTED == 0 || KEEP_INJECTED.load(Ordering::Relaxed) {
            if let Ok(mut g) = STATE.lock() {
                if let Some(s) = g.as_mut() {
                    on_mouse(s, wp.0 as u32, info);
                }
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

fn on_mouse(s: &mut State, msg: u32, info: &MSLLHOOKSTRUCT) {
    let t = s.t0.elapsed().as_millis() as u64;
    let button = |i: usize| [MouseButton::Left, MouseButton::Right, MouseButton::Middle][i];
    let (down, idx) = match msg {
        WM_LBUTTONDOWN => (Some(true), 0),
        WM_LBUTTONUP => (Some(false), 0),
        WM_RBUTTONDOWN => (Some(true), 1),
        WM_RBUTTONUP => (Some(false), 1),
        WM_MBUTTONDOWN => (Some(true), 2),
        WM_MBUTTONUP => (Some(false), 2),
        _ => (None, 0),
    };
    match down {
        Some(true) => {
            if in_target(s, info.pt) {
                let (x, y) = to_client(s, info.pt);
                s.pressed[idx] = true;
                s.events.push(RecordedEvent::MouseDown { t, x, y, button: button(idx) });
            }
        }
        Some(false) => {
            if std::mem::take(&mut s.pressed[idx]) {
                let (x, y) = to_client(s, info.pt);
                s.events.push(RecordedEvent::MouseUp { t, x, y, button: button(idx) });
            }
        }
        None => {
            if (msg == WM_MOUSEWHEEL || msg == WM_MOUSEHWHEEL) && in_target(s, info.pt) {
                let axis = if msg == WM_MOUSEWHEEL { 1 } else { 0 };
                s.wheel[axis] += (info.mouseData >> 16) as u16 as i16 as i32;
                let notches = s.wheel[axis] / 120;
                s.wheel[axis] %= 120;
                if notches != 0 {
                    let (x, y) = to_client(s, info.pt);
                    let (dx, dy) = if axis == 1 { (0, notches) } else { (notches, 0) };
                    s.events.push(RecordedEvent::Wheel { t, x, y, dx, dy });
                }
            }
        }
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        if info.flags.0 & LLKHF_INJECTED == 0 || KEEP_INJECTED.load(Ordering::Relaxed) {
            if let Ok(mut g) = STATE.lock() {
                if let Some(s) = g.as_mut() {
                    on_key(s, wp.0 as u32, info);
                }
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

const VK_PACKET: u16 = 0xE7;

fn on_key(s: &mut State, msg: u32, info: &KBDLLHOOKSTRUCT) {
    let down = match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => true,
        WM_KEYUP | WM_SYSKEYUP => false,
        _ => return,
    };
    let vk = info.vkCode as u16;
    let m = match vk {
        0x11 | 0xA2 | 0xA3 => Some(0),
        0x12 | 0xA4 | 0xA5 => Some(1),
        0x10 | 0xA0 | 0xA1 => Some(2),
        0x5B | 0x5C => Some(3),
        _ => None,
    };
    if let Some(i) = m {
        s.mods[i] = down;
        return;
    }
    if !down || pid_of(unsafe { GetForegroundWindow() }) != s.pid {
        return;
    }
    // VK_PACKET: a character sent with KEYEVENTF_UNICODE (SendInput text,
    // some IMEs and on-screen keyboards). The UTF-16 unit is in scanCode;
    // ToUnicode knows nothing about it.
    if vk == VK_PACKET {
        let unit = info.scanCode as u16;
        let text = if (0xD800..0xDC00).contains(&unit) {
            s.surrogate = Some(unit);
            return;
        } else if let Some(high) = s.surrogate.take() {
            String::from_utf16_lossy(&[high, unit])
        } else {
            String::from_utf16_lossy(&[unit])
        };
        s.events.push(RecordedEvent::Key { t: s.t0.elapsed().as_millis() as u64, key: text.clone(), mods: vec![], text: Some(text) });
        return;
    }
    let [ctrl, alt, shift, win] = s.mods;
    let text = if !ctrl && !alt && !win {
        let mut state = [0u8; 256];
        if shift {
            state[0x10] = 0x80;
        }
        if unsafe { GetKeyState(0x14) } & 1 != 0 {
            state[0x14] = 1;
        }
        let mut buf = [0u16; 8];
        // Flag 4: do not change the keyboard state (dead keys stay pending for the app).
        let n = unsafe { ToUnicode(info.vkCode, info.scanCode, Some(&state), &mut buf, 4) };
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
    } else {
        None
    };
    let Some(key) = name_of(vk).or_else(|| text.clone()) else { return };
    let mods = [("ctrl", ctrl), ("alt", alt), ("shift", shift), ("win", win)].iter().filter(|(_, on)| *on).map(|(n, _)| n.to_string()).collect();
    s.events.push(RecordedEvent::Key { t: s.t0.elapsed().as_millis() as u64, key, mods, text });
}
