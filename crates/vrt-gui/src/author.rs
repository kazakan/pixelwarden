//! The step editor's live session. One worker thread owns the
//! [`AuthorSession`] (adapters are not `Send`-safe to share); Tauri commands
//! send it requests and wait for the answer. The latest live frame and the
//! latest captured checkpoint image are kept as PNG bytes and served by the
//! `vrt` URI scheme as `author/frame.png` and `author/capture.png`.

use anyhow::{anyhow, Result};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ImageEncoder, RgbaImage};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use vrt_core::authoring::AuthorSession;
use vrt_core::model::{Project, Rect, Step};
use vrt_core::runner::ProcessAdapterFactory;

pub enum Req {
    Open {
        root: PathBuf,
        project: Box<Project>,
        target: String,
        case_id: String,
        vars: BTreeMap<String, String>,
    },
    Exec(Box<Step>),
    Frame,
    RecordStart,
    RecordPoll,
    RecordStop,
    /// Save a region of the last live frame as a PNG (a `click_image` template).
    SaveTemplate {
        path: PathBuf,
        rect: Rect,
    },
    Close,
}

type Reply = Sender<Result<Value, String>>;

#[derive(Default)]
pub struct Images {
    pub frame: Vec<u8>,
    pub capture: Vec<u8>,
    seq: u64,
}

#[derive(Default)]
pub struct Author {
    tx: Mutex<Option<Sender<(Req, Reply)>>>,
    pub images: Arc<Mutex<Images>>,
}

#[derive(Serialize)]
struct ImageRef {
    seq: u64,
    width: u32,
    height: u32,
}

fn png(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub).write_image(
        img,
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(out)
}

impl Author {
    /// Send a request to the worker (started on first use) and wait for its answer.
    pub fn call(&self, req: Req) -> Result<Value, String> {
        let (rtx, rrx) = channel();
        {
            let mut tx = self.tx.lock().unwrap();
            if tx.is_none() {
                *tx = Some(spawn_worker(self.images.clone()));
            }
            if tx.as_ref().unwrap().send((req, rtx)).is_err() {
                *tx = None;
                return Err("the editor session stopped; open it again".into());
            }
        }
        rrx.recv().map_err(|_| "the editor session stopped; open it again".to_string())?
    }
}

fn spawn_worker(images: Arc<Mutex<Images>>) -> Sender<(Req, Reply)> {
    let (tx, rx) = channel::<(Req, Reply)>();
    std::thread::spawn(move || {
        let mut session: Option<AuthorSession> = None;
        let mut last: Option<RgbaImage> = None;
        for (req, reply) in rx {
            let r = handle(&mut session, &mut last, &images, req).map_err(|e| format!("{e:#}"));
            let _ = reply.send(r);
        }
    });
    tx
}

fn store_image(images: &Mutex<Images>, img: &RgbaImage, capture: bool) -> Result<ImageRef> {
    let bytes = png(img)?;
    let mut g = images.lock().unwrap();
    g.seq += 1;
    if capture {
        g.capture = bytes;
    } else {
        g.frame = bytes;
    }
    Ok(ImageRef { seq: g.seq, width: img.width(), height: img.height() })
}

fn handle(session: &mut Option<AuthorSession>, last: &mut Option<RgbaImage>, images: &Mutex<Images>, req: Req) -> Result<Value> {
    let need = |s: &mut Option<AuthorSession>| -> Result<()> { s.as_ref().map(|_| ()).ok_or_else(|| anyhow!("no editor session: open one first")) };
    match req {
        Req::Open { root, project, target, case_id, vars } => {
            if let Some(old) = session.take() {
                old.close();
            }
            let s = AuthorSession::open(&root, &project, &target, &case_id, &vars, &mut ProcessAdapterFactory::default())?;
            let v = json!({ "caps": s.caps, "env_key": s.env_key, "env": s.env });
            *session = Some(s);
            Ok(v)
        }
        Req::Exec(step) => {
            need(session)?;
            let s = session.as_mut().unwrap();
            let out = s.exec(&step)?;
            let capture = match &out.image {
                Some(img) => Some(store_image(images, img, true)?),
                None => None,
            };
            Ok(json!({ "message": out.message, "duration_ms": out.duration_ms, "session": out.session, "capture": capture, "running": s.session.is_some() }))
        }
        Req::Frame => {
            need(session)?;
            let img = session.as_mut().unwrap().frame()?;
            let r = serde_json::to_value(store_image(images, &img, false)?)?;
            *last = Some(img);
            Ok(r)
        }
        Req::SaveTemplate { path, rect } => {
            let img = last.as_ref().ok_or_else(|| anyhow!("no live frame yet"))?;
            if rect.w == 0 || rect.h == 0 || rect.x + rect.w > img.width() || rect.y + rect.h > img.height() {
                anyhow::bail!("the region is outside the screen");
            }
            let crop = image::imageops::crop_imm(img, rect.x, rect.y, rect.w, rect.h).to_image();
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            crop.save(&path)?;
            Ok(Value::Null)
        }
        Req::RecordStart => {
            need(session)?;
            session.as_mut().unwrap().record_start()?;
            Ok(Value::Null)
        }
        Req::RecordPoll => {
            need(session)?;
            Ok(serde_json::to_value(session.as_mut().unwrap().record_poll()?)?)
        }
        Req::RecordStop => {
            need(session)?;
            Ok(serde_json::to_value(session.as_mut().unwrap().record_stop()?)?)
        }
        Req::Close => {
            if let Some(s) = session.take() {
                s.close();
            }
            Ok(Value::Null)
        }
    }
}
