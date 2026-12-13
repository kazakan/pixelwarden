// pixelwarden desktop UI. Plain JS, no build step. Every change goes through
// Tauri commands (src/main.rs) to vrt-core, the same code the CLI uses.
// Approving baselines is not part of the app: use `vrt approve`.
"use strict";

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const IS_WINDOWS = navigator.userAgent.includes("Windows");
const IMG_BASE = IS_WINDOWS ? "http://vrt.localhost/" : "vrt://localhost/";
const VERDICTS = ["pass", "fail", "new", "unstable", "error"];

const S = {
  project: null,
  tab: "cases",
  cases: [], groups: [], tags: {}, total: 0,
  filter: { group: null, tags: [] },
  sort: { key: "id", dir: 1 },
  selected: new Set(),
  current: null,          // id of the case shown in the detail panel
  detail: null,           // its CaseDetail
  detailTab: "details",
  dirtyYaml: false,
  suites: [], suite: null,
  runs: [], run: null, runId: null, cp: null, view: { mode: "side", fit: true, onion: 50, swipe: 50, problemsOnly: false },
  running: false,
  runWorkers: 1, runInstance: {},  // parallel runs: workers, and which worker runs each case
};

// ------------------------------------------------------------------ helpers

function toast(msg, bad = false) {
  const t = $("#toast");
  t.textContent = msg;
  t.classList.toggle("bad", bad);
  t.classList.remove("hidden");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => t.classList.add("hidden"), bad ? 6000 : 2500);
}

async function call(cmd, args, okMsg) {
  try {
    const r = await invoke(cmd, args);
    if (okMsg) toast(okMsg);
    return r;
  } catch (e) {
    toast(String(e), true);
    throw e;
  }
}

function verdictBadge(v) {
  return v ? `<span class="v ${v}">${v}</span>` : `<span class="v">never</span>`;
}

function imgUrl(path) {
  return IMG_BASE + path.split("/").map(encodeURIComponent).join("/");
}

function fmtTime(iso) {
  if (!iso) return "";
  const d = new Date(iso);
  return isNaN(d) ? iso : d.toLocaleString();
}

function splitTags(s) {
  return String(s || "").split(/[,\s]+/).map((x) => x.trim()).filter(Boolean);
}

/** Modal form. fields: [{name, label, value, type: text|textarea|select|checkbox, options}] */
function ask({ title, message, fields = [], ok = "OK", danger = false }) {
  return new Promise((resolve) => {
    const box = $("#modalBox");
    box.innerHTML = `<h3>${esc(title)}</h3>${message ? `<div class="msg">${esc(message)}</div>` : ""}
      <div class="form">${fields.map((f) => {
        const id = `m_${f.name}`;
        let input;
        if (f.type === "select") input = `<select id="${id}">${f.options.map((o) => `<option ${o === f.value ? "selected" : ""}>${esc(o)}</option>`).join("")}</select>`;
        else if (f.type === "textarea") input = `<textarea id="${id}">${esc(f.value)}</textarea>`;
        else if (f.type === "checkbox") input = `<label style="color:var(--text)"><input type="checkbox" id="${id}" ${f.value ? "checked" : ""}> ${esc(f.hint || "")}</label>`;
        else input = `<input id="${id}" value="${esc(f.value)}" placeholder="${esc(f.placeholder || "")}" ${f.list ? `list="${id}_l"` : ""}>${f.list ? `<datalist id="${id}_l">${f.list.map((o) => `<option value="${esc(o)}">`).join("")}</datalist>` : ""}`;
        return `<label for="${id}">${esc(f.label)}</label>${input}`;
      }).join("")}</div>
      <div class="btns"><button id="mCancel">Cancel</button><button id="mOk" class="${danger ? "danger" : "primary"}">${esc(ok)}</button></div>`;
    $("#modal").classList.remove("hidden");
    const first = box.querySelector("input:not([type=checkbox]), select, textarea");
    if (first) { first.focus(); first.select?.(); }
    const done = (val) => { $("#modal").classList.add("hidden"); document.removeEventListener("keydown", key); resolve(val); };
    const collect = () => Object.fromEntries(fields.map((f) => { const el = $(`#m_${f.name}`); return [f.name, f.type === "checkbox" ? el.checked : el.value]; }));
    const key = (e) => {
      if (e.key === "Escape") done(null);
      if (e.key === "Enter" && e.target.tagName !== "TEXTAREA") { e.preventDefault(); done(collect()); }
    };
    document.addEventListener("keydown", key);
    $("#mCancel").onclick = () => done(null);
    $("#mOk").onclick = () => done(collect());
  });
}

const confirmAsk = (title, message, ok = "Delete") => ask({ title, message, ok, danger: true }).then((r) => r !== null);

// ------------------------------------------------------------------ project

function recent() {
  try { return JSON.parse(localStorage.getItem("recent") || "[]"); } catch { return []; }
}
function remember(root) {
  const r = [root, ...recent().filter((x) => x !== root)].slice(0, 8);
  localStorage.setItem("recent", JSON.stringify(r));
}

async function openProject(path) {
  const info = await call("open_project", { path });
  if (S.tab === "author") { stopFrames(); await invoke("author_close").catch(() => {}); AU.id = null; AU.dirty = false; S.tab = "cases"; }
  S.project = info;
  remember(info.root);
  $("#projectLabel").innerHTML = `<b>${esc(info.name)}</b> &nbsp;${esc(info.root)}`;
  $("#projectLabel").title = info.root;
  $("#welcome").classList.add("hidden");
  S.selected.clear(); S.current = null; S.runId = null; S.suite = null;
  showTab(S.tab);
}

async function pickFolder(title) {
  return T.dialog.open({ directory: true, multiple: false, title });
}

async function openDialog() {
  const p = await pickFolder("Open a pixelwarden project (folder with vrt.yaml)");
  if (p) await openProject(p).catch(() => {});
}

async function initDialog() {
  const p = await pickFolder("Folder for the new project");
  if (!p) return;
  const r = await ask({ title: "New project", message: p, fields: [{ name: "name", label: "Name", value: p.split(/[\\/]/).pop() }], ok: "Create" });
  if (!r) return;
  const info = await call("init_project", { path: p, name: r.name }).catch(() => null);
  if (info) {
    await openProject(info.root);
    wizard();
  }
}

function renderWelcome() {
  const ul = $("#recentList");
  const list = recent();
  ul.innerHTML = list.length ? list.map((r, i) => `<li data-i="${i}"><span>${esc(r)}</span><span class="x" data-x="${i}" title="Forget">✕</span></li>`).join("") : `<li class="muted">No recent projects</li>`;
  $$("li[data-i]", ul).forEach((li) => (li.onclick = (e) => {
    const i = +li.dataset.i;
    if (e.target.dataset.x !== undefined) {
      localStorage.setItem("recent", JSON.stringify(list.filter((_, j) => j !== i)));
      renderWelcome();
    } else openProject(list[i]).catch(() => {});
  }));
}

// ------------------------------------------------------------------ tabs

function showTab(tab) {
  S.tab = tab;
  $$("#tabs button").forEach((b) => b.classList.toggle("active", b.dataset.tab === tab));
  if (!S.project) return;
  $$(".view").forEach((v) => v.classList.add("hidden"));
  $(`#view-${tab}`).classList.remove("hidden");
  if (tab === "cases") loadCases();
  if (tab === "suites") loadSuites();
  if (tab === "runs") loadRuns();
  if (tab === "vars") loadVars();
}

// ------------------------------------------------------------------ cases

function currentFilter() {
  return {
    text: $("#fText").value || null,
    tags: S.filter.tags,
    group: S.filter.group,
    status: $("#fStatus").value ? [$("#fStatus").value] : [],
    priority: $("#fPriority").value ? [$("#fPriority").value] : [],
    last: $("#fLast").value ? [$("#fLast").value] : [],
  };
}

async function loadCases() {
  const r = await call("list_cases", { filter: currentFilter() });
  Object.assign(S, { cases: r.cases, groups: r.groups, tags: r.tags, total: r.total });
  for (const id of [...S.selected]) if (!S.cases.some((c) => c.id === id)) S.selected.delete(id);
  renderGroups(); renderTags(); renderCaseTable(); renderBulk();
  if (S.current) {
    if (S.cases.some((c) => c.id === S.current) || S.detail) await loadDetail(S.current, true);
  } else renderDetailEmpty();
}

function groupCounts() {
  // Counts are for the current (filtered) list.
  const m = { "": 0 };
  for (const c of S.cases) {
    let g = c.group;
    m[g] = (m[g] || 0) + 1;
  }
  return m;
}

function renderGroups() {
  const counts = groupCounts();
  const total = S.cases.length;
  const sub = (g) => Object.entries(counts).filter(([k]) => k === g || k.startsWith(g + "/")).reduce((a, [, n]) => a + n, 0);
  const items = [{ g: null, label: "All cases", n: total, depth: 0 }, { g: "", label: "/ (top level)", n: counts[""] || 0, depth: 0 }]
    .concat(S.groups.map((g) => ({ g, label: g.split("/").pop(), n: sub(g), depth: g.split("/").length })));
  $("#groupList").innerHTML = items.map((it) =>
    `<li data-g="${it.g === null ? "\u0000" : esc(it.g)}" class="${S.filter.group === it.g ? "active" : ""}" style="padding-left:${8 + (it.depth - (it.depth ? 1 : 0)) * 14}px">
      ${it.g === null ? "◆" : "📁"} ${esc(it.label)}<span class="n">${it.n}</span></li>`).join("");
  $$("#groupList li").forEach((li) => {
    const g = li.dataset.g === "\u0000" ? null : li.dataset.g;
    li.onclick = () => { S.filter.group = g; loadCases(); };
    if (g === null) return;
    // Drop selected cases on a group to move them.
    li.ondragover = (e) => { e.preventDefault(); li.classList.add("drop"); };
    li.ondragleave = () => li.classList.remove("drop");
    li.ondrop = async (e) => {
      e.preventDefault(); li.classList.remove("drop");
      const ids = JSON.parse(e.dataTransfer.getData("text/plain") || "[]");
      if (ids.length) { await call("move_cases", { ids, group: g }, `Moved ${ids.length} case(s) to ${g || "/"}`).catch(() => {}); loadCases(); }
    };
  });
}

function renderTags() {
  const el = $("#tagList");
  const entries = Object.entries(S.tags);
  el.innerHTML = entries.length ? entries.map(([t, n]) => `<span class="chip ${S.filter.tags.includes(t) ? "on" : ""}" data-t="${esc(t)}">${esc(t)} <span class="n">${n}</span></span>`).join("") : `<span class="muted">No tags</span>`;
  $$(".chip", el).forEach((c) => (c.onclick = () => {
    const t = c.dataset.t;
    S.filter.tags = S.filter.tags.includes(t) ? S.filter.tags.filter((x) => x !== t) : [...S.filter.tags, t];
    loadCases();
  }));
}

const PRI_ORDER = { p0: 0, p1: 1, p2: 2, p3: 3 };
function sortKey(c, k) {
  if (k === "priority") return c.priority ? PRI_ORDER[c.priority] : 9;
  if (k === "last") return c.last ? VERDICTS.indexOf(c.last.verdict) : 9;
  return String(c[k] ?? "").toLowerCase();
}

function renderCaseTable() {
  const { key, dir } = S.sort;
  const rows = [...S.cases].sort((a, b) => (sortKey(a, key) < sortKey(b, key) ? -dir : sortKey(a, key) > sortKey(b, key) ? dir : 0));
  $("#caseTable tbody").innerHTML = rows.map((c) => {
    if (c.error) return `<tr class="err" data-id="${esc(c.id)}"><td></td><td class="id">${esc(c.id)}</td><td colspan="6">Invalid file ${esc(c.path)}: ${esc(c.error)}</td></tr>`;
    const cls = [S.selected.has(c.id) ? "sel" : "", c.status !== "active" ? "inactive" : "", S.current === c.id ? "sel" : ""].join(" ");
    return `<tr data-id="${esc(c.id)}" class="${cls}" draggable="true">
      <td class="chk"><input type="checkbox" ${S.selected.has(c.id) ? "checked" : ""}></td>
      <td class="id">${esc(c.id)}</td><td>${esc(c.title)}</td><td class="muted">${esc(c.group || "/")}</td>
      <td>${c.tags.map((t) => `<span class="chip">${esc(t)}</span>`).join(" ")}</td>
      <td>${c.priority ? esc(c.priority.toUpperCase()) : ""}</td>
      <td><span class="st ${c.status}">${c.status}</span></td>
      <td>${verdictBadge(c.last?.verdict)}</td></tr>`;
  }).join("");
  $("#chkAll").checked = S.cases.length > 0 && S.cases.every((c) => S.selected.has(c.id));
  const shown = S.cases.length;
  $("#caseCount").textContent = `${shown} of ${S.total} case(s)` + (S.selected.size ? ` · ${S.selected.size} selected` : "");
  $$("#caseTable tbody tr").forEach((tr) => {
    const id = tr.dataset.id;
    tr.onclick = (e) => {
      if (e.target.type === "checkbox") {
        e.target.checked ? S.selected.add(id) : S.selected.delete(id);
        renderCaseTable(); renderBulk(); return;
      }
      if (e.ctrlKey || e.metaKey) { S.selected.has(id) ? S.selected.delete(id) : S.selected.add(id); renderCaseTable(); renderBulk(); return; }
      selectCase(id);
    };
    tr.ondragstart = (e) => {
      const ids = S.selected.has(id) ? [...S.selected] : [id];
      e.dataTransfer.setData("text/plain", JSON.stringify(ids));
    };
  });
}

function renderBulk() {
  $("#bulkBar").classList.toggle("hidden", S.selected.size === 0);
  $("#bulkCount").textContent = `${S.selected.size} selected`;
}

async function bulk(action) {
  const ids = [...S.selected];
  if (!ids.length) return;
  if (action === "clear") { S.selected.clear(); renderCaseTable(); renderBulk(); return; }
  if (action === "run") return startRun({ cases: ids });
  if (action === "tag" || action === "untag") {
    const r = await ask({ title: action === "tag" ? "Add tags" : "Remove tags", fields: [{ name: "t", label: "Tags", value: "", placeholder: "smoke, login", list: Object.keys(S.tags) }] });
    if (!r) return;
    const tags = splitTags(r.t);
    await call("set_tags", { ids, add: action === "tag" ? tags : [], remove: action === "untag" ? tags : [] }, "Tags updated").catch(() => {});
  }
  if (action === "move") {
    const r = await ask({ title: `Move ${ids.length} case(s)`, fields: [{ name: "g", label: "Group", value: S.filter.group || "", placeholder: "folder under cases/, empty = top level", list: S.groups }] });
    if (!r) return;
    await call("move_cases", { ids, group: r.g }, "Moved").catch(() => {});
  }
  if (action === "status") {
    const r = await ask({ title: `Status of ${ids.length} case(s)`, fields: [{ name: "s", label: "Status", type: "select", options: ["active", "draft", "disabled"], value: "active" }] });
    if (!r) return;
    for (const id of ids) {
      const d = await call("get_case", { id }).catch(() => null);
      if (d && !d.info.error) await call("update_meta", { id, meta: metaOf(d.info, { status: r.s }) }).catch(() => {});
    }
    toast("Status updated");
  }
  if (action === "delete") {
    const r = await ask({ title: `Delete ${ids.length} case(s)?`, message: ids.join(", "), fields: [{ name: "b", label: "Baselines", type: "checkbox", value: false, hint: "also delete their baselines" }], ok: "Delete", danger: true });
    if (!r) return;
    const notes = await call("delete_cases", { ids, baselines: r.b }).catch(() => null);
    if (notes) toast(notes.join("\n"));
    if (ids.includes(S.current)) S.current = null;
    S.selected.clear();
  }
  loadCases();
}

function metaOf(info, over = {}) {
  return Object.assign({
    title: info.title, description: info.description, tags: info.tags, priority: info.priority,
    status: info.status, owner: info.owner, meta: info.meta, target: info.target,
  }, over);
}

async function selectCase(id) {
  if (S.dirtyYaml && S.current !== id && !(await confirmAsk("Discard changes?", "The YAML of the current case has unsaved changes.", "Discard"))) return;
  S.dirtyYaml = false;
  S.current = id;
  renderCaseTable();
  await loadDetail(id);
}

function renderDetailEmpty() {
  $("#caseDetail").innerHTML = `<div class="empty">Select a case<br><br><span class="note">Ctrl+click or the checkboxes select several cases for bulk actions. Drag cases onto a group to move them.</span></div>`;
}

async function loadDetail(id, keepYaml = false) {
  let d;
  try { d = await invoke("get_case", { id }); } catch (e) { S.current = null; S.detail = null; renderDetailEmpty(); return; }
  if (keepYaml && S.dirtyYaml) return;
  S.detail = d;
  renderDetail();
}

function renderDetail() {
  const d = S.detail, c = d.info;
  const el = $("#caseDetail");
  const trend = d.history.slice(0, 20).reverse().map((h) => `<span class="${h.verdict}" title="${esc(h.run_id)}: ${h.verdict}"></span>`).join("");
  el.innerHTML = `
    <div class="detail-head">
      <h2>${esc(c.id)}</h2>
      <div class="path">${esc(c.path)}</div>
      ${c.error ? `<ul class="issues"><li>${esc(c.error)}</li></ul>` : `<div class="row" style="margin-top:6px">${verdictBadge(c.last?.verdict)} <span class="st ${c.status}">${c.status}</span> <div class="trend" title="last ${d.history.length} runs, oldest left">${trend}</div></div>`}
    </div>
    <div class="detail-actions">
      <button id="dRun" class="primary" ${c.error ? "disabled" : ""}>▶ Run</button>
      <button id="dSteps" ${c.error ? "disabled" : ""} title="Edit the steps on the live app, record, pick coordinates">Edit steps</button>
      <button id="dDup" ${c.error ? "disabled" : ""}>Duplicate</button>
      <button id="dRename" ${c.error ? "disabled" : ""}>Rename</button>
      <button id="dOpen">Open file</button>
      <button id="dDelete" class="danger" ${c.error ? "disabled" : ""}>Delete</button>
    </div>
    <div class="subtabs">
      ${["details", "yaml", "history"].map((t) => `<button data-st="${t}" class="${S.detailTab === t ? "active" : ""}">${{ details: "Details", yaml: "YAML", history: `History (${d.history.length})` }[t]}</button>`).join("")}
    </div>
    <div class="detail-body" id="detailBody"></div>`;
  $$(".subtabs button", el).forEach((b) => (b.onclick = async () => {
    if (S.dirtyYaml && b.dataset.st !== "yaml" && !(await confirmAsk("Discard changes?", "The YAML has unsaved changes.", "Discard"))) return;
    if (b.dataset.st !== "yaml") S.dirtyYaml = false;
    S.detailTab = b.dataset.st; renderDetail();
  }));
  $("#dRun").onclick = () => startRun({ cases: [c.id] });
  $("#dSteps").onclick = () => openEditor(c.id);
  $("#dOpen").onclick = () => call("open_in_system", { rel: c.path }).catch(() => {});
  $("#dDup").onclick = async () => {
    const r = await ask({ title: `Duplicate ${c.id}`, fields: [{ name: "id", label: "New id", value: `${c.id}-copy` }], ok: "Duplicate" });
    if (!r) return;
    const out = await call("duplicate_case", { id: c.id, newId: r.id.trim() }).catch(() => null);
    if (out) { toast(`Created ${out.path} (draft)`); S.current = out.id; loadCases(); }
  };
  $("#dRename").onclick = async () => {
    const r = await ask({ title: `Rename ${c.id}`, message: "Baselines and suites in suites/ follow the new id.", fields: [{ name: "id", label: "New id", value: c.id }], ok: "Rename" });
    if (!r || r.id.trim() === c.id) return;
    const out = await call("rename_case", { id: c.id, newId: r.id.trim() }).catch(() => null);
    if (out) { toast(["Renamed", ...out.notes].join("\n")); S.current = out.id; loadCases(); }
  };
  $("#dDelete").onclick = async () => {
    const r = await ask({ title: `Delete ${c.id}?`, message: c.path, fields: [{ name: "b", label: "Baselines", type: "checkbox", value: false, hint: "also delete its baselines" }], ok: "Delete", danger: true });
    if (!r) return;
    const notes = await call("delete_cases", { ids: [c.id], baselines: r.b }).catch(() => null);
    if (notes) { toast(notes.join("\n")); S.current = null; S.detail = null; S.selected.delete(c.id); loadCases(); }
  };
  const body = $("#detailBody");
  if (S.detailTab === "details") renderDetailsForm(body, d);
  if (S.detailTab === "yaml") renderYaml(body, d);
  if (S.detailTab === "history") renderHistory(body, d);
}

function renderDetailsForm(body, d) {
  const c = d.info;
  if (c.error) { body.innerHTML = `<p class="muted">Fix the file in the YAML tab first.</p>`; return; }
  const metaRows = Object.entries(c.meta).concat([["", ""]]);
  body.innerHTML = `
    <div class="form">
      <label>Title</label><input id="eTitle" value="${esc(c.title)}">
      <label>Description</label><textarea id="eDesc">${esc(c.description)}</textarea>
      <label>Tags</label><input id="eTags" value="${esc(c.tags.join(", "))}" list="eTagsL"><datalist id="eTagsL">${Object.keys(S.tags).map((t) => `<option value="${esc(t)}">`).join("")}</datalist>
      <label>Target</label><select id="eTarget">${S.project.targets.concat(S.project.targets.includes(c.target) ? [] : [c.target]).map((t) => `<option ${t === c.target ? "selected" : ""}>${esc(t)}</option>`).join("")}</select>
      <label>Status</label><select id="eStatus">${["active", "draft", "disabled"].map((s) => `<option ${s === c.status ? "selected" : ""}>${s}</option>`).join("")}</select>
      <label>Priority</label><select id="ePri">${["", "p0", "p1", "p2", "p3"].map((p) => `<option value="${p}" ${p === (c.priority || "") ? "selected" : ""}>${p ? p.toUpperCase() : "—"}</option>`).join("")}</select>
      <label>Owner</label><input id="eOwner" value="${esc(c.owner || "")}">
      <label>Group</label><div class="row"><span>${esc(c.group || "/")}</span><button id="eMove" class="tiny" style="float:none">Move…</button></div>
      <label>Metadata</label><div id="eMeta">${metaRows.map(([k, v]) => `<div class="meta-row"><input class="mk" placeholder="key" value="${esc(k)}"><input class="mv" placeholder="value" value="${esc(v)}"></div>`).join("")}</div>
      <label>Steps</label><div class="muted">${d.info.steps} step(s); checkpoints: ${esc(c.checkpoints.join(", ") || "none")}</div>
    </div>
    <div class="row"><button id="eSave" class="primary">Save details</button><span class="note">Saving here rewrites the file and drops YAML comments; the YAML tab keeps them.</span></div>`;
  $("#eMeta").addEventListener("input", () => {
    const rows = $$(".meta-row", $("#eMeta"));
    const last = rows[rows.length - 1];
    if ($(".mk", last).value || $(".mv", last).value) $("#eMeta").insertAdjacentHTML("beforeend", `<div class="meta-row"><input class="mk" placeholder="key"><input class="mv" placeholder="value"></div>`);
  });
  $("#eMove").onclick = async () => {
    const r = await ask({ title: `Move ${c.id}`, fields: [{ name: "g", label: "Group", value: c.group, list: S.groups }] });
    if (r) { await call("move_cases", { ids: [c.id], group: r.g }, "Moved").catch(() => {}); loadCases(); }
  };
  $("#eSave").onclick = async () => {
    const meta = {};
    $$(".meta-row", $("#eMeta")).forEach((r) => { const k = $(".mk", r).value.trim(); if (k) meta[k] = $(".mv", r).value; });
    const m = {
      title: $("#eTitle").value, description: $("#eDesc").value, tags: splitTags($("#eTags").value),
      target: $("#eTarget").value, status: $("#eStatus").value, priority: $("#ePri").value || null,
      owner: $("#eOwner").value || null, meta,
    };
    await call("update_meta", { id: c.id, meta: m }, "Saved").catch(() => {});
    loadCases();
  };
}

function renderYaml(body, d) {
  body.innerHTML = `
    <textarea id="yaml" class="yaml" spellcheck="false">${esc(d.text)}</textarea>
    <div id="yamlIssues"></div>
    <div class="row"><button id="ySave" class="primary">Save</button><button id="yCheck">Check</button><button id="yRevert">Revert</button>
    <span class="note">Ctrl+S saves. Step reference: docs/case-format.md</span></div>`;
  const ta = $("#yaml");
  ta.oninput = () => { S.dirtyYaml = ta.value !== d.text; scheduleCheck(); };
  ta.onkeydown = (e) => {
    if (e.key === "Tab") { e.preventDefault(); const s = ta.selectionStart; ta.setRangeText("  ", s, ta.selectionEnd, "end"); ta.oninput(); }
    if (e.key === "s" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); saveYaml(); }
  };
  $("#ySave").onclick = saveYaml;
  $("#yCheck").onclick = checkYaml;
  $("#yRevert").onclick = () => { ta.value = d.text; S.dirtyYaml = false; checkYaml(); };
  checkYaml();
}

let checkTimer;
function scheduleCheck() { clearTimeout(checkTimer); checkTimer = setTimeout(checkYaml, 400); }
async function checkYaml() {
  const ta = $("#yaml"); if (!ta) return;
  const issues = await invoke("check_case_text", { text: ta.value }).catch((e) => [String(e)]);
  $("#yamlIssues").innerHTML = issues.length ? `<ul class="issues">${issues.map((i) => `<li>${esc(i)}</li>`).join("")}</ul>` : `<div class="ok-line">✓ valid</div>`;
}
async function saveYaml() {
  const text = $("#yaml").value;
  const out = await call("save_case_text", { existing: S.current, group: "", text }).catch(() => null);
  if (!out) return;
  S.dirtyYaml = false;
  toast(["Saved " + out.path, ...out.notes, ...out.issues.map((i) => "! " + i)].join("\n"), out.issues.length > 0);
  S.current = out.id;
  loadCases();
}

function renderHistory(body, d) {
  if (!d.history.length) { body.innerHTML = `<p class="muted">This case has not run yet.</p>`; return; }
  body.innerHTML = `<table class="hist">${d.history.map((h) => `
    <tr data-run="${esc(h.run_id)}"><td class="mono">${esc(h.run_id)}</td><td>${verdictBadge(h.verdict)}</td>
    <td><div class="cpdots">${h.checkpoints.map((c) => `<span class="cpdot ${c.verdict}" title="${esc(c.name)}: ${c.verdict}${c.diff_ratio != null ? ` (${(c.diff_ratio * 100).toFixed(3)}%)` : ""}"></span>`).join("")}</div></td>
    <td class="muted">${esc(h.env_key)}</td><td class="muted">${(h.duration_ms / 1000).toFixed(1)}s</td></tr>
    ${h.error ? `<tr><td colspan="5" class="case-err">${esc(h.error)}</td></tr>` : ""}`).join("")}</table>
    <p class="note">Click a run to review its images.</p>`;
  $$("tr[data-run]", body).forEach((tr) => (tr.onclick = () => openRun(tr.dataset.run, d.info.id)));
}

async function newGroupDialog() {
  const r = await ask({ title: "New group", message: "A folder under cases/. Use / for sub-groups.", fields: [{ name: "g", label: "Group", value: S.filter.group ? S.filter.group + "/" : "" }], ok: "Create" });
  if (!r || !r.g.trim()) return;
  await call("create_group", { group: r.g }, "Group created").catch(() => {});
  loadCases();
}

// ------------------------------------------------------------------ suites

async function loadSuites() {
  S.suites = await call("list_suites", {});
  if (!S.cases.length) await call("list_cases", { filter: {} }).then((r) => Object.assign(S, { cases: r.cases, groups: r.groups, tags: r.tags, total: r.total })).catch(() => {});
  renderSuiteList();
  if (S.suite && S.suite !== "\u0000new") {
    const s = S.suites.find((x) => x.name === S.suite);
    s ? renderSuiteEditor(s) : (S.suite = null, $("#suiteEditor").innerHTML = `<div class="empty">Select or create a suite</div>`);
  }
}

function renderSuiteList() {
  $("#suiteList").innerHTML = S.suites.map((s) => `<li data-s="${esc(s.name)}" class="${S.suite === s.name ? "active" : ""}">🧪 ${esc(s.name)}<span class="n">${s.resolved.length}</span></li>`).join("") || `<li class="muted">No suites</li>`;
  $$("#suiteList li[data-s]").forEach((li) => (li.onclick = () => { S.suite = li.dataset.s; renderSuiteList(); renderSuiteEditor(S.suites.find((x) => x.name === S.suite)); }));
}

function renderSuiteEditor(s) {
  const isNew = !s;
  s = s || { name: "", description: "", tags: [], cases: [], threshold: {}, editable: true, source: "suites/", resolved: [], missing: [] };
  const ro = !s.editable;
  const allCases = S.cases.filter((c) => !c.error);
  const el = $("#suiteEditor");
  el.innerHTML = `
    ${ro ? `<div class="readonly-note">This suite is defined in <code>vrt.yaml</code> and is read-only here. Edit it there, or move it to <code>suites/${esc(s.name)}.yaml</code> to manage it in the app.</div>` : ""}
    <div class="suite-form">
      <label>Name</label><input id="sName" value="${esc(s.name)}" ${ro ? "disabled" : ""} placeholder="letters, digits, - _ .">
      <label>Description</label><input id="sDesc" value="${esc(s.description || "")}" ${ro ? "disabled" : ""}>
      <label>Tags</label><div><input id="sTags" value="${esc(s.tags.join(", "))}" ${ro ? "disabled" : ""} style="width:100%" list="sTagsL"><datalist id="sTagsL">${Object.keys(S.tags).map((t) => `<option value="${esc(t)}">`).join("")}</datalist><div class="note">Active cases with any of these tags are included.</div></div>
      <label>Cases</label><div><input id="sFilter" type="search" placeholder="Filter…" style="width:100%;margin-bottom:4px">
        <div class="pick" id="sPick">${allCases.map((c) => `<label data-q="${esc((c.id + " " + c.title + " " + c.group).toLowerCase())}"><input type="checkbox" value="${esc(c.id)}" ${s.cases.includes(c.id) ? "checked" : ""} ${ro ? "disabled" : ""}> <span class="mono">${esc(c.id)}</span> ${esc(c.title)}<span class="t">${esc(c.group || "/")} ${c.status !== "active" ? "· " + c.status : ""}</span></label>`).join("")}</div>
        ${s.missing.length ? `<div class="issues" style="margin-top:6px">Unknown case ids: ${esc(s.missing.join(", "))}</div>` : ""}</div>
      <label>Runs</label><div class="resolved" id="sResolved"></div>
      <label>File</label><div class="muted">${esc(isNew ? "suites/<name>.yaml" : s.source)}</div>
    </div>
    <div class="row" style="margin-top:16px">
      ${ro ? "" : `<button id="sSave" class="primary">${isNew ? "Create" : "Save"}</button>`}
      ${isNew ? "" : `<button id="sRun">▶ Run suite</button>`}
      ${ro || isNew ? "" : `<button id="sDelete" class="danger">Delete</button>`}
    </div>`;
  const resolve = () => {
    const tags = splitTags($("#sTags").value);
    const ids = $$("#sPick input:checked").map((i) => i.value);
    const r = allCases.filter((c) => c.status === "active" && (ids.includes(c.id) || c.tags.some((t) => tags.includes(t))));
    $("#sResolved").innerHTML = r.length ? r.map((c) => `<span class="chip">${esc(c.id)}</span>`).join("") + ` <span class="muted">${r.length} case(s)</span>` : `<span class="muted">No cases</span>`;
  };
  resolve();
  $("#sTags").oninput = resolve;
  $("#sPick").onchange = resolve;
  $("#sFilter").oninput = () => { const q = $("#sFilter").value.toLowerCase(); $$("#sPick label").forEach((l) => l.classList.toggle("hidden", !l.dataset.q.includes(q))); };
  if ($("#sSave")) $("#sSave").onclick = async () => {
    const name = $("#sName").value.trim();
    const suite = { description: $("#sDesc").value, tags: splitTags($("#sTags").value), cases: $$("#sPick input:checked").map((i) => i.value).concat(s.missing), threshold: s.threshold || {} };
    const ok = await call("save_suite", { oldName: isNew ? null : s.name, name, suite }, "Suite saved").then(() => true).catch(() => false);
    if (ok) { S.suite = name; loadSuites(); }
  };
  if ($("#sRun")) $("#sRun").onclick = () => startRun({ suite: s.name });
  if ($("#sDelete")) $("#sDelete").onclick = async () => {
    if (!(await confirmAsk(`Delete suite ${s.name}?`, s.source))) return;
    await call("delete_suite", { name: s.name }, "Suite deleted").catch(() => {});
    S.suite = null; $("#suiteEditor").innerHTML = `<div class="empty">Select or create a suite</div>`; loadSuites();
  };
}

// ------------------------------------------------------------------ project variables

const NEW_VAR = "\u0000new";

async function loadVars() {
  const r = await call("list_vars", {}).catch(() => null);
  if (!r) return;
  S.vars = r;
  renderVars();
}

function varEditRow(v) {
  return `<tr class="sel"><td><input id="vName" value="${esc(v.name)}" placeholder="name"></td><td><input id="vVal" value="${esc(v.value)}" placeholder="value, may use \${other}"></td><td>vars.yaml</td>
    <td class="act"><button class="tiny primary" id="vSave">Save</button> <button class="tiny" id="vCancel">Cancel</button></td></tr>`;
}

function renderVars() {
  const { vars, problems } = S.vars;
  $("#varProblems").innerHTML = problems.length ? `<ul class="issues">${problems.map((p) => `<li>${esc(p)}</li>`).join("")}</ul>` : "";
  const rows = vars.map((v) => {
    if (S.varEdit === v.name && v.editable) return varEditRow(v);
    return `<tr data-n="${esc(v.name)}" class="${v.editable ? "" : "inactive"}">
      <td class="id">${esc(v.name)}</td><td class="v">${esc(v.value)}</td><td>${esc(v.source)}</td>
      <td class="act">${v.editable ? `<button class="tiny" data-a="edit">Edit</button> <button class="tiny danger" data-a="del">Delete</button>` : `<span class="muted" title="Edit vrt.yaml to change it">read-only</span>`}</td></tr>`;
  });
  if (S.varEdit === NEW_VAR) rows.push(varEditRow({ name: "", value: "" }));
  $("#varTable tbody").innerHTML = rows.join("") || `<tr><td colspan="4" class="muted">No project variables yet</td></tr>`;
  $$("#varTable tr[data-n] button").forEach((b) => (b.onclick = async () => {
    const name = b.closest("tr").dataset.n;
    if (b.dataset.a === "edit") { S.varEdit = name; renderVars(); $("#vVal").focus(); }
    if (b.dataset.a === "del") {
      if (!(await confirmAsk(`Delete variable ${name}?`, "Cases that use it fail with an unknown variable unless they define it themselves."))) return;
      await call("delete_var", { name }, "Variable deleted").catch(() => {});
      loadVars();
    }
  }));
  const save = $("#vSave");
  if (!save) return;
  const old = S.varEdit === NEW_VAR ? null : S.varEdit;
  save.onclick = async () => {
    const name = $("#vName").value.trim();
    const value = $("#vVal").value;
    const problems = await call("set_var", { oldName: old, name, value }).catch(() => null);
    if (problems === null) return;
    toast(problems.length ? "Saved, but: " + problems.join("; ") : `Saved ${name}`, problems.length > 0);
    S.varEdit = null;
    loadVars();
  };
  $("#vCancel").onclick = () => { S.varEdit = null; renderVars(); };
  [$("#vName"), $("#vVal")].forEach((i) => (i.onkeydown = (e) => { if (e.key === "Enter") save.click(); if (e.key === "Escape") $("#vCancel").click(); }));
}

// ------------------------------------------------------------------ runs and diff review

async function loadRuns() {
  S.runs = await call("list_runs", { limit: 200 });
  renderRunList();
  if (S.runId) await openRun(S.runId, null, true);
  else if (S.runs.length) await openRun(S.runs[0].run_id, null, true);
  else $("#runDetail").innerHTML = `<div class="empty">No runs yet. Run cases from the Cases or Suites tab.</div>`;
}

function summaryBadges(s) {
  return VERDICTS.map((v) => [v, s[{ pass: "passed", fail: "failed", new: "new", unstable: "unstable", error: "errors" }[v]] || 0])
    .filter(([, n]) => n > 0).map(([v, n]) => `<span class="v ${v}">${n} ${v}</span>`).join(" ");
}

function renderRunList() {
  $("#runList").innerHTML = S.runs.map((r) => `<li data-r="${esc(r.run_id)}" class="${S.runId === r.run_id ? "active" : ""}">
      <div class="row"><span class="rid">${esc(r.run_id)}</span><span class="sel">${esc(r.selection || "")}</span></div>
      <div class="sum">${summaryBadges(r.summary)}${r.aborted ? ` <span class="v error">aborted</span>` : ""}</div></li>`).join("") || `<li class="muted">No runs</li>`;
  $$("#runList li[data-r]").forEach((li) => (li.onclick = () => openRun(li.dataset.r)));
}

function problemCount(run) {
  return run.cases.reduce((n, c) => n + c.checkpoints.filter((cp) => cp.verdict !== "pass").length + (c.error && !c.checkpoints.length ? 1 : 0), 0);
}

async function openRun(runId, focusCase = null, keepCp = false) {
  if (S.tab !== "runs") { S.runId = runId; S.focusCase = focusCase; showTab("runs"); return; }
  focusCase = focusCase || S.focusCase; S.focusCase = null;
  const run = await call("get_run", { runId }).catch(() => null);
  if (!run) return;
  const sameRun = S.runId === runId;
  S.runId = runId; S.run = run;
  renderRunList();
  const flat = flatCheckpoints();
  if (!(keepCp && sameRun && S.cp && flat.some((x) => x.case.id === S.cp.caseId && x.cp.name === S.cp.name))) {
    const pick = (focusCase && flat.find((x) => x.case.id === focusCase)) || flat.find((x) => x.cp.verdict !== "pass") || flat[0];
    S.cp = pick ? { caseId: pick.case.id, name: pick.cp.name } : null;
  }
  renderRun();
}

function flatCheckpoints() {
  const out = [];
  for (const c of S.run.cases) for (const cp of c.checkpoints) if (!S.view.problemsOnly || cp.verdict !== "pass") out.push({ case: c, cp });
  return out;
}

function renderRun() {
  const run = S.run;
  const el = $("#runDetail");
  el.innerHTML = `
    <div class="run-head">
      <h2>${esc(run.run_id)}</h2>
      <span>${summaryBadges(run.summary)}</span>
      <span class="muted">${esc(fmtTime(run.started_at))} · ${esc(run.host)}${run.selection ? " · " + esc(describeSel(run.selection)) : ""}</span>
      ${run.aborted ? `<span class="v error">aborted: ${esc(run.aborted)}</span>` : ""}
      <span class="spacer"></span>
      <label class="row"><input type="checkbox" id="rProblems" ${S.view.problemsOnly ? "checked" : ""}> problems only (${problemCount(run)})</label>
      <button id="rRerun" title="Run the same selection again">↻ Re-run</button>
      <button id="rReport">report.html</button>
      <button id="rDelete" class="danger">Delete run</button>
    </div>
    <div class="run-body">
      <div class="cp-list" id="cpList"></div>
      <div class="viewer ${S.view.fit ? "fit" : ""}" id="viewer"></div>
    </div>`;
  $("#rProblems").onchange = (e) => { S.view.problemsOnly = e.target.checked; renderRun(); };
  $("#rReport").onclick = () => call("open_in_system", { rel: `.vrt/runs/${run.run_id}/report.html` }).catch(() => {});
  $("#rRerun").onclick = () => startRun(run.selection || { cases: run.cases.map((c) => c.id) });
  $("#rDelete").onclick = async () => {
    if (!(await confirmAsk(`Delete run ${run.run_id}?`, "Its result, images and report are removed."))) return;
    await call("delete_run", { runId: run.run_id }, "Run deleted").catch(() => {});
    S.runId = null; loadRuns();
  };
  const list = $("#cpList");
  list.innerHTML = run.cases.map((c) => {
    const cps = c.checkpoints.filter((cp) => !S.view.problemsOnly || cp.verdict !== "pass");
    if (S.view.problemsOnly && !cps.length && c.verdict === "pass") return "";
    return `<div class="cp-case">${verdictBadge(c.verdict)} <span class="mono">${esc(c.id)}</span></div>
      ${c.error ? `<div class="case-err">${esc(c.error)}</div>` : ""}
      ${cps.map((cp) => `<div class="cp-item ${S.cp && S.cp.caseId === c.id && S.cp.name === cp.name ? "active" : ""}" data-c="${esc(c.id)}" data-n="${esc(cp.name)}">
        ${verdictBadge(cp.verdict)} ${esc(cp.name)}<span class="d">${cp.metrics ? (cp.metrics.diff_ratio * 100).toFixed(3) + "%" : ""}</span></div>`).join("")}`;
  }).join("") || `<div class="empty">Nothing to show</div>`;
  $$(".cp-item", list).forEach((it) => (it.onclick = () => { S.cp = { caseId: it.dataset.c, name: it.dataset.n }; renderRun(); }));
  renderViewer();
  $(".cp-item.active", list)?.scrollIntoView({ block: "nearest" });
}

function describeSel(s) {
  const parts = [];
  if (s.suite) parts.push("suite " + s.suite);
  if (s.tags?.length) parts.push("tags " + s.tags.join(","));
  if (s.cases?.length) parts.push(s.cases.length === 1 ? "case " + s.cases[0] : s.cases.length + " cases");
  return parts.join(", ") || "all";
}

function moveCp(delta) {
  const flat = flatCheckpoints();
  if (!flat.length) return;
  let i = flat.findIndex((x) => S.cp && x.case.id === S.cp.caseId && x.cp.name === S.cp.name);
  i = Math.max(0, Math.min(flat.length - 1, i + delta));
  S.cp = { caseId: flat[i].case.id, name: flat[i].cp.name };
  renderRun();
}

function renderViewer() {
  const v = $("#viewer");
  if (!S.cp) { v.innerHTML = `<div class="empty">This run has no checkpoints${S.view.problemsOnly ? " with problems" : ""}.</div>`; return; }
  const c = S.run.cases.find((x) => x.id === S.cp.caseId);
  const cp = c?.checkpoints.find((x) => x.name === S.cp.name);
  if (!cp) { v.innerHTML = `<div class="empty">Checkpoint not found</div>`; return; }
  const runImg = (p) => (p ? imgUrl(`run/${S.run.run_id}/${p}`) : null);
  const expected = runImg(cp.expected) || imgUrl(`baseline/${c.id}/${c.env_key}/${cp.name}.png`);
  const actual = runImg(cp.actual);
  const diff = runImg(cp.diff);
  const hasExpected = cp.verdict !== "new";
  const modes = [["side", "Side by side"], ["swipe", "Swipe"], ["onion", "Onion skin"], ["blink", "Blink"], ["diff", "Diff"], ["actual", "Actual"], ["expected", "Expected"]];
  const enabled = (m) => (m === "diff" ? !!diff : m === "actual" ? !!actual : ["swipe", "onion", "blink", "expected"].includes(m) ? hasExpected && !!actual : true);
  if (!enabled(S.view.mode)) S.view.mode = actual ? (hasExpected ? "side" : "actual") : "expected";
  v.innerHTML = `
    <div class="viewer-bar">
      ${modes.map(([m, l]) => `<button data-m="${m}" class="${S.view.mode === m ? "on" : ""}" ${enabled(m) ? "" : "disabled"}>${l}</button>`).join("")}
      <span class="sep"></span>
      <button id="vFit" class="${S.view.fit ? "on" : ""}" title="Fit to window / actual pixels">${S.view.fit ? "Fit" : "1:1"}</button>
      ${S.view.mode === "onion" ? `<input type="range" id="vOnion" min="0" max="100" value="${S.view.onion}" title="Actual opacity">` : ""}
      <span class="spacer"></span>
      <button id="vPrev" title="Previous (←, k)">◀</button><button id="vNext" title="Next (→, j)">▶</button>
    </div>
    <div class="viewer-main">
      <div class="stage" id="stage"></div>
      <div class="info" id="info"></div>
    </div>`;
  $$(".viewer-bar button[data-m]", v).forEach((b) => (b.onclick = () => { S.view.mode = b.dataset.m; renderViewer(); }));
  $("#vFit").onclick = () => { S.view.fit = !S.view.fit; $("#viewer").classList.toggle("fit", S.view.fit); renderViewer(); };
  $("#vPrev").onclick = () => moveCp(-1);
  $("#vNext").onclick = () => moveCp(1);
  if ($("#vOnion")) $("#vOnion").oninput = (e) => { S.view.onion = +e.target.value; const t = $("#stage img.top"); if (t) t.style.opacity = S.view.onion / 100; };
  renderStage($("#stage"), { expected: hasExpected ? expected : null, actual, diff });
  renderInfo($("#info"), c, cp);
}

function pane(cap, src) {
  return `<div class="pane"><span class="cap">${cap}</span>${src ? `<img src="${src}" alt="${cap}" onerror="this.replaceWith(Object.assign(document.createElement('div'),{className:'muted',textContent:'image not available'}))">` : `<div class="muted">none</div>`}</div>`;
}

function renderStage(stage, { expected, actual, diff }) {
  clearInterval(renderStage.blink);
  const m = S.view.mode;
  if (m === "side") {
    stage.innerHTML = `<div class="stage-inner side">${expected ? pane("expected", expected) : ""}${pane("actual", actual)}${diff ? pane("diff", diff) : ""}</div>`;
  } else if (m === "diff" || m === "actual" || m === "expected") {
    stage.innerHTML = `<div class="stage-inner single">${pane(m, { diff, actual, expected }[m])}</div>`;
  } else if (m === "onion") {
    stage.innerHTML = `<div class="stage-inner"><div class="pane"><span class="cap">expected ↔ actual</span><div class="stack"><img src="${expected}"><img class="top" src="${actual}" style="opacity:${S.view.onion / 100}"></div></div></div>`;
  } else if (m === "blink") {
    stage.innerHTML = `<div class="stage-inner"><div class="pane"><span class="cap" id="blinkCap">expected</span><div class="stack"><img src="${expected}"><img class="top" src="${actual}" style="opacity:0"></div></div></div>`;
    let on = false;
    renderStage.blink = setInterval(() => {
      const top = $("#stage img.top"); if (!top) return clearInterval(renderStage.blink);
      on = !on; top.style.opacity = on ? 1 : 0; $("#blinkCap").textContent = on ? "actual" : "expected";
    }, 700);
  } else if (m === "swipe") {
    stage.innerHTML = `<div class="stage-inner"><div class="pane"><span class="cap">← expected | actual →</span><div class="stack" id="swipe">
      <img src="${actual}" id="swA"><div class="swipe-clip" id="swClip"><img src="${expected}"></div><div class="swipe-line" id="swLine"></div></div></div></div>`;
    const box = $("#swipe"), clip = $("#swClip"), line = $("#swLine"), base = $("#swA");
    const place = () => {
      const w = base.getBoundingClientRect().width;
      clip.style.width = (w * S.view.swipe) / 100 + "px";
      clip.querySelector("img").style.width = w + "px";
      line.style.left = (w * S.view.swipe) / 100 - 1 + "px";
    };
    base.onload = place; place();
    const drag = (e) => { const r = box.getBoundingClientRect(); S.view.swipe = Math.max(0, Math.min(100, ((e.clientX - r.left) / r.width) * 100)); place(); };
    box.onmousedown = (e) => { drag(e); const mv = (ev) => drag(ev); const up = () => { document.removeEventListener("mousemove", mv); document.removeEventListener("mouseup", up); }; document.addEventListener("mousemove", mv); document.addEventListener("mouseup", up); e.preventDefault(); };
  }
}

function renderInfo(el, c, cp) {
  const m = cp.metrics || {};
  const th = cp.threshold || {};
  const pct = (x) => (x == null ? "–" : (x * 100).toFixed(4) + " %");
  const approveCmd = `vrt approve --run ${S.run.run_id} --case ${c.id} --checkpoint ${cp.name}${cp.verdict === "fail" ? " --failed" : ""}`;
  el.innerHTML = `
    <h3>${esc(c.id)} / ${esc(cp.name)}</h3>
    <div class="row">${verdictBadge(cp.verdict)}${cp.hash_match ? ` <span class="muted">identical image</span>` : ""}${cp.approved ? ` <span class="v pass">approved</span>` : ""}</div>
    ${cp.reasons?.length ? `<ul class="reasons">${cp.reasons.map((r) => `<li>${esc(r)}</li>`).join("")}</ul>` : "<br>"}
    <dl>
      ${m.width ? `<dt>size</dt><dd>${m.width} × ${m.height}</dd>` : ""}
      <dt>diff pixels</dt><dd>${m.diff_pixels ?? "–"}${m.compared_pixels ? ` / ${m.compared_pixels}` : ""}${th.max_diff_pixels != null ? ` <span class="muted">(max ${th.max_diff_pixels})</span>` : ""}</dd>
      <dt>diff ratio</dt><dd>${pct(m.diff_ratio)} <span class="muted">(max ${pct(th.max_diff_ratio ?? 0.001)})</span></dd>
      ${m.largest_cluster != null ? `<dt>largest cluster</dt><dd>${m.largest_cluster}${th.max_cluster_pixels != null ? ` <span class="muted">(max ${th.max_cluster_pixels})</span>` : ""}</dd>` : ""}
      ${m.diff_bbox ? `<dt>diff area</dt><dd>x ${m.diff_bbox.x}, y ${m.diff_bbox.y}, ${m.diff_bbox.w} × ${m.diff_bbox.h}</dd>` : ""}
      ${m.ssim != null ? `<dt>SSIM</dt><dd>${m.ssim.toFixed(5)} <span class="muted">(min ${th.min_ssim ?? 0.98})</span></dd>` : ""}
      ${m.antialiased_pixels != null ? `<dt>anti-aliased</dt><dd>${m.antialiased_pixels}</dd>` : ""}
      <dt>algorithm</dt><dd>${esc(cp.algorithm || "pixel")}</dd>
      <dt>tolerance</dt><dd>${th.pixel_tolerance ?? 0.1}</dd>
      <dt>stabilize</dt><dd>${cp.stabilize_frames} frame(s)</dd>
      <dt>duration</dt><dd>${cp.duration_ms} ms</dd>
      <dt>environment</dt><dd>${esc(c.env_key)}</dd>
      ${cp.baseline_sha256 ? `<dt>baseline</dt><dd class="mono">${esc(cp.baseline_sha256.slice(0, 16))}</dd>` : ""}
      ${cp.actual_sha256 ? `<dt>actual</dt><dd class="mono">${esc(cp.actual_sha256.slice(0, 16))}</dd>` : ""}
    </dl>
    <details><summary>Steps of ${esc(c.id)} (${c.steps.length})</summary>
      <table class="steps">${c.steps.map((s) => `<tr class="${s.ok ? "" : "bad"}"><td>${s.index + 1}</td><td>${esc(s.kind)}</td><td>${esc(s.message)}</td><td class="muted">${s.duration_ms}ms</td></tr>`).join("")}</table>
    </details>
    ${["new", "fail"].includes(cp.verdict) && !cp.approved ? `<div class="hint">Approving is not part of the app yet. To accept this image as the baseline, run:<br><code>${esc(approveCmd)}</code></div>` : ""}
    <div class="row" style="margin-top:10px"><button id="iCase">Open case</button><button id="iHist">History</button></div>`;
  $("#iCase").onclick = () => { S.current = c.id; S.detailTab = "details"; showTab("cases"); };
  $("#iHist").onclick = () => { S.current = c.id; S.detailTab = "history"; showTab("cases"); };
}

// ------------------------------------------------------------------ running

async function startRun(req) {
  if (S.running) { toast("A run is already in progress", true); return; }
  const r = { cases: req.cases || [], tags: req.tags || [], suite: req.suite || null, fail_fast: false };
  $("#runLog").textContent = "";
  S.runCount = { done: 0, total: 0 };
  $("#runTitle").textContent = "Starting…";
  $("#runProgress").textContent = "";
  try { await invoke("start_run", { req: r }); } catch (e) { toast(String(e), true); return; }
  setRunning(true);
}

function setRunning(on) {
  S.running = on;
  $("#runBar").classList.toggle("hidden", !on && !$("#runLog").textContent);
  $(".spinner").classList.toggle("hidden", !on);
  $("#btnCancel").classList.toggle("hidden", !on);
}

function logLine(s) {
  const el = $("#runLog");
  el.textContent += s + "\n";
  el.scrollTop = el.scrollHeight;
}

function onRunEvent(ev) {
  // Parallel runs interleave cases: prefix their lines with the worker, [n].
  if (ev.event === "case_started") S.runInstance[ev.case_id] = ev.instance;
  const p = S.runWorkers > 1 && ev.case_id && S.runInstance[ev.case_id] ? `[${S.runInstance[ev.case_id]}] ` : "";
  switch (ev.event) {
    case "run_started":
      S.runCount = { done: 0, total: ev.cases.length };
      S.runWorkers = ev.workers || 1;
      S.runInstance = {};
      $("#runTitle").textContent = `Run ${ev.run_id}`;
      logLine(`run ${ev.run_id}: ${ev.cases.length} case(s)${S.runWorkers > 1 ? `, ${S.runWorkers} at a time` : ""}`);
      break;
    case "case_started": logLine(`\n${p}▶ ${ev.case_id} ${ev.title}`); $("#runProgress").textContent = `${S.runCount.done + 1}/${S.runCount.total} ${ev.case_id}`; break;
    case "env_detected": logLine(`${p}  env ${ev.env_key}`); break;
    case "step_finished": if (ev.kind !== "capture") logLine(`${p}  ${ev.ok ? "·" : "✗"} ${ev.index + 1} ${ev.kind} ${ev.message} (${ev.duration_ms} ms)`); break;
    case "checkpoint": logLine(`${p}  ${ev.result.verdict.toUpperCase()} checkpoint ${ev.result.name}${ev.result.metrics ? ` diff ${(ev.result.metrics.diff_ratio * 100).toFixed(4)}%` : ""}`); break;
    case "case_finished": S.runCount.done++; $("#runProgress").textContent = `${S.runCount.done}/${S.runCount.total} done`; logLine(`${p}  = ${ev.case_id}: ${ev.verdict.toUpperCase()}${ev.error ? " — " + ev.error : ""}`); break;
    case "run_finished": logLine(`\n${ev.summary.cases} cases: ${ev.summary.passed} pass, ${ev.summary.failed} fail, ${ev.summary.new} new, ${ev.summary.unstable} unstable, ${ev.summary.errors} error`); break;
  }
}

// ------------------------------------------------------------------ wiring

async function reload() {
  if (!S.project) return;
  try { S.project = await invoke("project_info"); } catch (e) { toast(String(e), true); }
  showTab(S.tab);
}

function wire() {
  $$("#tabs button").forEach((b) => (b.onclick = async () => {
    if (S.tab === "author") { if (!(await closeEditor())) return; }
    else if (S.dirtyYaml && !(await confirmAsk("Discard changes?", "The YAML of the current case has unsaved changes.", "Discard"))) return;
    S.dirtyYaml = false; showTab(b.dataset.tab);
  }));
  $("#btnOpen").onclick = openDialog;
  $("#wOpen").onclick = openDialog;
  $("#wInit").onclick = initDialog;
  $("#btnReveal").onclick = () => S.project && call("reveal_project", {}).catch(() => {});
  $("#btnReload").onclick = reload;
  $("#btnNewCase").onclick = () => wizard();
  $("#btnNewGroup").onclick = newGroupDialog;
  $("#btnNewSuite").onclick = () => { S.suite = "\u0000new"; renderSuiteList(); renderSuiteEditor(null); };
  $("#btnRunAll").onclick = () => startRun({});
  $("#btnNewVar").onclick = () => { S.varEdit = NEW_VAR; renderVars(); $("#vName").focus(); };
  $("#btnCancel").onclick = () => { invoke("cancel_run"); $("#runTitle").textContent = "Cancelling…"; };
  $("#btnLog").onclick = () => $("#runLog").classList.toggle("hidden");
  let t;
  $("#fText").oninput = () => { clearTimeout(t); t = setTimeout(loadCases, 200); };
  ["#fStatus", "#fPriority", "#fLast"].forEach((s) => ($(s).onchange = loadCases));
  $("#chkAll").onchange = (e) => { S.cases.filter((c) => !c.error).forEach((c) => (e.target.checked ? S.selected.add(c.id) : S.selected.delete(c.id))); renderCaseTable(); renderBulk(); };
  $$("#caseTable th[data-sort]").forEach((th) => (th.onclick = () => { const k = th.dataset.sort; S.sort = { key: k, dir: S.sort.key === k ? -S.sort.dir : 1 }; renderCaseTable(); }));
  $$("#bulkBar button").forEach((b) => (b.onclick = () => bulk(b.dataset.bulk)));
  wireEditor();
  document.addEventListener("keydown", (e) => {
    if (e.key === "F5") { e.preventDefault(); reload(); }
    if (S.tab !== "runs" || /INPUT|TEXTAREA|SELECT/.test(e.target.tagName) || !$("#modal").classList.contains("hidden")) return;
    if (e.key === "ArrowRight" || e.key === "j") moveCp(1);
    if (e.key === "ArrowLeft" || e.key === "k") moveCp(-1);
    const modes = { 1: "side", 2: "swipe", 3: "onion", 4: "blink", 5: "diff", 6: "actual", 7: "expected" };
    if (modes[e.key]) { const b = $(`.viewer-bar button[data-m="${modes[e.key]}"]`); if (b && !b.disabled) b.click(); }
    if (e.key === "f") $("#vFit")?.click();
  });
  T.event.listen("run-event", (e) => onRunEvent(e.payload));
  T.event.listen("run-done", async (e) => {
    setRunning(false);
    toast(`Run ${e.payload} finished`);
    $("#runTitle").textContent = `Run ${e.payload} finished`;
    S.runId = e.payload;
    if (S.tab === "runs") loadRuns(); else showTab("runs");
  });
  T.event.listen("run-failed", (e) => { setRunning(false); $("#runTitle").textContent = "Run failed"; logLine("error: " + e.payload); toast(e.payload, true); });
}

async function boot() {
  wire();
  renderWelcome();
  $("#welcome").classList.remove("hidden");
  if (await invoke("is_running")) setRunning(true);
  const start = await invoke("startup_project");
  const last = recent()[0];
  if (start) await openProject(start).catch(() => {});
  else if (last) await openProject(last).catch(() => {});
}

// After author.js (loaded next) has defined the editor.
window.addEventListener("DOMContentLoaded", boot);
