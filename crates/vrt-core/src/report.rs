//! Reports: JUnit XML (for a future CI) and a self-contained HTML page that
//! sits next to the run's images.

use crate::result::{RunResult, Verdict};
use std::fmt::Write;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// JUnit XML: one testsuite per run, one testcase per checkpoint (or per case
/// when it errored before any checkpoint).
pub fn junit(run: &RunResult) -> String {
    let mut tests = 0;
    let mut failures = 0;
    let mut errors = 0;
    let mut body = String::new();
    for c in &run.cases {
        let secs = c.duration_ms as f64 / 1000.0;
        if c.checkpoints.is_empty() || c.error.is_some() {
            tests += 1;
            let _ = write!(body, "  <testcase classname=\"{}\" name=\"(case)\" time=\"{secs:.3}\">", xml_escape(&c.id));
            if let Some(e) = &c.error {
                errors += 1;
                let _ = write!(body, "<error message=\"{}\"/>", xml_escape(e));
            }
            body.push_str("</testcase>\n");
        }
        for cp in &c.checkpoints {
            tests += 1;
            let _ = write!(
                body,
                "  <testcase classname=\"{}\" name=\"{}\" time=\"{:.3}\">",
                xml_escape(&c.id),
                xml_escape(&cp.name),
                cp.duration_ms as f64 / 1000.0
            );
            match cp.verdict {
                Verdict::Pass => {}
                Verdict::New => {
                    failures += 1;
                    let _ = write!(body, "<failure type=\"new\" message=\"no baseline (approve to accept)\"/>");
                }
                Verdict::Fail => {
                    failures += 1;
                    let _ = write!(body, "<failure type=\"visual\" message=\"{}\"/>", xml_escape(&cp.reasons.join("; ")));
                }
                Verdict::Unstable => {
                    failures += 1;
                    let _ = write!(body, "<failure type=\"unstable\" message=\"{}\"/>", xml_escape(&cp.reasons.join("; ")));
                }
                Verdict::Error => {
                    errors += 1;
                    let _ = write!(body, "<error message=\"{}\"/>", xml_escape(&cp.reasons.join("; ")));
                }
            }
            body.push_str("</testcase>\n");
        }
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuite name=\"{}\" tests=\"{tests}\" failures=\"{failures}\" errors=\"{errors}\" timestamp=\"{}\">\n{body}</testsuite>\n",
        xml_escape(&run.project),
        xml_escape(&run.started_at)
    )
}

fn h(s: &str) -> String {
    xml_escape(s)
}

/// HTML review page. Image paths are relative to the run folder, so the page
/// must be written there (`report.html`).
pub fn html(run: &RunResult) -> String {
    let s = &run.summary;
    let mut rows = String::new();
    for c in &run.cases {
        let _ = write!(
            rows,
            "<section class=\"case {v}\"><h2><span class=\"badge {v}\">{v}</span> {id} <small>{title}</small></h2><p class=\"meta\">target <code>{target}</code> · env <code>{env}</code>{inst} · {ms} ms</p>",
            v = c.verdict,
            id = h(&c.id),
            title = h(&c.title),
            target = h(&c.target),
            env = h(&c.env_key),
            inst = c.instance.map(|i| format!(" · worker {i}")).unwrap_or_default(),
            ms = c.duration_ms
        );
        if let Some(e) = &c.error {
            let _ = write!(rows, "<pre class=\"error\">{}</pre>", h(e));
        }
        for cp in &c.checkpoints {
            let _ = write!(rows, "<div class=\"cp\"><h3><span class=\"badge {v}\">{v}</span> {n}", v = cp.verdict, n = h(&cp.name));
            if cp.approved.is_some() {
                rows.push_str(" <span class=\"badge pass\">approved</span>");
            }
            rows.push_str("</h3>");
            if !cp.reasons.is_empty() {
                let _ = write!(rows, "<p>{}</p>", h(&cp.reasons.join("; ")));
            }
            if let Some(m) = &cp.metrics {
                let _ = write!(
                    rows,
                    "<p class=\"meta\">{}x{} · diff {} px ({:.4}%) · largest cluster {} px · AA {} px{}</p>",
                    m.width,
                    m.height,
                    m.diff_pixels,
                    m.diff_ratio * 100.0,
                    m.largest_cluster,
                    m.antialiased_pixels,
                    m.ssim.map(|v| format!(" · SSIM {v:.5}")).unwrap_or_default()
                );
            }
            rows.push_str("<div class=\"imgs\">");
            for (label, p) in [("expected", &cp.expected), ("actual", &cp.actual), ("diff", &cp.diff)] {
                if let Some(p) = p {
                    let _ = write!(rows, "<figure><figcaption>{label}</figcaption><a href=\"{p}\"><img src=\"{p}\" loading=\"lazy\"></a></figure>", p = h(p));
                }
            }
            rows.push_str("</div>");
            if let (Some(e), Some(a)) = (&cp.expected, &cp.actual) {
                // Slider overlay: drag to reveal expected over actual.
                let _ = write!(
                    rows,
                    "<details><summary>slider</summary><div class=\"slider\"><img src=\"{a}\"><div class=\"top\"><img src=\"{e}\"></div><input type=\"range\" min=\"0\" max=\"100\" value=\"50\" oninput=\"this.previousElementSibling.style.width=this.value+'%'\"></div></details>",
                    a = h(a),
                    e = h(e)
                );
            }
            rows.push_str("</div>");
        }
        rows.push_str("<details><summary>steps</summary><ol class=\"steps\">");
        for st in &c.steps {
            let _ = write!(rows, "<li class=\"{}\"><code>{}</code> {} <small>{} ms</small></li>", if st.ok { "ok" } else { "bad" }, h(&st.kind), h(&st.message), st.duration_ms);
        }
        rows.push_str("</ol></details></section>");
    }
    let aborted = run.aborted.as_ref().map(|a| format!("<pre class=\"error\">run aborted: {}</pre>", h(a))).unwrap_or_default();
    format!(
        r#"<!doctype html><html lang="ko"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>VRT report {run_id}</title>
<style>
:root{{--bg:#fff;--fg:#1d1d1f;--mut:#666;--card:#f5f5f7;--pass:#1a7f37;--fail:#cf222e;--new:#9a6700;--error:#8250df}}
@media (prefers-color-scheme:dark){{:root{{--bg:#111;--fg:#eee;--mut:#999;--card:#1c1c1e}}}}
body{{background:var(--bg);color:var(--fg);font:14px/1.5 system-ui,sans-serif;margin:0;padding:16px;max-width:1400px;margin:auto}}
.badge{{display:inline-block;padding:0 8px;border-radius:10px;color:#fff;font-size:12px;text-transform:uppercase}}
.badge.pass{{background:var(--pass)}}.badge.fail{{background:var(--fail)}}.badge.new{{background:var(--new)}}.badge.error{{background:var(--error)}}.badge.unstable{{background:#bc4c00}}
section.case{{background:var(--card);border-radius:8px;padding:8px 16px;margin:12px 0}}
.meta,small{{color:var(--mut)}} pre.error{{white-space:pre-wrap;color:var(--fail)}}
.imgs{{display:flex;gap:8px;flex-wrap:wrap}} figure{{margin:0;flex:1 1 280px;max-width:440px;min-width:0}} figcaption{{color:var(--mut);font-size:12px}}
.imgs img{{width:100%;height:auto;border:1px solid #8884;image-rendering:pixelated}}
.slider{{position:relative;display:inline-block;max-width:100%}} .slider img{{display:block;max-width:100%}}
.slider .top{{position:absolute;top:0;left:0;width:50%;overflow:hidden;border-right:2px solid var(--fail)}} .slider .top img{{max-width:none}}
.slider input{{width:100%}} li.bad{{color:var(--fail)}}
</style></head><body>
<h1>VRT report <small>{project} · {run_id}</small></h1>
<p>{cases} cases: <span class="badge pass">{passed} pass</span> <span class="badge fail">{failed} fail</span> <span class="badge new">{new} new</span> <span class="badge unstable">{unstable} unstable</span> <span class="badge error">{errors} error</span> · host {host}{workers} · {started} → {finished}</p>
{aborted}{rows}
</body></html>
"#,
        run_id = h(&run.run_id),
        project = h(&run.project),
        cases = s.cases,
        passed = s.passed,
        failed = s.failed,
        new = s.new,
        unstable = s.unstable,
        errors = s.errors,
        host = h(&run.host),
        workers = run.workers.map(|w| format!(" · {w} workers")).unwrap_or_default(),
        started = h(&run.started_at),
        finished = h(&run.finished_at),
    )
}

/// Write `report.html` and `junit.xml` into the run folder.
pub fn write_reports(run: &RunResult, run_dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::write(run_dir.join("report.html"), html(run))?;
    std::fs::write(run_dir.join("junit.xml"), junit(run))?;
    Ok(())
}
