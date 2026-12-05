//! `vrt-adapter-mock`: a fake target app behind the real adapter protocol.
//!
//! It draws a deterministic 320x240 scene: a title bar, a "button" that
//! changes color with every click on it, and a page indicator advanced by the
//! `n` key. After each input it plays a short "animation" (a few frames with
//! a moving bar) so that screen stabilization is exercised.
//!
//! Launch options (target `options:` in vrt.yaml, or env vars):
//! * `variant: shift` / `VRT_MOCK_VARIANT=shift` — move the button by 3 px (a visual regression).
//! * `problem: "..."` — report an environment problem (like a locked screen).
//! * `VRT_MOCK_RECORD=<JSON array of RecordedEvent>` — claim `record` support and
//!   hand out these events as if the user had done them (for recorder tests).

use anyhow::{bail, Result};
use image::{Rgba, RgbaImage};
use vrt_core::adapter::{Adapter, Capabilities, EnvInfo, InputAction, LaunchSpec, RecordedEvent, SessionInfo};
use vrt_core::model::Rect;

const W: u32 = 320;
const H: u32 = 240;
const BUTTON: (i32, i32, i32, i32) = (40, 80, 120, 50);

#[derive(Default)]
struct Mock {
    running: bool,
    clicks: u32,
    page: u32,
    typed: usize,
    anim_left: u32,
    variant: String,
    problem: Option<String>,
    recorded: Vec<RecordedEvent>,
    /// The scripted events are handed out once per launch.
    played: bool,
}

fn fill(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, c: [u8; 4]) {
    for yy in y.max(0)..(y + h).min(H as i32) {
        for xx in x.max(0)..(x + w).min(W as i32) {
            img.put_pixel(xx as u32, yy as u32, Rgba(c));
        }
    }
}

impl Mock {
    fn render(&mut self) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(W, H, Rgba([235, 238, 242, 255]));
        fill(&mut img, 0, 0, W as i32, 30, [40, 60, 120, 255]);
        let shift = if self.variant == "shift" { 3 } else { 0 };
        let colors = [[200, 60, 60, 255], [60, 160, 80, 255], [60, 90, 200, 255]];
        let (bx, by, bw, bh) = BUTTON;
        fill(&mut img, bx + shift, by, bw, bh, colors[(self.clicks % 3) as usize]);
        // Page dots.
        for i in 0..4 {
            let c = if i == self.page % 4 { [30, 30, 30, 255] } else { [180, 180, 180, 255] };
            fill(&mut img, 200 + i as i32 * 20, 200, 10, 10, c);
        }
        // Typed characters as small blocks.
        for i in 0..self.typed.min(20) {
            fill(&mut img, 40 + i as i32 * 8, 160, 6, 10, [80, 80, 80, 255]);
        }
        if self.anim_left > 0 {
            let x = (self.anim_left * 40) as i32;
            fill(&mut img, x, 34, 30, 4, [255, 200, 0, 255]);
            self.anim_left -= 1;
        }
        img
    }

    fn need(&self) -> Result<()> {
        if !self.running {
            bail!("target is not running (missing launch step?)");
        }
        Ok(())
    }
}

impl Adapter for Mock {
    fn capabilities(&mut self) -> Result<Capabilities> {
        Ok(Capabilities {
            adapter: "mock".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            // VRT_MOCK_INPUTS=click,key restricts what the mock claims to support.
            inputs: match std::env::var("VRT_MOCK_INPUTS") {
                Ok(v) => v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                Err(_) => ["click", "mouse_move", "drag", "scroll", "key", "type"].map(String::from).to_vec(),
            },
            capture_region: true,
            attach: false,
            notes: vec!["simulated target".into()],
            record: std::env::var_os("VRT_MOCK_RECORD").is_some(),
        })
    }

    fn environment(&mut self) -> Result<EnvInfo> {
        Ok(EnvInfo {
            os: "mock".into(),
            os_version: "1".into(),
            host: "mock".into(),
            screen_width: 1920,
            screen_height: 1080,
            dpi: 96,
            problems: std::env::var("VRT_MOCK_PROBLEM").ok().into_iter().collect(),
            warnings: vec![],
        })
    }

    fn launch(&mut self, spec: &LaunchSpec) -> Result<SessionInfo> {
        self.variant = spec
            .options
            .get("variant")
            .and_then(|v| v.as_str().map(String::from))
            .or_else(|| std::env::var("VRT_MOCK_VARIANT").ok())
            .unwrap_or_default();
        self.problem = spec.options.get("problem").and_then(|v| v.as_str().map(String::from));
        if let Some(p) = &self.problem {
            bail!("{p}");
        }
        *self = Mock { running: true, anim_left: 3, variant: self.variant.clone(), ..Default::default() };
        Ok(SessionInfo { pid: Some(4242), window: Some(1), title: "Mock App".into(), width: W, height: H, dpi: 96, details: Default::default() })
    }

    fn capture(&mut self, region: Option<Rect>) -> Result<RgbaImage> {
        self.need()?;
        let img = self.render();
        Ok(match region {
            Some(r) => image::imageops::crop_imm(&img, r.x, r.y, r.w, r.h).to_image(),
            None => img,
        })
    }

    fn input(&mut self, action: &InputAction) -> Result<()> {
        self.need()?;
        match action {
            InputAction::Click { x, y, .. } => {
                let (bx, by, bw, bh) = BUTTON;
                if (bx..bx + bw).contains(x) && (by..by + bh).contains(y) {
                    self.clicks += 1;
                }
            }
            InputAction::Key { key } => {
                if key.eq_ignore_ascii_case("n") || key.eq_ignore_ascii_case("right") {
                    self.page += 1;
                }
            }
            InputAction::Type { text } => self.typed += text.chars().count(),
            _ => {}
        }
        self.anim_left = 3;
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        self.running = false;
        Ok(())
    }

    fn record_start(&mut self) -> Result<()> {
        self.need()?;
        let Ok(json) = std::env::var("VRT_MOCK_RECORD") else { bail!("this adapter cannot record input") };
        if !std::mem::replace(&mut self.played, true) {
            self.recorded = serde_json::from_str(&json)?;
        }
        Ok(())
    }

    fn record_poll(&mut self) -> Result<Vec<RecordedEvent>> {
        // Play the user's input into the scene, as the real app would see it.
        let ev = std::mem::take(&mut self.recorded);
        for e in &ev {
            match e {
                RecordedEvent::MouseUp { x, y, .. } => {
                    let (bx, by, bw, bh) = BUTTON;
                    if (bx..bx + bw).contains(x) && (by..by + bh).contains(y) {
                        self.clicks += 1;
                    }
                }
                RecordedEvent::Key { key, text, .. } => match text {
                    Some(t) => self.typed += t.chars().count(),
                    None if key == "n" || key == "right" => self.page += 1,
                    None => {}
                },
                _ => {}
            }
        }
        Ok(ev)
    }

    fn record_stop(&mut self) -> Result<Vec<RecordedEvent>> {
        self.record_poll()
    }
}

fn main() -> Result<()> {
    vrt_core::rpc::serve(&mut Mock::default())
}
