use anyhow::{anyhow, bail, Context, Result};
use image::RgbaImage;
use std::collections::BTreeMap;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use vrt_core::adapter::{Adapter, Capabilities, EnvInfo, InputAction, LaunchSpec, SessionInfo};
use vrt_core::model::{MouseButton, Rect};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask, GetGeometryReply, ImageFormat, MapState, Window, BUTTON_PRESS_EVENT,
    BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::xproto::{InputFocus, StackMode};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

pub struct X11Adapter {
    conn: RustConnection,
    root: Window,
    screen_w: u16,
    screen_h: u16,
    win: Option<Window>,
    child: Option<Child>,
    input_delay: Duration,
    keymap: Vec<(u8, Vec<u32>)>,
    keysyms_per_code: u8,
    /// XComposite available: capture from the window's offscreen pixmap, so
    /// windows covered by other windows are still captured correctly.
    composite: bool,
    ping_seq: std::cell::Cell<u32>,
}

/// How long the app gets to handle a focus change before input follows.
const FOCUS_SETTLE: Duration = Duration::from_millis(100);

fn keysym_named(name: &str) -> Option<u32> {
    let n = name.to_ascii_lowercase();
    Some(match n.as_str() {
        "ctrl" | "control" | "lctrl" => 0xffe3,
        "rctrl" => 0xffe4,
        "shift" | "lshift" => 0xffe1,
        "rshift" => 0xffe2,
        "alt" | "lalt" => 0xffe9,
        "ralt" | "altgr" => 0xffea,
        "win" | "super" | "meta" | "lwin" => 0xffeb,
        "enter" | "return" => 0xff0d,
        "esc" | "escape" => 0xff1b,
        "tab" => 0xff09,
        "space" => 0x20,
        "backspace" => 0xff08,
        "delete" | "del" => 0xffff,
        "insert" | "ins" => 0xff63,
        "home" => 0xff50,
        "end" => 0xff57,
        "pageup" | "pgup" => 0xff55,
        "pagedown" | "pgdn" => 0xff56,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "plus" => 0x2b,
        "minus" => 0x2d,
        _ => {
            if let Some(d) = n.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()) {
                if (1..=24).contains(&d) {
                    return Some(0xffbe + d - 1);
                }
            }
            let mut c = n.chars();
            match (c.next(), c.next()) {
                (Some(ch), None) if (' '..='~').contains(&ch) => ch as u32,
                _ => return None,
            }
        }
    })
}

impl X11Adapter {
    pub fn new() -> Result<Self> {
        let (conn, n) = x11rb::connect(None).context("connecting to the X server (is DISPLAY set? use Xvfb for headless)")?;
        let s = &conn.setup().roots[n];
        let (root, screen_w, screen_h) = (s.root, s.width_in_pixels, s.height_in_pixels);
        let min = conn.setup().min_keycode;
        let max = conn.setup().max_keycode;
        let km = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let per = km.keysyms_per_keycode as usize;
        let keymap = km.keysyms.chunks(per.max(1)).enumerate().map(|(i, syms)| (min + i as u8, syms.to_vec())).collect();
        let composite = conn.composite_query_version(0, 4).ok().and_then(|c| c.reply().ok()).is_some();
        Ok(X11Adapter {
            conn,
            root,
            screen_w,
            screen_h,
            win: None,
            child: None,
            input_delay: Duration::from_millis(30),
            keymap,
            keysyms_per_code: km.keysyms_per_keycode,
            composite,
            ping_seq: std::cell::Cell::new(0),
        })
    }

    fn atom(&self, name: &str) -> Result<u32> {
        Ok(self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }

    fn title(&self, w: Window) -> String {
        let utf8 = self.atom("UTF8_STRING").unwrap_or(0);
        let net = self.atom("_NET_WM_NAME").unwrap_or(0);
        for (prop, ty) in [(net, utf8), (AtomEnum::WM_NAME.into(), AtomEnum::STRING.into())] {
            if let Ok(Ok(r)) = self.conn.get_property(false, w, prop, ty, 0, 1024).map(|c| c.reply()) {
                if !r.value.is_empty() {
                    return String::from_utf8_lossy(&r.value).into_owned();
                }
            }
        }
        String::new()
    }

    fn find(&self, pid: Option<u32>, title: Option<&str>) -> Result<Option<Window>> {
        let pid_atom = self.atom("_NET_WM_PID")?;
        let mut stack = vec![self.root];
        // Windows can be destroyed while we walk the tree (SDL3 creates and drops
        // a helper window at startup), so a request that fails for one window
        // skips that window instead of failing the launch.
        while let Some(w) = stack.pop() {
            let tree = self.conn.query_tree(w)?.reply();
            if w == self.root {
                stack.extend(tree?.children.iter().copied());
                continue;
            }
            let Ok(tree) = tree else { continue };
            stack.extend(tree.children.iter().copied());
            let Ok(attr) = self.conn.get_window_attributes(w)?.reply() else { continue };
            if attr.map_state != MapState::VIEWABLE {
                continue;
            }
            if let Some(pid) = pid {
                let Ok(r) = self.conn.get_property(false, w, pid_atom, AtomEnum::CARDINAL, 0, 1)?.reply() else { continue };
                if r.value32().and_then(|mut v| v.next()) != Some(pid) {
                    continue;
                }
            }
            if let Some(t) = title {
                if !self.title(w).contains(t) {
                    continue;
                }
            }
            let Ok(g) = self.conn.get_geometry(w)?.reply() else { continue };
            if g.width > 1 && g.height > 1 {
                return Ok(Some(w));
            }
        }
        Ok(None)
    }

    /// Focus, redirect and place the window found at launch; returns its geometry.
    fn prepare(&mut self, w: Window, spec: &LaunchSpec) -> Result<GetGeometryReply> {
        self.win = Some(w);
        // Focus now, and wait until the app has handled it, so the first
        // click isn't taken for a focus click. SDL focuses its own window when
        // it maps it, so settle even when the focus is already there.
        self.focus(w)?;
        self.settle(w)?;
        if self.composite {
            // Automatic redirection keeps the window's content in an offscreen pixmap.
            let _ = self.conn.composite_redirect_window(w, Redirect::AUTOMATIC);
            self.conn.flush()?;
        }
        if let Some(ws) = spec.window {
            self.conn.configure_window(w, &ConfigureWindowAux::new().x(ws.x).y(ws.y).width(ws.width).height(ws.height))?;
            self.conn.flush()?;
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(self.conn.get_geometry(w)?.reply()?)
    }

    fn win(&self) -> Result<Window> {
        self.win.ok_or_else(|| anyhow!("no target window (missing launch step?)"))
    }

    fn origin(&self, w: Window) -> Result<(i16, i16)> {
        let t = self.conn.translate_coordinates(w, self.root, 0, 0)?.reply()?;
        Ok((t.dst_x, t.dst_y))
    }

    fn fake(&self, ty: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.conn.xtest_fake_input(ty, detail, 0, self.root, x, y, 0)?;
        self.conn.flush()?;
        Ok(())
    }

    fn move_to(&self, w: Window, x: i32, y: i32) -> Result<()> {
        let (ox, oy) = self.origin(w)?;
        self.fake(MOTION_NOTIFY_EVENT, 0, ox + x as i16, oy + y as i16)?;
        std::thread::sleep(Duration::from_millis(10));
        Ok(())
    }

    /// (keycode, needs shift)
    fn keycode(&self, sym: u32) -> Option<(u8, bool)> {
        for (code, syms) in &self.keymap {
            if syms.first() == Some(&sym) {
                return Some((*code, false));
            }
        }
        // Letters are usually listed as lowercase in column 0.
        if (0x41..=0x5a).contains(&sym) {
            return self.keycode(sym + 0x20).map(|(c, _)| (c, true));
        }
        for (code, syms) in &self.keymap {
            if syms.get(1) == Some(&sym) {
                return Some((*code, true));
            }
        }
        None
    }

    /// Map an unused keycode to `sym` (e.g. a Hangul syllable) so XTEST can type it.
    fn temp_keycode(&mut self, sym: u32) -> Result<u8> {
        let spare = self
            .keymap
            .iter()
            .rev()
            .find(|(_, syms)| syms.iter().all(|s| *s == 0))
            .map(|(c, _)| *c)
            .ok_or_else(|| anyhow!("no free keycode to type unicode characters"))?;
        let per = self.keysyms_per_code.max(1) as usize;
        let syms = vec![sym; per];
        self.conn.change_keyboard_mapping(1, spare, per as u8, &syms)?;
        self.conn.sync()?;
        // Clients refresh their keymap on MappingNotify; give them a moment.
        std::thread::sleep(Duration::from_millis(60));
        Ok(spare)
    }

    fn release_temp_keycode(&mut self, code: u8) -> Result<()> {
        let per = self.keysyms_per_code.max(1) as usize;
        self.conn.change_keyboard_mapping(1, code, per as u8, &vec![0u32; per])?;
        self.conn.sync()?;
        Ok(())
    }

    /// Raise and focus `w` if it isn't already. SDL2's X11 backend drops a
    /// click that arrives within 10 ms of FocusIn (a "focus click"), and a
    /// busy app reads both from one batch, so after a focus change we give it
    /// time to handle FocusIn before any input follows.
    fn focus(&self, w: Window) -> Result<()> {
        let focused = self.conn.get_input_focus()?.reply()?.focus == w;
        let on_top = self.conn.query_tree(self.root)?.reply()?.children.last() == Some(&w);
        if !on_top {
            self.conn.configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        }
        if !focused {
            self.conn.set_input_focus(InputFocus::PARENT, w, x11rb::CURRENT_TIME)?;
        }
        if !(focused && on_top) {
            self.settle(w)?;
        }
        Ok(())
    }

    /// Wait until the app has handled its pending events (FocusIn included),
    /// then a bit more to get past SDL2's 10 ms focus-click window.
    fn settle(&self, w: Window) -> Result<()> {
        self.conn.sync()?;
        if !self.ping(w)? {
            std::thread::sleep(FOCUS_SETTLE);
        }
        std::thread::sleep(Duration::from_millis(30));
        Ok(())
    }

    /// Round trip through the app's event queue with `_NET_WM_PING`: the app
    /// answers only after it has handled everything queued before the ping
    /// (here: FocusIn). Returns false when the app doesn't speak the protocol
    /// or doesn't answer within 3 s.
    fn ping(&self, w: Window) -> Result<bool> {
        let (proto, ping) = (self.atom("WM_PROTOCOLS")?, self.atom("_NET_WM_PING")?);
        let supported = self
            .conn
            .get_property(false, w, proto, AtomEnum::ATOM, 0, 64)?
            .reply()
            .map(|r| r.value32().is_some_and(|mut v| v.any(|a| a == ping)))
            .unwrap_or(false);
        if !supported {
            return Ok(false);
        }
        // The answer is sent to the root window; listen there (SubstructureNotify
        // can be shared with other clients, unlike SubstructureRedirect).
        self.conn.change_window_attributes(self.root, &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY))?;
        let token = self.ping_seq.get().wrapping_add(1);
        self.ping_seq.set(token);
        let ev = ClientMessageEvent::new(32, w, proto, [ping, token, w, 0, 0]);
        self.conn.send_event(false, w, EventMask::NO_EVENT, ev)?;
        self.conn.flush()?;
        let t0 = Instant::now();
        let mut answered = false;
        while t0.elapsed() < Duration::from_secs(3) {
            match self.conn.poll_for_event()? {
                Some(Event::ClientMessage(e)) if e.type_ == proto => {
                    let d = e.data.as_data32();
                    if d[0] == ping && d[1] == token {
                        answered = true;
                        break;
                    }
                }
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        self.conn.change_window_attributes(self.root, &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT))?;
        self.conn.flush()?;
        while self.conn.poll_for_event()?.is_some() {}
        Ok(answered)
    }

    fn tap(&self, codes: &[u8]) -> Result<()> {
        for c in codes {
            self.fake(KEY_PRESS_EVENT, *c, 0, 0)?;
            std::thread::sleep(Duration::from_millis(15));
        }
        for c in codes.iter().rev() {
            self.fake(KEY_RELEASE_EVENT, *c, 0, 0)?;
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }
}

fn button(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
    }
}

impl Adapter for X11Adapter {
    fn capabilities(&mut self) -> Result<Capabilities> {
        Ok(Capabilities {
            adapter: "x11".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            inputs: ["click", "mouse_move", "drag", "scroll", "key", "type"].map(String::from).to_vec(),
            capture_region: true,
            attach: true,
            notes: vec![format!("capture: XGetImage{}; input: XTEST", if self.composite { " via XComposite" } else { "" })],
            record: false,
        })
    }

    fn environment(&mut self) -> Result<EnvInfo> {
        let os_version = std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).unwrap_or_default();
        Ok(EnvInfo {
            os: "linux".into(),
            os_version,
            host: vrt_core::runner::hostname(),
            screen_width: self.screen_w as u32,
            screen_height: self.screen_h as u32,
            dpi: 96,
            problems: vec![],
            warnings: vec![],
        })
    }

    fn launch(&mut self, spec: &LaunchSpec) -> Result<SessionInfo> {
        self.close()?;
        if let Some(ms) = spec.options.get("input_delay_ms").and_then(|v| v.as_u64()) {
            self.input_delay = Duration::from_millis(ms);
        }
        let pid = match &spec.path {
            Some(path) => {
                let mut cmd = Command::new(path);
                cmd.args(&spec.args).envs(&spec.env);
                if let Some(c) = &spec.cwd {
                    cmd.current_dir(c);
                }
                let child = cmd.spawn().with_context(|| format!("starting {path}"))?;
                let pid = child.id();
                self.child = Some(child);
                Some(pid)
            }
            None if spec.window_title.is_some() => None,
            None => bail!("target needs `path` (launch) or `window_title` (attach)"),
        };
        let by_pid = if spec.window_title.is_some() { None } else { pid };
        let t0 = Instant::now();
        let (w, g) = loop {
            let w = loop {
                if let Some(w) = self.find(by_pid, spec.window_title.as_deref())? {
                    break w;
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
            // SDL3 can destroy its first window and map a new one right after
            // start (e.g. when the renderer needs a different visual). If the
            // window we found is gone, look for the new one.
            match self.prepare(w, spec) {
                Ok(g) => break (w, g),
                Err(_) if self.conn.get_window_attributes(w)?.reply().is_err() && t0.elapsed() < Duration::from_millis(spec.startup_timeout_ms) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e),
            }
        };
        let mut details = BTreeMap::new();
        details.insert("window".into(), format!("0x{w:x}"));
        Ok(SessionInfo { pid, window: Some(w as u64), title: self.title(w), width: g.width as u32, height: g.height as u32, dpi: 96, details })
    }

    fn capture(&mut self, region: Option<Rect>) -> Result<RgbaImage> {
        let w = self.win()?;
        let g = self.conn.get_geometry(w)?.reply().context("target window is gone")?;
        let r = region.unwrap_or(Rect { x: 0, y: 0, w: g.width as u32, h: g.height as u32 });
        let img = if self.composite {
            let pix = self.conn.generate_id()?;
            self.conn.composite_name_window_pixmap(w, pix)?;
            let img = self.conn.get_image(ImageFormat::Z_PIXMAP, pix, r.x as i16, r.y as i16, r.w as u16, r.h as u16, !0)?.reply();
            let _ = self.conn.free_pixmap(pix);
            img?
        } else {
            self.conn.get_image(ImageFormat::Z_PIXMAP, w, r.x as i16, r.y as i16, r.w as u16, r.h as u16, !0)?.reply()?
        };
        if img.depth != 24 && img.depth != 32 {
            bail!("unsupported window depth {}", img.depth);
        }
        let n = (r.w * r.h) as usize;
        if img.data.len() < n * 4 {
            bail!("short image data ({} bytes for {}x{})", img.data.len(), r.w, r.h);
        }
        let mut out = RgbaImage::new(r.w, r.h);
        for (i, px) in out.pixels_mut().enumerate() {
            let s = &img.data[i * 4..i * 4 + 4];
            *px = image::Rgba([s[2], s[1], s[0], 255]);
        }
        Ok(out)
    }

    fn input(&mut self, action: &InputAction) -> Result<()> {
        let w = self.win()?;
        // Raise and focus the target first so input never leaks to another window.
        self.focus(w)?;
        match action {
            InputAction::Click { x, y, button: b, double } => {
                self.move_to(w, *x, *y)?;
                for _ in 0..if *double { 2 } else { 1 } {
                    self.fake(BUTTON_PRESS_EVENT, button(*b), 0, 0)?;
                    std::thread::sleep(Duration::from_millis(20));
                    self.fake(BUTTON_RELEASE_EVENT, button(*b), 0, 0)?;
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            InputAction::MouseMove { x, y } => self.move_to(w, *x, *y)?,
            InputAction::Drag { from, to, button: b } => {
                self.move_to(w, from[0], from[1])?;
                self.fake(BUTTON_PRESS_EVENT, button(*b), 0, 0)?;
                for i in 1..=10 {
                    self.move_to(w, from[0] + (to[0] - from[0]) * i / 10, from[1] + (to[1] - from[1]) * i / 10)?;
                }
                self.fake(BUTTON_RELEASE_EVENT, button(*b), 0, 0)?;
            }
            InputAction::Scroll { x, y, dx, dy } => {
                self.move_to(w, *x, *y)?;
                let mut clicks = vec![];
                clicks.extend(std::iter::repeat_n(if *dy > 0 { 4 } else { 5 }, dy.unsigned_abs() as usize));
                clicks.extend(std::iter::repeat_n(if *dx > 0 { 7 } else { 6 }, dx.unsigned_abs() as usize));
                for b in clicks {
                    self.fake(BUTTON_PRESS_EVENT, b, 0, 0)?;
                    self.fake(BUTTON_RELEASE_EVENT, b, 0, 0)?;
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            InputAction::Key { key } => {
                let mut codes = vec![];
                for part in key.split('+').map(str::trim) {
                    let sym = keysym_named(part).ok_or_else(|| anyhow!("unknown key {part:?} in {key:?}"))?;
                    let (c, _) = self.keycode(sym).ok_or_else(|| anyhow!("no keycode for {part:?}"))?;
                    codes.push(c);
                }
                self.tap(&codes)?;
            }
            InputAction::Type { text } => {
                let shift = self.keycode(0xffe1).map(|c| c.0);
                for ch in text.chars() {
                    let sym = match ch {
                        '\n' => 0xff0d,
                        c if (c as u32) < 0x100 => c as u32,
                        // X11 Unicode keysyms: 0x01000000 + code point.
                        c => 0x0100_0000 + c as u32,
                    };
                    match self.keycode(sym) {
                        Some((c, needs_shift)) => match (needs_shift, shift) {
                            (true, Some(s)) => self.tap(&[s, c])?,
                            _ => self.tap(&[c])?,
                        },
                        None => {
                            let c = self.temp_keycode(sym)?;
                            let r = self.tap(&[c]);
                            self.release_temp_keycode(c)?;
                            r?;
                        }
                    }
                }
            }
        }
        std::thread::sleep(self.input_delay);
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        if let (Some(w), true) = (self.win.take(), self.child.is_some()) {
            if let (Ok(proto), Ok(del)) = (self.atom("WM_PROTOCOLS"), self.atom("WM_DELETE_WINDOW")) {
                let ev = ClientMessageEvent::new(32, w, proto, [del, 0, 0, 0, 0]);
                let _ = self.conn.send_event(false, w, EventMask::NO_EVENT, ev);
                let _ = self.conn.flush();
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
