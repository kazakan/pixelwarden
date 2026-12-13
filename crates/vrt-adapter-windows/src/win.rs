//! Windows implementation. Compiled only on Windows.
//!
//! All coordinates are physical pixels: the process declares per-monitor DPI
//! awareness (v2) before touching any window.

use crate::keys::{parse_chord, Vk};
use anyhow::{anyhow, bail, Context, Result};
use image::RgbaImage;
use std::collections::BTreeMap;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use vrt_core::adapter::{Adapter, Capabilities, EnvInfo, InputAction, LaunchSpec, SessionInfo};
use vrt_core::model::{MouseButton, Rect};

use windows::core::{factory, Interface, BOOL};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, SRCCOPY,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS, PW_CLIENTONLY};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetAncestor, GetClientRect, GetForegroundWindow, GetSystemMetrics, GetWindow, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, WindowFromPoint, GA_ROOT, GW_OWNER, HWND_NOTOPMOST, HWND_TOPMOST, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE, WM_CLOSE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    /// Windows.Graphics.Capture, falling back to the screen if it fails.
    Auto,
    Wgc,
    PrintWindow,
    Screen,
}

pub struct WinAdapter {
    hwnd: Option<HWND>,
    child: Option<Child>,
    backend: Backend,
    input_delay: Duration,
    warned_fallback: bool,
    /// We made the target topmost so that a covering window can't take its mouse input.
    topmost: bool,
    recorder: Option<crate::rec::Recorder>,
    /// Machine-wide input lock shared with other adapter processes (None = `options.input_lock: false`).
    input_lock: Option<crate::lock::InputLock>,
    /// Our claim on `hwnd`, so that parallel adapters leave the window alone.
    claim: Option<crate::lock::Claim>,
    /// Also hold the input lock and focus the window for screenshots (`options.focus_capture`).
    focus_capture: bool,
}

impl WinAdapter {
    pub fn new() -> Result<Self> {
        unsafe {
            // Physical pixel coordinates everywhere. Fails harmlessly if already set by a manifest.
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            // Keep the machine and display awake while the adapter runs (nightly runs).
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        }
        Ok(WinAdapter {
            hwnd: None,
            child: None,
            backend: Backend::Auto,
            input_delay: Duration::from_millis(30),
            warned_fallback: false,
            topmost: false,
            recorder: None,
            input_lock: Some(crate::lock::InputLock::open()?),
            claim: None,
            focus_capture: false,
        })
    }

    /// Take the machine-wide input lock (see `crate::lock`).
    fn lock_input(&self) -> Result<Option<crate::lock::InputGuard>> {
        self.input_lock.as_ref().map(|l| l.acquire(crate::lock::WAIT)).transpose()
    }

    fn hwnd(&self) -> Result<HWND> {
        let h = self.hwnd.ok_or_else(|| anyhow!("no target window (missing launch step?)"))?;
        if !unsafe { IsWindow(Some(h)) }.as_bool() {
            bail!("target window is gone (the app exited or crashed)");
        }
        Ok(h)
    }

    fn client_rect_screen(&self, h: HWND) -> Result<(i32, i32, u32, u32)> {
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(h, &mut rc)?;
            let mut p = POINT { x: 0, y: 0 };
            let _ = ClientToScreen(h, &mut p);
            Ok((p.x, p.y, (rc.right - rc.left).max(0) as u32, (rc.bottom - rc.top).max(0) as u32))
        }
    }

    fn focus(&self, h: HWND) {
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            if GetForegroundWindow() == h {
                return;
            }
            // Foreground lock workaround: attach to the foreground thread's input queue.
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
            if attached {
                let _ = AttachThreadInput(me, fg_thread, false);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    fn send(&self, inputs: &[INPUT]) -> Result<()> {
        let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        if n as usize != inputs.len() {
            bail!("SendInput injected {n}/{} events (blocked by UIPI? run vrt at the same integrity level as the target)", inputs.len());
        }
        Ok(())
    }

    fn mouse_to(&self, h: HWND, x: i32, y: i32) -> Result<INPUT> {
        let (cx, cy, _, _) = self.client_rect_screen(h)?;
        let (sx, sy) = (cx + x, cy + y);
        let (vx, vy, vw, vh) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2),
                GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2),
            )
        };
        // Map to 0..65535 over the virtual desktop; round to the pixel center.
        let nx = (((sx - vx) as i64 * 65535 + (vw as i64 - 1) / 2) / (vw as i64 - 1)) as i32;
        let ny = (((sy - vy) as i64 * 65535 + (vh as i64 - 1) / 2) / (vh as i64 - 1)) as i32;
        Ok(mouse(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK))
    }

    /// The top-level window that would receive a mouse event at this client
    /// point, if it is not the target.
    fn covering_window(&self, h: HWND, x: i32, y: i32) -> Result<Option<HWND>> {
        let (cx, cy, _, _) = self.client_rect_screen(h)?;
        let w = unsafe { WindowFromPoint(POINT { x: cx + x, y: cy + y }) };
        if w.is_invalid() {
            return Ok(Some(w));
        }
        let root = unsafe { GetAncestor(w, GA_ROOT) };
        Ok(if root == h { None } else { Some(root) })
    }

    /// SendInput mouse events go to whatever window is on top at that point. If
    /// another window (often an always-on-top one) covers the point, make the
    /// target topmost; if it is still covered, fail instead of clicking elsewhere.
    fn ensure_reachable(&mut self, h: HWND, x: i32, y: i32) -> Result<()> {
        if self.covering_window(h, x, y)?.is_none() {
            return Ok(());
        }
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        self.topmost = true;
        std::thread::sleep(Duration::from_millis(50));
        match self.covering_window(h, x, y)? {
            None => Ok(()),
            Some(o) if o.is_invalid() => bail!("client point ({x},{y}) is outside the screen; mouse input can't reach it"),
            Some(o) => bail!(
                "client point ({x},{y}) is covered by another window \"{}\"; mouse input would go to that window",
                window_title(o)
            ),
        }
    }

    fn capture_client(&mut self, h: HWND) -> Result<RgbaImage> {
        match self.backend {
            Backend::Wgc => capture_wgc(h),
            Backend::PrintWindow => capture_printwindow(h, self.client_rect_screen(h)?),
            Backend::Screen => capture_screen(self.client_rect_screen(h)?),
            Backend::Auto => match capture_wgc(h) {
                Ok(img) => Ok(img),
                Err(e) => {
                    if !self.warned_fallback {
                        eprintln!("[windows] Windows.Graphics.Capture failed ({e:#}); using screen capture. Keep the target window on top.");
                        self.warned_fallback = true;
                    }
                    capture_screen(self.client_rect_screen(h)?)
                }
            },
        }
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn key(k: Vk, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(k.code as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if k.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    // Both the virtual key and the scan code: SDL reads the scan code from lParam.
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(k.code), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn unicode(unit: u16, up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn buttons(b: MouseButton) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) {
    match b {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    }
}

fn window_title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

struct Search {
    pid: Option<u32>,
    title: Option<String>,
    /// Skip windows another adapter has claimed (when launching a new copy).
    skip_claimed: bool,
    found: Vec<HWND>,
}

unsafe extern "system" fn enum_cb(h: HWND, lp: LPARAM) -> BOOL {
    let s = &mut *(lp.0 as *mut Search);
    if !IsWindowVisible(h).as_bool() {
        return true.into();
    }
    // Top-level, unowned windows only (skip tooltips, dialogs owned by others).
    if GetWindow(h, GW_OWNER).map(|o| !o.is_invalid()).unwrap_or(false) {
        return true.into();
    }
    if let Some(pid) = s.pid {
        let mut p = 0u32;
        GetWindowThreadProcessId(h, Some(&mut p));
        if p != pid {
            return true.into();
        }
    }
    if let Some(t) = &s.title {
        if !window_title(h).contains(t.as_str()) {
            return true.into();
        }
    }
    let mut rc = RECT::default();
    // A newly launched copy never takes a window that another adapter drives (parallel runs).
    if GetClientRect(h, &mut rc).is_ok() && rc.right - rc.left > 1 && rc.bottom - rc.top > 1 && !(s.skip_claimed && crate::lock::is_claimed(h)) {
        s.found.push(h);
    }
    true.into()
}

fn find_window(pid: Option<u32>, title: Option<&str>, skip_claimed: bool) -> Option<HWND> {
    let mut s = Search { pid, title: title.map(String::from), skip_claimed, found: vec![] };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut s as *mut Search as isize));
    }
    // EnumWindows walks in Z order; the first match is the top-most.
    s.found.into_iter().next()
}

/// Resize so that the *client* area is exactly w x h, and move it to (x, y).
fn set_client_size(h: HWND, x: i32, y: i32, w: u32, ht: u32) -> Result<()> {
    unsafe {
        for _ in 0..3 {
            let mut wr = RECT::default();
            let mut cr = RECT::default();
            GetWindowRect(h, &mut wr)?;
            GetClientRect(h, &mut cr)?;
            let (cw, ch) = ((cr.right - cr.left) as u32, (cr.bottom - cr.top) as u32);
            if cw == w && ch == ht {
                // Still move to the requested position.
                SetWindowPos(h, None, x, y, wr.right - wr.left, wr.bottom - wr.top, SWP_NOZORDER | SWP_NOACTIVATE)?;
                return Ok(());
            }
            let bw = (wr.right - wr.left) - cw as i32;
            let bh = (wr.bottom - wr.top) - ch as i32;
            SetWindowPos(h, None, x, y, w as i32 + bw, ht as i32 + bh, SWP_NOZORDER | SWP_NOACTIVATE)?;
            std::thread::sleep(Duration::from_millis(100));
        }
        let mut cr = RECT::default();
        GetClientRect(h, &mut cr)?;
        bail!(
            "could not set client size to {w}x{ht} (got {}x{}); the app may not be resizable — set target.window to its native size",
            cr.right - cr.left,
            cr.bottom - cr.top
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn bgra_to_rgba(src: &[u8], width: u32, height: u32, pitch: usize, ox: u32, oy: u32, w: u32, h: u32) -> Result<RgbaImage> {
    if ox + w > width || oy + h > height {
        bail!("client area {w}x{h}+{ox}+{oy} outside captured frame {width}x{height}");
    }
    let mut out = RgbaImage::new(w, h);
    let dst = out.as_mut();
    for y in 0..h as usize {
        let row = &src[(oy as usize + y) * pitch..];
        for x in 0..w as usize {
            let s = (ox as usize + x) * 4;
            let d = (y * w as usize + x) * 4;
            dst[d] = row[s + 2];
            dst[d + 1] = row[s + 1];
            dst[d + 2] = row[s];
            dst[d + 3] = 255;
        }
    }
    Ok(out)
}

fn create_d3d() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut last = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        match create_d3d_with(driver) {
            Ok(r) => return Ok(r),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap())
}

fn create_d3d_with(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut ctx = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )?;
    }
    Ok((device.ok_or_else(|| anyhow!("no D3D11 device"))?, ctx.ok_or_else(|| anyhow!("no D3D11 context"))?))
}

/// One-shot Windows.Graphics.Capture of a window, cropped to its client area.
/// A fresh session always delivers the current content as its first frame.
fn capture_wgc(h: HWND) -> Result<RgbaImage> {
    if !GraphicsCaptureSession::IsSupported()? {
        bail!("Windows.Graphics.Capture is not supported on this system");
    }
    let (device, ctx) = create_d3d()?;
    let dxgi: IDXGIDevice = device.cast()?;
    let d3d: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(h)? };
    let size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size)?;
    let session = pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsCursorCaptureEnabled(false); // Win10 2004+
    let _ = session.SetIsBorderRequired(false); // Win11; avoids the yellow border
    session.StartCapture()?;
    let t0 = Instant::now();
    let frame = loop {
        if let Ok(f) = pool.TryGetNextFrame() {
            break f;
        }
        if t0.elapsed() > Duration::from_secs(3) {
            let _ = session.Close();
            let _ = pool.Close();
            bail!("no frame from Windows.Graphics.Capture within 3 s (minimized window?)");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let result = (|| -> Result<RgbaImage> {
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let tex: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging: Option<ID3D11Texture2D> = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging))? };
        let staging = staging.ok_or_else(|| anyhow!("no staging texture"))?;
        unsafe { ctx.CopyResource(&staging, &tex) };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))? };
        let pitch = mapped.RowPitch as usize;
        let data = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, pitch * desc.Height as usize) };

        // The captured frame covers the window's visible frame bounds (title bar
        // included); crop to the client area.
        let mut frame_rc = RECT::default();
        unsafe {
            DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut frame_rc as *mut RECT as *mut _, std::mem::size_of::<RECT>() as u32)?;
        }
        let mut cr = RECT::default();
        unsafe { GetClientRect(h, &mut cr)? };
        let mut p = POINT { x: 0, y: 0 };
        unsafe {
            let _ = ClientToScreen(h, &mut p);
        }
        let ox = (p.x - frame_rc.left).max(0) as u32;
        let oy = (p.y - frame_rc.top).max(0) as u32;
        let cw = (cr.right - cr.left) as u32;
        let ch = (cr.bottom - cr.top) as u32;
        let content = frame.ContentSize()?;
        let fw = (content.Width as u32).min(desc.Width);
        let fh = (content.Height as u32).min(desc.Height);
        let img = bgra_to_rgba(data, fw, fh, pitch, ox, oy, cw.min(fw.saturating_sub(ox)), ch.min(fh.saturating_sub(oy)));
        unsafe { ctx.Unmap(&staging, 0) };
        img
    })();
    let _ = frame.Close();
    let _ = session.Close();
    let _ = pool.Close();
    result
}

struct Dib {
    mem: HDC,
    bmp: windows::Win32::Graphics::Gdi::HBITMAP,
    old: windows::Win32::Graphics::Gdi::HGDIOBJ,
    screen: HDC,
}

impl Dib {
    fn new(w: u32, h: u32) -> Result<Dib> {
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w as i32, h as i32);
            if bmp.is_invalid() {
                ReleaseDC(None, screen);
                let _ = DeleteDC(mem);
                bail!("CreateCompatibleBitmap failed");
            }
            let old = SelectObject(mem, bmp.into());
            Ok(Dib { mem, bmp, old, screen })
        }
    }

    fn read(&self, w: u32, h: u32) -> Result<RgbaImage> {
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let lines = unsafe { GetDIBits(self.mem, self.bmp, 0, h, Some(buf.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS) };
        if lines != h as i32 {
            bail!("GetDIBits returned {lines} lines");
        }
        bgra_to_rgba(&buf, w, h, (w * 4) as usize, 0, 0, w, h)
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.mem);
            ReleaseDC(None, self.screen);
        }
    }
}

/// PrintWindow with PW_RENDERFULLCONTENT (Win 8.1+), which also works for
/// many DirectX/OpenGL windows; plain GDI apps never need it.
fn capture_printwindow(h: HWND, (_, _, w, ht): (i32, i32, u32, u32)) -> Result<RgbaImage> {
    const PW_RENDERFULLCONTENT: u32 = 2;
    let dib = Dib::new(w, ht)?;
    let ok = unsafe { PrintWindow(h, dib.mem, PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | PW_RENDERFULLCONTENT)) };
    if !ok.as_bool() {
        bail!("PrintWindow failed");
    }
    dib.read(w, ht)
}

/// Copy the client area from the screen. Only correct when the window is on
/// top and unobstructed; used as the last resort.
fn capture_screen((x, y, w, h): (i32, i32, u32, u32)) -> Result<RgbaImage> {
    let dib = Dib::new(w, h)?;
    unsafe { BitBlt(dib.mem, 0, 0, w as i32, h as i32, Some(dib.screen), x, y, SRCCOPY)? };
    dib.read(w, h)
}

fn os_version() -> String {
    let mut v = OSVERSIONINFOW { dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    let st = unsafe { RtlGetVersion(&mut v) };
    if st.is_ok() {
        format!("{}.{}.{}", v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber)
    } else {
        "unknown".into()
    }
}

/// The input desktop can't be opened while the workstation is locked (or the
/// secure desktop / UAC prompt is up); capture and input don't work then.
fn desktop_locked() -> bool {
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(DESKTOP_SWITCHDESKTOP.0)) {
            Ok(d) => {
                let _ = CloseDesktop(d);
                false
            }
            Err(_) => true,
        }
    }
}

impl Adapter for WinAdapter {
    fn capabilities(&mut self) -> Result<Capabilities> {
        Ok(Capabilities {
            adapter: "windows".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            inputs: ["click", "mouse_move", "drag", "scroll", "key", "type"].map(String::from).to_vec(),
            capture_region: true,
            attach: true,
            notes: vec![
                "capture: Windows.Graphics.Capture (options.capture: auto|wgc|printwindow|screen)".into(),
                "input: SendInput (virtual key + scan code)".into(),
                "record: low-level mouse and keyboard hooks".into(),
            ],
            record: true,
        })
    }

    fn environment(&mut self) -> Result<EnvInfo> {
        let (sw, sh, dpi) = unsafe { (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32, GetDpiForSystem()) };
        let mut problems = vec![];
        let mut warnings = vec![];
        if desktop_locked() {
            problems.push("the desktop is locked (or a secure desktop is shown): capture and input can't work. Disable automatic screen lock for nightly runs.".into());
        }
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            warnings.push("Windows.Graphics.Capture unavailable: falling back to screen capture (keep the target on top)".into());
        }
        Ok(EnvInfo {
            os: "windows".into(),
            os_version: os_version(),
            host: std::env::var("COMPUTERNAME").unwrap_or_default(),
            screen_width: sw,
            screen_height: sh,
            dpi,
            problems,
            warnings,
        })
    }

    fn launch(&mut self, spec: &LaunchSpec) -> Result<SessionInfo> {
        self.close()?;
        self.backend = match spec.options.get("capture").and_then(|v| v.as_str()).unwrap_or("auto") {
            "auto" => Backend::Auto,
            "wgc" => Backend::Wgc,
            "printwindow" => Backend::PrintWindow,
            "screen" => Backend::Screen,
            o => bail!("unknown options.capture {o:?} (auto, wgc, printwindow, screen)"),
        };
        if let Some(ms) = spec.options.get("input_delay_ms").and_then(|v| v.as_u64()) {
            self.input_delay = Duration::from_millis(ms);
        }
        let want_lock = spec.options.get("input_lock").and_then(|v| v.as_bool()).unwrap_or(true);
        if !want_lock {
            self.input_lock = None;
        } else if self.input_lock.is_none() {
            self.input_lock = Some(crate::lock::InputLock::open()?);
        }
        self.focus_capture = spec.options.get("focus_capture").and_then(|v| v.as_bool()).unwrap_or(false);
        // From starting the program until its window is claimed: no other
        // adapter may launch (and take our window) or move the focus.
        let _guard = self.lock_input()?;
        let mut details = BTreeMap::new();
        let pid = match &spec.path {
            Some(path) => {
                if let Ok(bytes) = std::fs::read(path) {
                    if let Ok(info) = vrt_core::pe::parse(&bytes) {
                        details.insert("sdl".into(), vrt_core::pe::detect_sdl(&bytes, &info).to_string());
                        details.insert("arch".into(), info.machine);
                    }
                }
                let mut cmd = Command::new(path);
                cmd.args(&spec.args).envs(&spec.env);
                // Don't let the app inherit our stdout: that is the RPC pipe to vrt, and an
                // app holding it keeps vrt waiting for the adapter's output after the adapter dies.
                cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                match &spec.cwd {
                    Some(c) => {
                        cmd.current_dir(c);
                    }
                    // SDL apps usually load assets relative to the exe.
                    None => {
                        if let Some(dir) = std::path::Path::new(path).parent() {
                            cmd.current_dir(dir);
                        }
                    }
                }
                let child = cmd.spawn().with_context(|| format!("starting {path}"))?;
                let pid = child.id();
                self.child = Some(child);
                Some(pid)
            }
            None => {
                if spec.window_title.is_none() {
                    bail!("target needs `path` (launch) or `window_title` (attach)");
                }
                None
            }
        };
        // When a title is given, match by title (launchers often spawn another process).
        let by_pid = if spec.window_title.is_some() { None } else { pid };
        let t0 = Instant::now();
        let hwnd = loop {
            // Attaching (no `path`) may join a window that another adapter drives.
            if let Some(h) = find_window(by_pid, spec.window_title.as_deref(), pid.is_some()) {
                break h;
            }
            if let Some(c) = &mut self.child {
                if let Some(st) = c.try_wait()? {
                    self.child = None;
                    bail!("target exited during startup with {st}");
                }
            }
            if t0.elapsed() > Duration::from_millis(spec.startup_timeout_ms) {
                bail!("no window appeared within {} ms", spec.startup_timeout_ms);
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        self.hwnd = Some(hwnd);
        self.claim = Some(crate::lock::Claim::new(hwnd)?);
        // Windows 11 rounds window corners, which clips the bottom corners of the
        // client area (and lets the desktop show through in screen capture).
        // Ask for square corners; ignored on Windows 10. Opt out with options.square_corners: false.
        if spec.options.get("square_corners").and_then(|v| v.as_bool()).unwrap_or(true) {
            let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &pref as *const DWM_WINDOW_CORNER_PREFERENCE as *const _,
                    std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
                );
            }
        }
        if let Some(w) = spec.window {
            set_client_size(hwnd, w.x, w.y, w.width, w.height)?;
        }
        self.focus(hwnd);
        let (_, _, cw, ch) = self.client_rect_screen(hwnd)?;
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        Ok(SessionInfo { pid, window: Some(hwnd.0 as usize as u64), title: window_title(hwnd), width: cw, height: ch, dpi, details })
    }

    fn capture(&mut self, region: Option<Rect>) -> Result<RgbaImage> {
        let h = self.hwnd()?;
        // Screen capture needs the window in front; so does an app that draws
        // differently without the focus (`options.focus_capture`).
        let in_front = self.focus_capture || self.backend == Backend::Screen || self.warned_fallback;
        let _guard = if in_front { self.lock_input()? } else { None };
        if in_front {
            self.focus(h);
        }
        let img = self.capture_client(h)?;
        match region {
            None => Ok(img),
            Some(r) => Ok(vrt_core::compare::crop(&img, Some(r))?),
        }
    }

    fn input(&mut self, action: &InputAction) -> Result<()> {
        let h = self.hwnd()?;
        // Held until the app has taken the events (input_delay at the end).
        let _guard = self.lock_input()?;
        self.focus(h);
        match action {
            InputAction::Click { x, y, button, double } => {
                let (down, up) = buttons(*button);
                self.ensure_reachable(h, *x, *y)?;
                let mv = self.mouse_to(h, *x, *y)?;
                self.send(&[mv])?;
                std::thread::sleep(Duration::from_millis(10));
                let times = if *double { 2 } else { 1 };
                for _ in 0..times {
                    self.send(&[mouse(0, 0, 0, down)])?;
                    std::thread::sleep(Duration::from_millis(20));
                    self.send(&[mouse(0, 0, 0, up)])?;
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            InputAction::MouseMove { x, y } => {
                self.ensure_reachable(h, *x, *y)?;
                let mv = self.mouse_to(h, *x, *y)?;
                self.send(&[mv])?;
            }
            InputAction::Drag { from, to, button } => {
                let (down, up) = buttons(*button);
                self.ensure_reachable(h, from[0], from[1])?;
                self.ensure_reachable(h, to[0], to[1])?;
                self.send(&[self.mouse_to(h, from[0], from[1])?])?;
                self.send(&[mouse(0, 0, 0, down)])?;
                let steps = 10;
                for i in 1..=steps {
                    let x = from[0] + (to[0] - from[0]) * i / steps;
                    let y = from[1] + (to[1] - from[1]) * i / steps;
                    self.send(&[self.mouse_to(h, x, y)?])?;
                    std::thread::sleep(Duration::from_millis(15));
                }
                self.send(&[mouse(0, 0, 0, up)])?;
            }
            InputAction::Scroll { x, y, dx, dy } => {
                self.ensure_reachable(h, *x, *y)?;
                self.send(&[self.mouse_to(h, *x, *y)?])?;
                if *dy != 0 {
                    self.send(&[mouse(0, 0, dy * 120, MOUSEEVENTF_WHEEL)])?;
                }
                if *dx != 0 {
                    self.send(&[mouse(0, 0, dx * 120, MOUSEEVENTF_HWHEEL)])?;
                }
            }
            InputAction::Key { key: chord } => {
                let keys = parse_chord(chord).map_err(|e| anyhow!(e))?;
                let mut seq: Vec<INPUT> = keys.iter().map(|k| key(*k, false)).collect();
                seq.extend(keys.iter().rev().map(|k| key(*k, true)));
                // Send one event at a time with a short gap: games poll input per frame.
                for ev in seq {
                    self.send(&[ev])?;
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
            InputAction::Type { text } => {
                for unit in text.encode_utf16() {
                    self.send(&[unicode(unit, false), unicode(unit, true)])?;
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        std::thread::sleep(self.input_delay);
        Ok(())
    }

    fn record_start(&mut self) -> Result<()> {
        let h = self.hwnd()?;
        if let Some(r) = self.recorder.take() {
            r.stop();
        }
        self.focus(h);
        self.recorder = Some(crate::rec::Recorder::start(h)?);
        Ok(())
    }

    fn record_poll(&mut self) -> Result<Vec<vrt_core::adapter::RecordedEvent>> {
        Ok(self.recorder.as_ref().map(|r| r.poll()).unwrap_or_default())
    }

    fn record_stop(&mut self) -> Result<Vec<vrt_core::adapter::RecordedEvent>> {
        Ok(self.recorder.take().map(|r| r.stop()).unwrap_or_default())
    }

    fn close(&mut self) -> Result<()> {
        if let Some(r) = self.recorder.take() {
            r.stop();
        }
        self.claim = None;
        if let Some(h) = self.hwnd.take() {
            if std::mem::take(&mut self.topmost) && unsafe { IsWindow(Some(h)) }.as_bool() {
                unsafe {
                    let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
            if self.child.is_some() {
                unsafe {
                    let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        if let Some(mut c) = self.child.take() {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(3) {
                if c.try_wait()?.is_some() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        Ok(())
    }
}
