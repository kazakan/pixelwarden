// Step editor, recorder and the new-case wizard. Loaded after app.js and
// uses its helpers ($, call, ask, toast, S...).
//
// The editor keeps a live session with the target (src/author.rs): steps run
// one by one against the real app, the live view shows its screen, and what
// you do on the live view (or, where the adapter can, in the app window
// itself) is added as steps.
"use strict";

const AU = {
  id: null, target: null, vars: {}, steps: [], sel: -1, dirty: false,
  caps: null, running: false, busy: false, mode: "interact", rec: true, native: false,
  results: {}, frame: null, frameTimer: null, pick: null, lastClick: null, wheel: null, nativePreview: [],
};

const KINDS = ["launch", "close", "click", "type", "key", "wait", "wait_stable", "capture", "scroll", "drag", "mouse_move", "click_image", "script"];
const kindOf = (st) => Object.keys(st)[0];
const bodyOf = (st) => st[kindOf(st)];

function defaultStep(kind) {
  const c = AU.frame ? { x: Math.round(AU.frame.width / 2), y: Math.round(AU.frame.height / 2) } : { x: 0, y: 0 };
  switch (kind) {
    case "click": return { click: { ...c, button: "left", double: false } };
    case "mouse_move": return { mouse_move: { ...c } };
    case "drag": return { drag: { from: [c.x, c.y], to: [c.x + 50, c.y], button: "left" } };
    case "scroll": return { scroll: { ...c, dy: -3, dx: 0 } };
    case "type": return { type: { text: "" } };
    case "key": return { key: { key: "enter", repeat: 1 } };
    case "wait": return { wait: { ms: 500 } };
    case "wait_stable": return { wait_stable: { stabilize: null, masks: [] } };
    case "capture": return { capture: { name: nextCaptureName() } };
    case "click_image": return { click_image: { template: "templates/button.png", button: "left", timeout_ms: 5000, min_score: 0.98, tolerance: 16 } };
    case "script": return { script: { run: ["python", "scripts/setup.py"] } };
    default: return { [kind]: {} };
  }
}

function nextCaptureName() {
  const used = new Set(AU.steps.filter((s) => kindOf(s) === "capture").map((s) => s.capture.name));
  if (!used.has("start")) return "start";
  for (let i = 2; ; i++) if (!used.has(`screen${i}`)) return `screen${i}`;
}

function rectText(r) { return r ? `${r.x},${r.y} ${r.w}×${r.h}` : ""; }

function stepSummary(st) {
  const k = kindOf(st), b = bodyOf(st) || {};
  switch (k) {
    case "click": return `${b.double ? "double " : ""}${b.button && b.button !== "left" ? b.button + " " : ""}click ${b.x}, ${b.y}`;
    case "mouse_move": return `move to ${b.x}, ${b.y}`;
    case "drag": return `drag ${b.from} → ${b.to}`;
    case "scroll": return `scroll ${b.dy ? (b.dy > 0 ? "up " : "down ") + Math.abs(b.dy) : ""}${b.dx ? ` ${b.dx > 0 ? "right" : "left"} ${Math.abs(b.dx)}` : ""} at ${b.x}, ${b.y}`;
    case "type": return `type “${b.text}”`;
    case "key": return `key ${b.key}${b.repeat > 1 ? ` ×${b.repeat}` : ""}`;
    case "wait": return `wait ${b.ms} ms`;
    case "wait_stable": return "wait until stable";
    case "capture": return `capture ${b.name}${b.region ? ` [${rectText(b.region)}]` : ""}${b.masks?.length ? ` (${b.masks.length} mask${b.masks.length > 1 ? "s" : ""})` : ""}`;
    case "click_image": return `click image ${b.template}`;
    case "script": return `script ${(b.run || []).join(" ")}`;
    case "packet": return `packet → ${b.to}`;
    default: return k;
  }
}

// ------------------------------------------------------------------ open / close

async function openEditor(id, { autoLaunch = false } = {}) {
  if (S.dirtyYaml && !(await confirmAsk("Discard changes?", "The YAML of the current case has unsaved changes.", "Discard"))) return;
  S.dirtyYaml = false;
  const cs = await call("get_steps", { id }).catch(() => null);
  if (!cs) return;
  Object.assign(AU, { id: cs.id, target: cs.target, vars: cs.vars, steps: cs.steps, dirty: false, results: {}, frame: null, running: false, native: false, nativePreview: [], pick: null });
  const lastNonClose = AU.steps.map(kindOf).lastIndexOf("close");
  AU.sel = lastNonClose > 0 ? lastNonClose - 1 : AU.steps.length - 1;
  S.tab = "author";
  $$(".view").forEach((v) => v.classList.add("hidden"));
  $$("#tabs button").forEach((b) => b.classList.remove("active"));
  $("#view-author").classList.remove("hidden");
  $("#auTitle").textContent = AU.id;
  $("#auTarget").textContent = `target ${AU.target}`;
  $("#auImg").removeAttribute("src");
  renderSteps(); renderProps(); renderToolbar();
  setStatus("Starting the adapter…");
  try {
    AU.caps = (await invoke("author_open", { target: AU.target, caseId: AU.id, vars: AU.vars })).caps;
  } catch (e) {
    setStatus(String(e), true);
    AU.caps = null;
    renderToolbar();
    return;
  }
  setStatus(`Adapter ${AU.caps.adapter} ready. Launch the app to see it here.`);
  renderToolbar();
  if (autoLaunch) await launchApp();
}

async function closeEditor() {
  if (AU.dirty && !(await confirmAsk("Discard changes?", "The steps have unsaved changes.", "Discard"))) return false;
  stopFrames();
  if (AU.native) await invoke("author_record", { action: "stop" }).catch(() => {});
  await invoke("author_close").catch(() => {});
  AU.id = null; AU.dirty = false; AU.running = false;
  S.current = S.current || null;
  showTab("cases");
  return true;
}

async function saveSteps() {
  const out = await call("set_steps", { id: AU.id, steps: AU.steps }).catch(() => null);
  if (!out) return;
  AU.dirty = false;
  renderToolbar();
  toast(["Saved " + out.path, ...out.issues.map((i) => "! " + i)].join("\n"), out.issues.length > 0);
}

function setStatus(msg, bad = false) {
  const el = $("#auStatus");
  el.textContent = msg;
  el.classList.toggle("bad", bad);
}

// ------------------------------------------------------------------ running steps

async function exec(step, { quiet = false } = {}) {
  AU.busy = true; renderToolbar();
  try {
    const r = await invoke("author_exec", { step });
    AU.running = r.running;
    if (!quiet) setStatus(`${stepSummary(step)}: ok${r.message ? " — " + r.message : ""} (${r.duration_ms} ms)`);
    if (r.capture) showCapture(r.capture);
    return r;
  } catch (e) {
    setStatus(`${stepSummary(step)}: ${e}`, true);
    throw e;
  } finally {
    AU.busy = false; renderToolbar();
    if (AU.running) scheduleFrame(150); else stopFrames();
  }
}

async function launchApp() {
  try { await exec({ launch: {} }); } catch { return; }
  scheduleFrame(0);
}

async function runOne(i) {
  const st = AU.steps[i];
  try {
    const r = await exec(st);
    AU.results[i] = { ok: true, msg: r.message };
  } catch (e) {
    AU.results[i] = { ok: false, msg: String(e) };
    renderSteps();
    return false;
  }
  renderSteps();
  return true;
}

async function runTo(last) {
  AU.results = {};
  renderSteps();
  for (let i = 0; i <= last; i++) {
    AU.sel = i; renderSteps();
    if (!(await runOne(i))) return;
  }
  AU.sel = last; renderSteps(); renderProps();
}

// ------------------------------------------------------------------ live view

function stopFrames() { clearTimeout(AU.frameTimer); AU.frameTimer = null; }

function scheduleFrame(ms = 700) {
  clearTimeout(AU.frameTimer);
  AU.frameTimer = setTimeout(pullFrame, ms);
}

async function pullFrame() {
  if (S.tab !== "author" || !AU.running) return;
  if (AU.busy) { scheduleFrame(300); return; }
  try {
    const f = await invoke("author_frame");
    AU.frame = f;
    const img = $("#auImg");
    img.src = `${IMG_BASE}author/frame.png?${f.seq}`;
    sizeImg();
    $("#auSize").textContent = `${f.width}×${f.height}`;
    drawOverlay();
  } catch (e) {
    AU.running = false;
    setStatus(String(e), true);
    renderToolbar();
    return;
  }
  if (AU.native) await pollNative();
  scheduleFrame(AU.native ? 500 : 800);
}

/** Fit the live view in the stage; small windows are shown twice as large so points are easier to hit. */
function sizeImg() {
  const f = AU.frame, st = $("#auStage");
  if (!f) return;
  const s = Math.min(f.width < 500 ? 2 : 1, (st.clientWidth - 28) / f.width, (st.clientHeight - 28) / f.height);
  $("#auImg").style.width = `${Math.max(40, Math.floor(f.width * s))}px`;
}
window.addEventListener("resize", sizeImg);

function showCapture(c) {
  AU.lastCapture = c;
  const el = $("#auCapturePreview");
  if (el) el.innerHTML = `<img src="${IMG_BASE}author/capture.png?${c.seq}"><div class="note">${c.width}×${c.height} — what this checkpoint compares</div>`;
}

/** Image pixel coordinates of a mouse event on the live view. */
function imgPoint(e) {
  const img = $("#auImg");
  const r = img.getBoundingClientRect();
  if (!AU.frame || !r.width) return null;
  const x = Math.round(((e.clientX - r.left) * AU.frame.width) / r.width);
  const y = Math.round(((e.clientY - r.top) * AU.frame.height) / r.height);
  return { x: Math.max(0, Math.min(AU.frame.width - 1, x)), y: Math.max(0, Math.min(AU.frame.height - 1, y)) };
}

function drawOverlay(band = null) {
  const svg = $("#auOverlay");
  if (!AU.frame) { svg.innerHTML = ""; return; }
  svg.setAttribute("viewBox", `0 0 ${AU.frame.width} ${AU.frame.height}`);
  const st = AU.steps[AU.sel];
  const sw = Math.max(1, AU.frame.width / 400);
  let s = "";
  const cross = (x, y, cls = "pt") => `<g class="${cls}"><circle cx="${x}" cy="${y}" r="${sw * 6}"/><line x1="${x - sw * 10}" y1="${y}" x2="${x + sw * 10}" y2="${y}"/><line x1="${x}" y1="${y - sw * 10}" x2="${x}" y2="${y + sw * 10}"/></g>`;
  const box = (r, cls) => `<rect class="${cls}" x="${r.x}" y="${r.y}" width="${r.w}" height="${r.h}"/>`;
  if (st) {
    const k = kindOf(st), b = bodyOf(st) || {};
    if (k === "click" || k === "mouse_move" || k === "scroll") s += cross(b.x, b.y);
    if (k === "drag") s += `<line class="dragline" x1="${b.from[0]}" y1="${b.from[1]}" x2="${b.to[0]}" y2="${b.to[1]}" stroke-width="${sw * 2}"/>` + cross(b.from[0], b.from[1]) + cross(b.to[0], b.to[1], "pt end");
    if (k === "capture") { if (b.region) s += box(b.region, "region"); (b.masks || []).forEach((m) => (s += box(m, "mask"))); }
    if (k === "wait_stable") (b.masks || []).forEach((m) => (s += box(m, "mask")));
  }
  if (band) s += box(band, band.kind === "mask" ? "mask band" : "region band");
  svg.innerHTML = s;
  svg.style.setProperty("--sw", sw);
}

function bandRect(a, b) {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) };
}

/** Ask the user to click a point or drag a region on the live view. */
function pick(kind, label) {
  if (!AU.frame) { toast("Launch the app first: picking works on the live view", true); return Promise.resolve(null); }
  return new Promise((resolve) => {
    AU.pick = { kind, resolve };
    setStatus(`${label}: ${kind === "point" ? "click" : "drag"} on the live view (Esc cancels)`);
    renderToolbar();
  });
}

function endPick(val) {
  const p = AU.pick;
  AU.pick = null;
  setStatus(val ? "" : "Cancelled");
  renderToolbar();
  drawOverlay();
  if (p) p.resolve(val);
}

// Mouse on the live view: picks, or (interact mode) input sent to the app and recorded.
function wireStage() {
  const stage = $("#auStage");
  let down = null;
  stage.addEventListener("contextmenu", (e) => e.preventDefault());
  stage.addEventListener("mousedown", (e) => {
    const p = imgPoint(e);
    if (!p) return;
    e.preventDefault();
    stage.focus();
    down = { p, button: ["left", "middle", "right"][e.button] || "left" };
  });
  stage.addEventListener("mousemove", (e) => {
    const p = imgPoint(e);
    if (p) $("#auCoords").textContent = `${p.x}, ${p.y}`;
    if (down && p && (AU.pick?.kind === "region" || AU.pick?.kind === "mask")) drawOverlay({ ...bandRect(down.p, p), kind: AU.pick.kind });
  });
  window.addEventListener("mouseup", async (e) => {
    if (!down) return;
    const start = down;
    down = null;
    const p = imgPoint(e) || start.p;
    if (AU.pick) {
      if (AU.pick.kind === "point") endPick(p);
      else { const r = bandRect(start.p, p); endPick(r.w > 2 && r.h > 2 ? r : null); }
      return;
    }
    if (!AU.running || AU.busy) return;
    const moved = Math.abs(p.x - start.p.x) > 3 || Math.abs(p.y - start.p.y) > 3;
    if (moved) { await sendAndRecord({ drag: { from: [start.p.x, start.p.y], to: [p.x, p.y], button: start.button } }); return; }
    const now = Date.now();
    const lc = AU.lastClick;
    const step = { click: { x: start.p.x, y: start.p.y, button: start.button, double: false } };
    if (lc && now - lc.t < 450 && Math.abs(lc.x - p.x) < 5 && Math.abs(lc.y - p.y) < 5 && lc.button === start.button) {
      // Second click of a double click: the app gets another click; the step list one double click.
      AU.lastClick = null;
      await exec(step, { quiet: true }).catch(() => {});
      const prev = AU.steps[AU.sel];
      if (AU.rec && prev && kindOf(prev) === "click") { prev.click.double = true; markDirty(); renderSteps(); renderProps(); }
      return;
    }
    AU.lastClick = { t: now, x: start.p.x, y: start.p.y, button: start.button };
    await sendAndRecord(step);
  });
  stage.addEventListener("wheel", (e) => {
    const p = imgPoint(e);
    if (!p || !AU.running || AU.pick) return;
    e.preventDefault();
    const notch = e.deltaY ? (e.deltaY < 0 ? 1 : -1) : 0;
    const hnotch = e.deltaX ? (e.deltaX > 0 ? 1 : -1) : 0;
    if (!AU.wheel) AU.wheel = { x: p.x, y: p.y, dy: 0, dx: 0 };
    AU.wheel.dy += notch; AU.wheel.dx += hnotch;
    clearTimeout(AU.wheelTimer);
    AU.wheelTimer = setTimeout(() => { const w = AU.wheel; AU.wheel = null; if (w.dy || w.dx) sendAndRecord({ scroll: w }); }, 250);
  }, { passive: false });
  // Keys while the live view has focus go to the app.
  stage.addEventListener("keydown", (e) => {
    if (AU.pick && e.key === "Escape") { endPick(null); setStatus("Cancelled"); return; }
    if (!AU.running || e.isComposing || e.key === "Process" || e.key === "Unidentified") return;
    if (["Control", "Shift", "Alt", "Meta", "AltGraph", "CapsLock", "HangulMode", "HanjaMode"].includes(e.key)) return;
    e.preventDefault();
    if (e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey) { typeText(e.key); return; }
    const names = { Enter: "enter", Escape: "esc", Tab: "tab", Backspace: "backspace", Delete: "delete", Insert: "insert", Home: "home", End: "end", PageUp: "pageup", PageDown: "pagedown", ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down", " ": "space", "+": "plus", "-": "minus" };
    let k = names[e.key] || (/^F\d{1,2}$/.test(e.key) ? e.key.toLowerCase() : e.key.length === 1 ? e.key.toLowerCase() : null);
    if (!k) return;
    const mods = [e.ctrlKey && "ctrl", e.altKey && "alt", e.shiftKey && e.key.length !== 1 && "shift", e.metaKey && "win"].filter(Boolean);
    sendAndRecord({ key: { key: [...mods, k].join("+"), repeat: 1 } });
  });
  // IME input (Korean, Japanese, ...) arrives as composed text.
  stage.addEventListener("compositionend", (e) => { if (AU.running && e.data) typeText(e.data); });
}

let typeQueue = Promise.resolve();
function typeText(text) {
  typeQueue = typeQueue.then(async () => {
    try { await exec({ type: { text } }, { quiet: true }); } catch { return; }
    if (!AU.rec) return;
    const prev = AU.steps[AU.sel];
    if (prev && kindOf(prev) === "type" && AU.typing) prev.type.text += text;
    else insertStep({ type: { text } });
    AU.typing = true;
    markDirty(); renderSteps(); renderProps();
    setStatus(`typed “${AU.steps[AU.sel]?.type?.text ?? text}”`);
  });
}

async function sendAndRecord(step) {
  AU.typing = false;
  try { await exec(step); } catch { return; }
  if (AU.rec) { insertStep(step); markDirty(); renderSteps(); renderProps(); }
}

function insertStep(step) {
  const at = AU.sel + 1;
  AU.steps.splice(at, 0, step);
  const shifted = {};
  for (const [i, r] of Object.entries(AU.results)) shifted[+i >= at ? +i + 1 : i] = r;
  AU.results = shifted;
  AU.sel = at;
}

function markDirty() { AU.dirty = true; renderToolbar(); }

// ------------------------------------------------------------------ native recording

async function toggleNative() {
  if (!AU.native) {
    try { await invoke("author_record", { action: "start" }); } catch (e) { toast(String(e), true); return; }
    AU.native = true; AU.nativePreview = [];
    setStatus("Recording in the app window: use the app itself, then press Stop. Input you send from here is not recorded twice.");
    renderToolbar(); renderNative();
    scheduleFrame(200);
  } else {
    let steps = [];
    try { steps = await invoke("author_record", { action: "stop" }); } catch (e) { toast(String(e), true); }
    AU.native = false;
    for (const st of steps) insertStep(st);
    if (steps.length) markDirty();
    AU.nativePreview = [];
    setStatus(`Recorded ${steps.length} step(s)`);
    renderToolbar(); renderNative(); renderSteps(); renderProps();
  }
}

async function pollNative() {
  try { AU.nativePreview = await invoke("author_record", { action: "poll" }); } catch { return; }
  renderNative();
}

function renderNative() {
  const el = $("#auNativeList");
  el.classList.toggle("hidden", !AU.native);
  el.innerHTML = `<div class="side-head">Recording… ${AU.nativePreview.length} step(s)</div>` + AU.nativePreview.map((s) => `<div class="ghost-step">${esc(stepSummary(s))}</div>`).join("");
}

// ------------------------------------------------------------------ rendering

function renderToolbar() {
  const has = !!AU.caps;
  const can = (id, on) => { const b = $(id); if (b) b.disabled = !on; };
  can("#auLaunch", has && !AU.busy);
  can("#auCloseApp", has && AU.running && !AU.busy);
  can("#auCapture", has && AU.running && !AU.busy);
  can("#auCaptureRegion", has && AU.running && !AU.busy);
  can("#auStable", has && AU.running && !AU.busy);
  can("#auRunStep", has && !AU.busy && AU.sel >= 0);
  can("#auRunTo", has && !AU.busy && AU.sel >= 0);
  const nat = $("#auNative");
  nat.classList.toggle("hidden", !(AU.caps && AU.caps.record));
  nat.disabled = !AU.running;
  nat.textContent = AU.native ? "■ Stop recording" : "● Record in app window";
  nat.classList.toggle("danger", AU.native);
  $("#auRec").checked = AU.rec;
  $("#auSave").disabled = !AU.dirty;
  $("#auSave").textContent = AU.dirty ? "Save •" : "Save";
  $("#auStage").classList.toggle("picking", !!AU.pick);
  $("#auStage").classList.toggle("running", AU.running);
  $("#auHint").classList.toggle("hidden", AU.running);
}

function renderSteps() {
  const ol = $("#auSteps");
  ol.innerHTML = AU.steps.map((st, i) => {
    const r = AU.results[i];
    return `<li data-i="${i}" draggable="true" class="${i === AU.sel ? "sel" : ""} ${r ? (r.ok ? "ok" : "bad") : ""}" title="${esc(r?.msg || "")}">
      <span class="n">${i + 1}</span><span class="k k-${kindOf(st)}">${esc(kindOf(st))}</span><span class="s">${esc(stepSummary(st))}</span>
      <span class="ops"><button data-op="up" title="Move up">↑</button><button data-op="down" title="Move down">↓</button><button data-op="dup" title="Duplicate">⧉</button><button data-op="del" title="Delete">✕</button></span></li>`;
  }).join("") + `<li class="end ${AU.sel === -1 ? "sel" : ""}" data-i="-1"><span class="note">${AU.steps.length ? "insert at the top: select this" : "no steps yet"}</span></li>`;
  $$("li[data-i]", ol).forEach((li) => {
    const i = +li.dataset.i;
    li.onclick = (e) => {
      const op = e.target.dataset.op;
      if (op) { stepOp(i, op); return; }
      AU.sel = i === -1 ? -1 : i; AU.typing = false;
      renderSteps(); renderProps(); drawOverlay(); renderToolbar();
    };
    li.ondblclick = () => { if (i >= 0 && AU.caps) runOne(i); };
    li.ondragstart = (e) => { e.dataTransfer.setData("text/step", String(i)); };
    li.ondragover = (e) => e.preventDefault();
    li.ondrop = (e) => {
      e.preventDefault();
      const from = +e.dataTransfer.getData("text/step");
      if (isNaN(from) || from === i) return;
      const [st] = AU.steps.splice(from, 1);
      const to = i === -1 ? 0 : i;
      AU.steps.splice(to, 0, st);
      AU.sel = to; AU.results = {};
      markDirty(); renderSteps(); renderProps();
    };
  });
  const sel = $("li.sel", ol);
  if (sel) sel.scrollIntoView({ block: "nearest" });
}

function stepOp(i, op) {
  const s = AU.steps;
  if (op === "up" && i > 0) { [s[i - 1], s[i]] = [s[i], s[i - 1]]; AU.sel = i - 1; }
  if (op === "down" && i < s.length - 1) { [s[i + 1], s[i]] = [s[i], s[i + 1]]; AU.sel = i + 1; }
  if (op === "dup") { s.splice(i + 1, 0, JSON.parse(JSON.stringify(s[i]))); AU.sel = i + 1; }
  if (op === "del") { s.splice(i, 1); AU.sel = Math.min(i, s.length - 1); if (AU.sel < 0 && s.length) AU.sel = 0; }
  AU.results = {};
  markDirty(); renderSteps(); renderProps(); drawOverlay();
}

const num = (v, d = 0) => { const n = parseInt(v, 10); return isNaN(n) ? d : n; };

function field(label, html) { return `<label>${esc(label)}</label><div class="row">${html}</div>`; }
function inp(id, v, attrs = "") { return `<input id="${id}" value="${esc(v ?? "")}" ${attrs}>`; }
function nin(id, v) { return `<input id="${id}" type="number" value="${esc(v ?? 0)}" class="num">`; }

function renderProps() {
  const el = $("#auProps");
  const st = AU.steps[AU.sel];
  if (!st) { el.innerHTML = `<div class="empty">Select a step, or add one from the palette.<br><br><span class="note">New steps go after the selected one.</span></div>`; return; }
  const k = kindOf(st), b = bodyOf(st) || {};
  let f = "", after = "";
  const btn = (id, t) => `<button id="${id}" class="tiny" style="float:none">${t}</button>`;
  switch (k) {
    case "launch": f = `<p class="muted">Starts target <b>${esc(AU.target)}</b> (or attaches to it).</p>`; break;
    case "close": f = `<p class="muted">Closes the target.</p>`; break;
    case "click":
      f = field("Position", nin("pX", b.x) + nin("pY", b.y) + btn("pPick", "Pick")) +
        field("Button", `<select id="pBtn">${["left", "right", "middle"].map((x) => `<option ${x === (b.button || "left") ? "selected" : ""}>${x}</option>`).join("")}</select>`) +
        field("", `<label style="color:var(--text)"><input type="checkbox" id="pDbl" ${b.double ? "checked" : ""}> double click</label>`);
      break;
    case "mouse_move": f = field("Position", nin("pX", b.x) + nin("pY", b.y) + btn("pPick", "Pick")); break;
    case "scroll": f = field("Position", nin("pX", b.x) + nin("pY", b.y) + btn("pPick", "Pick")) + field("Notches up (−: down)", nin("pDy", b.dy)) + field("Notches right (−: left)", nin("pDx", b.dx)); break;
    case "drag": f = field("From", nin("pFx", b.from[0]) + nin("pFy", b.from[1]) + btn("pPickF", "Pick")) + field("To", nin("pTx", b.to[0]) + nin("pTy", b.to[1]) + btn("pPickT", "Pick")); break;
    case "type": f = field("Text", `<textarea id="pText">${esc(b.text)}</textarea>`) + `<p class="note">\${var} values are filled in when the step runs.</p>`; break;
    case "key": f = field("Key or chord", inp("pKey", b.key, 'placeholder="enter, ctrl+s, alt+f4"')) + field("Repeat", nin("pRep", b.repeat ?? 1)); break;
    case "wait": f = field("Milliseconds", nin("pMs", b.ms)); break;
    case "wait_stable": f = `<p class="muted">Waits until the screen stops changing (project stabilize settings).</p>` + masksHtml(b.masks || []); break;
    case "capture":
      f = field("Name", inp("pName", b.name)) +
        field("Region", `<span class="mono">${b.region ? rectText(b.region) : "whole window"}</span>${btn("pRegion", "Pick")}${b.region ? btn("pRegionClear", "Clear") : ""}`) +
        masksHtml(b.masks || []) +
        field("", `<label style="color:var(--text)"><input type="checkbox" id="pStable" ${b.stable === false ? "" : "checked"}> wait for a stable screen first</label>`) +
        field("Algorithm", `<select id="pAlg">${["pixel", "ssim"].map((x) => `<option ${x === (b.algorithm || "pixel") ? "selected" : ""}>${x}</option>`).join("")}</select>`) +
        field("Max diff ratio", inp("pMaxDiff", b.threshold?.max_diff_ratio ?? "", 'placeholder="project default" class="num"')) +
        "";
      after = `<div class="row"><button id="pTry">Try capture</button></div><div id="auCapturePreview" class="cap-preview"></div>` +
        `<p class="note">Baselines are made by runs: run the case, review it in Runs, then <code>vrt approve</code>.</p>`;
      break;
    case "click_image":
      f = field("Template PNG", inp("pTpl", b.template)) + `<div class="row">${btn("pTplMake", "Make from live view…")}</div>` +
        field("Min score", inp("pScore", b.min_score, 'class="num"')) + field("Timeout ms", nin("pTimeout", b.timeout_ms));
      break;
    case "script":
      f = field("Command (one argument per line)", `<textarea id="pRun">${esc((b.run || []).join("\n"))}</textarea>`) +
        field("", `<label style="color:var(--text)"><input type="checkbox" id="pBg" ${b.background ? "checked" : ""}> run in background</label>`);
      break;
  }
  el.innerHTML = `<div class="props-head"><span class="k k-${k}">${esc(k)}</span> step ${AU.sel + 1}</div><div class="form">${f}</div>${after}
    <details class="json"><summary>Edit as YAML/JSON</summary><textarea id="pJson" spellcheck="false">${esc(JSON.stringify(st, null, 2))}</textarea><button id="pJsonApply" class="tiny" style="float:none">Apply</button></details>`;
  wireProps(st, k, b);
  if (k === "capture" && AU.lastCapture && AU.lastCaptureFor === AU.sel) showCapture(AU.lastCapture);
}

function masksHtml(masks) {
  return field("Masks (ignored areas)", `<div class="masks">${masks.map((m, i) => `<span class="chip mono">${rectText(m)} <span class="x" data-mask="${i}">✕</span></span>`).join("")}<button id="pMaskAdd" class="tiny" style="float:none">+ Pick</button></div>`);
}

function wireProps(st, k, b) {
  const apply = () => { markDirty(); renderSteps(); drawOverlay(); };
  const on = (id, fn, ev = "input") => { const e = $(id); if (e) e.addEventListener(ev, () => { fn(e); apply(); }); };
  on("#pX", (e) => (b.x = num(e.value))); on("#pY", (e) => (b.y = num(e.value)));
  on("#pBtn", (e) => (b.button = e.value), "change"); on("#pDbl", (e) => (b.double = e.checked), "change");
  on("#pDy", (e) => (b.dy = num(e.value))); on("#pDx", (e) => (b.dx = num(e.value)));
  on("#pFx", (e) => (b.from[0] = num(e.value))); on("#pFy", (e) => (b.from[1] = num(e.value)));
  on("#pTx", (e) => (b.to[0] = num(e.value))); on("#pTy", (e) => (b.to[1] = num(e.value)));
  on("#pText", (e) => (b.text = e.value)); on("#pKey", (e) => (b.key = e.value.trim())); on("#pRep", (e) => (b.repeat = Math.max(1, num(e.value, 1))));
  on("#pMs", (e) => (b.ms = Math.max(0, num(e.value))));
  on("#pName", (e) => (b.name = e.value.trim()));
  on("#pStable", (e) => { if (e.checked) delete b.stable; else b.stable = false; }, "change");
  on("#pAlg", (e) => { if (e.value === "pixel") delete b.algorithm; else b.algorithm = e.value; }, "change");
  on("#pMaxDiff", (e) => { const v = parseFloat(e.value); if (isNaN(v)) delete b.threshold; else b.threshold = { ...(b.threshold || {}), max_diff_ratio: v }; });
  on("#pTpl", (e) => (b.template = e.value.trim())); on("#pScore", (e) => (b.min_score = parseFloat(e.value) || 0.98)); on("#pTimeout", (e) => (b.timeout_ms = num(e.value, 5000)));
  on("#pRun", (e) => (b.run = e.value.split("\n").map((x) => x.trim()).filter(Boolean)));
  on("#pBg", (e) => (b.background = e.checked), "change");
  const pickPoint = async (set, label) => { const p = await pick("point", label); if (p) { set(p); apply(); renderProps(); setStatus(`Picked ${p.x}, ${p.y}`); } };
  const cl = (id, fn) => { const e = $(id); if (e) e.onclick = fn; };
  cl("#pPick", () => pickPoint((p) => { b.x = p.x; b.y = p.y; }, "Position"));
  cl("#pPickF", () => pickPoint((p) => (b.from = [p.x, p.y]), "Drag start"));
  cl("#pPickT", () => pickPoint((p) => (b.to = [p.x, p.y]), "Drag end"));
  cl("#pRegion", async () => { const r = await pick("region", "Region to compare"); if (r) { b.region = r; apply(); renderProps(); } });
  cl("#pRegionClear", () => { delete b.region; apply(); renderProps(); });
  cl("#pMaskAdd", async () => { const r = await pick("mask", "Area to ignore"); if (r) { b.masks = [...(b.masks || []), r]; apply(); renderProps(); } });
  $$("[data-mask]").forEach((x) => (x.onclick = () => { b.masks.splice(+x.dataset.mask, 1); if (!b.masks.length && k === "capture") delete b.masks; apply(); renderProps(); }));
  cl("#pTry", async () => { const i = AU.sel; try { await exec(st); AU.lastCaptureFor = i; } catch {} });
  cl("#pTplMake", async () => {
    const r = await pick("region", "Template area");
    if (!r) return;
    const a = await ask({ title: "Save template", message: "A PNG in the project, found on screen by the click_image step.", fields: [{ name: "p", label: "Path", value: b.template || "templates/button.png" }], ok: "Save" });
    if (!a) return;
    await call("author_save_template", { rel: a.p.trim(), rect: r }, `Saved ${a.p.trim()}`).catch(() => null);
    b.template = a.p.trim(); apply(); renderProps();
  });
  cl("#pJsonApply", () => {
    try {
      const v = JSON.parse($("#pJson").value);
      if (typeof v !== "object" || Object.keys(v).length !== 1) throw new Error("a step is one key, like {\"click\": {...}}");
      AU.steps[AU.sel] = v;
      apply(); renderProps();
    } catch (e) { toast(String(e), true); }
  });
}

// ------------------------------------------------------------------ wiring

function wireEditor() {
  $("#auPalette").innerHTML = KINDS.map((k) => `<button data-k="${k}" class="k k-${k}">${k}</button>`).join("");
  $$("#auPalette button").forEach((b) => (b.onclick = () => { insertStep(defaultStep(b.dataset.k)); AU.typing = false; markDirty(); renderSteps(); renderProps(); drawOverlay(); }));
  $("#auBack").onclick = closeEditor;
  $("#auSave").onclick = saveSteps;
  $("#auLaunch").onclick = launchApp;
  $("#auCloseApp").onclick = () => exec({ close: {} }).catch(() => {});
  $("#auRec").onchange = (e) => { AU.rec = e.target.checked; };
  $("#auNative").onclick = toggleNative;
  $("#auCapture").onclick = async () => {
    const st = { capture: { name: nextCaptureName() } };
    insertStep(st); markDirty(); renderSteps(); renderProps();
    const i = AU.sel;
    try { await exec(st); AU.lastCaptureFor = i; } catch {}
  };
  $("#auCaptureRegion").onclick = async () => {
    const r = await pick("region", "Region to compare");
    if (!r) return;
    const st = { capture: { name: nextCaptureName(), region: r } };
    insertStep(st); markDirty(); renderSteps(); renderProps();
    const i = AU.sel;
    try { await exec(st); AU.lastCaptureFor = i; } catch {}
  };
  $("#auStable").onclick = async () => { const st = { wait_stable: {} }; try { await exec(st); } catch { return; } if (AU.rec) { insertStep(st); markDirty(); renderSteps(); renderProps(); } };
  $("#auRunStep").onclick = () => AU.sel >= 0 && runOne(AU.sel);
  $("#auRunTo").onclick = () => AU.sel >= 0 && runTo(AU.sel);
  wireStage();
  document.addEventListener("keydown", (e) => {
    if (S.tab !== "author" || e.target.closest("#auStage")) return;
    if (e.key === "s" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); if (AU.dirty) saveSteps(); return; }
    if ( /INPUT|TEXTAREA|SELECT/.test(e.target.tagName) || !$("#modal").classList.contains("hidden")) return;
    if (e.key === "Escape" && AU.pick) endPick(null);
    if (e.key === "Delete" && AU.sel >= 0) stepOp(AU.sel, "del");
    if (e.key === "ArrowDown" && AU.sel < AU.steps.length - 1) { AU.sel++; renderSteps(); renderProps(); drawOverlay(); e.preventDefault(); }
    if (e.key === "ArrowUp" && AU.sel > -1) { AU.sel--; renderSteps(); renderProps(); drawOverlay(); e.preventDefault(); }
    if (e.key === "F10" && AU.sel >= 0) { e.preventDefault(); runOne(AU.sel); }
  });
}

// ------------------------------------------------------------------ new-case wizard

const PLACEHOLDER_PATH = /path[\\/]to[\\/]your/i;

function targetNameFrom(path) {
  const base = (path.split(/[\\/]/).pop() || "app").replace(/\.(exe|bat|cmd|sh|app)$/i, "");
  return base.toLowerCase().replace(/[^a-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "") || "app";
}

async function wizard({ from = null } = {}) {
  const P = S.project;
  const targets = P.targets;
  const specs = P.target_specs || {};
  const box = $("#modalBox");
  const opts = (list, sel) => list.map((o) => `<option value="${esc(o.v ?? o)}" ${(o.v ?? o) === sel ? "selected" : ""}>${esc(o.t ?? o)}</option>`).join("");
  const firstTarget = targets[0] || "";
  box.innerHTML = `<h3>New test case</h3>
    <div class="wiz">
      <div class="wiz-sec">1. Start from</div>
      <div class="choices" id="wzStart">
        ${[
          ["record", "Record a flow", "Launch the app, click and type through it, capture where it matters. Opens the step editor."],
          ["capture", "Capture the first screen", "launch → capture “start” → close. The quickest smoke test."],
          ["copy", "Copy an existing case", "Duplicate a case and tweak it in the step editor."],
          ["empty", "Empty case", "No steps; build it in the step editor."],
        ].map(([v, t, d]) => `<label class="choice"><input type="radio" name="wzStart" value="${v}" ${v === (from ? "copy" : "record") ? "checked" : ""}><b>${t}</b><span>${d}</span></label>`).join("")}
      </div>
      <div class="form" id="wzCopyRow"><label>Case to copy</label><select id="wzCopy">${opts(S.cases.filter((c) => !c.error).map((c) => c.id), from || "")}</select></div>
      <div class="wiz-sec">2. App under test</div>
      <div class="form">
        <label>Target</label><select id="wzTarget">${opts([...targets, { v: "*new", t: "New app…" }], targets.length ? firstTarget : "*new")}</select>
        <label>Program</label><div class="row"><input id="wzPath" placeholder="${IS_WINDOWS ? "C:\\Program Files\\App\\app.exe" : "/usr/bin/app"}"><button id="wzBrowse">Browse…</button></div>
        <label>Arguments</label><input id="wzArgs" placeholder="space separated (optional)">
        <label>Window title</label><input id="wzTitle" placeholder="optional: find the window by title instead of process">
        <label class="wz-new">Target name</label><input id="wzName" class="wz-new">
        <label class="wz-new">Adapter</label><select id="wzAdapter" class="wz-new">${opts([P.default_adapter, ...["windows", "x11", "mock"].filter((a) => a !== P.default_adapter)], P.default_adapter)}</select>
      </div>
      <div class="note" id="wzTargetNote"></div>
      <div class="wiz-sec">3. Case</div>
      <div class="form">
        <label>Id</label><input id="wzId" placeholder="letters, digits, - _ .">
        <label>Title</label><input id="wzCaseTitle">
        <label>Group</label><input id="wzGroup" list="wzGroupL" value="${esc(S.filter.group || "")}"><datalist id="wzGroupL">${S.groups.map((g) => `<option value="${esc(g)}">`).join("")}</datalist>
        <label>Tags</label><input id="wzTags" value="${esc(S.filter.tags.join(", "))}">
        <label>Priority</label><select id="wzPri">${opts(["", "p0", "p1", "p2", "p3"], "")}</select>
      </div>
      <div class="note">The case starts as a draft; set it active when it is ready.</div>
    </div>
    <div class="btns"><button id="mCancel">Cancel</button><button id="mOk" class="primary">Create</button></div>`;
  $("#modal").classList.remove("hidden");
  box.classList.add("wide");
  const start = () => $("input[name=wzStart]:checked").value;
  const refresh = () => {
    $("#wzCopyRow").classList.toggle("hidden", start() !== "copy");
    const t = $("#wzTarget").value, isNew = t === "*new";
    $$(".wz-new").forEach((e) => e.classList.toggle("hidden", !isNew));
    const disabled = start() === "copy";
    ["#wzTarget", "#wzPath", "#wzArgs", "#wzTitle", "#wzBrowse"].forEach((s) => ($(s).disabled = disabled));
    let note = "";
    if (!isNew && specs[t]) {
      const sp = specs[t];
      if (sp.adapter === "mock") note = "Simulated target (mock adapter).";
      else if (!sp.path && !sp.window_title) note = "This target has no program: set one, or a window title to attach to.";
      else if (sp.path && PLACEHOLDER_PATH.test(sp.path)) note = "This target still has the example path from vrt init: pick your program.";
      else note = `${sp.adapter} adapter. Changing the program here updates vrt.yaml.`;
    } else if (isNew) note = "Adds a target to vrt.yaml (comments are kept).";
    $("#wzTargetNote").textContent = note;
  };
  const fillTarget = () => {
    const t = $("#wzTarget").value, sp = specs[t] || {};
    $("#wzPath").value = sp.path && !PLACEHOLDER_PATH.test(sp.path) ? sp.path : "";
    $("#wzArgs").value = (sp.args || []).join(" ");
    $("#wzTitle").value = sp.window_title || "";
    refresh();
  };
  $$("input[name=wzStart]").forEach((r) => (r.onchange = refresh));
  $("#wzTarget").onchange = fillTarget;
  $("#wzPath").oninput = () => { if ($("#wzTarget").value === "*new" && !$("#wzName").dataset.touched) $("#wzName").value = targetNameFrom($("#wzPath").value); };
  $("#wzName").oninput = () => ($("#wzName").dataset.touched = "1");
  $("#wzId").oninput = () => { if (!$("#wzCaseTitle").dataset.touched) $("#wzCaseTitle").placeholder = $("#wzId").value; };
  $("#wzCaseTitle").oninput = () => ($("#wzCaseTitle").dataset.touched = "1");
  $("#wzBrowse").onclick = async () => {
    const p = await T.dialog.open({ multiple: false, directory: false, title: "Program to test", filters: IS_WINDOWS ? [{ name: "Programs", extensions: ["exe", "bat", "cmd"] }, { name: "All files", extensions: ["*"] }] : [] });
    if (p) { $("#wzPath").value = p; $("#wzPath").oninput(); }
  };
  fillTarget();
  if (from) $("#wzId").value = `${from}-copy`;
  $("#wzId").focus();

  return new Promise((resolve) => {
    const done = (v) => { $("#modal").classList.add("hidden"); box.classList.remove("wide"); resolve(v); };
    $("#mCancel").onclick = () => done(null);
    $("#mOk").onclick = async () => {
      const id = $("#wzId").value.trim();
      if (!id) { toast("Give the case an id", true); return; }
      const how = start();
      let target = $("#wzTarget").value;
      try {
        if (how !== "copy") {
          const path = $("#wzPath").value.trim(), args = $("#wzArgs").value.trim(), title = $("#wzTitle").value.trim();
          if (target === "*new") {
            if (!path && !title && $("#wzAdapter").value !== "mock") { toast("Pick the program to test (or a window title)", true); return; }
            target = $("#wzName").value.trim() || targetNameFrom(path);
            if (targets.includes(target)) { toast(`Target ${target} already exists: pick it in the list or choose another name`, true); return; }
            S.project = await invoke("set_target", { name: target, target: { adapter: $("#wzAdapter").value, path: path || null, args: args ? args.split(/\s+/) : [], window_title: title || null } });
          } else {
            const sp = specs[target] || {};
            const same = (path || null) === (sp.path && !PLACEHOLDER_PATH.test(sp.path) ? sp.path : null) && args === (sp.args || []).join(" ") && (title || null) === (sp.window_title || null);
            if (!same && sp.adapter !== "mock") {
              if (!path && !title) { toast("Pick the program to test (or a window title)", true); return; }
              S.project = await invoke("set_target", { name: target, target: { ...sp, path: path || null, args: args ? args.split(/\s+/) : [], window_title: title || null } });
            }
          }
        }
        let out;
        if (how === "copy") {
          out = await invoke("duplicate_case", { id: $("#wzCopy").value, newId: id });
        } else {
          const template = { record: "launch", capture: "capture", empty: "empty" }[how];
          out = await invoke("new_case", { case: { id, title: $("#wzCaseTitle").value, group: $("#wzGroup").value, target, tags: splitTags($("#wzTags").value), priority: $("#wzPri").value || null, template } });
        }
        done({ out, how });
      } catch (e) { toast(String(e), true); }
    };
  }).then(async (r) => {
    if (!r) return;
    toast(`Created ${r.out.path}`);
    S.current = r.out.id;
    S.project = await invoke("project_info").catch(() => S.project);
    if (r.how === "capture") { S.detailTab = "details"; showTab("cases"); return; }
    await openEditor(r.out.id, { autoLaunch: r.how === "record" || r.how === "copy" });
  });
}
