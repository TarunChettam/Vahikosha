//! The connector's status page on this PC only: http://127.0.0.1:8475
//!
//! Shows whether Tally answers and each linked business's last sync, and lets the Owner link
//! this PC with a code from the web app. It listens on 127.0.0.1 only, accepts only requests
//! addressed to 127.0.0.1 or localhost (so other websites cannot reach it through DNS tricks),
//! and changes need a custom header that other websites' pages cannot send.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::agent::Shared;
use crate::config::TallyAddress;

pub const PORT: u16 = 8475;

async fn guard(req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let host_ok = host
        .rsplit_once(':')
        .map(|(h, _)| h)
        .is_some_and(|h| h == "127.0.0.1" || h == "localhost");
    if !host_ok {
        return (
            StatusCode::FORBIDDEN,
            "open this page as http://127.0.0.1:8475",
        )
            .into_response();
    }
    if req.method() != axum::http::Method::GET
        && req
            .headers()
            .get("x-vahikosha")
            .and_then(|v| v.to_str().ok())
            != Some("1")
    {
        return (StatusCode::FORBIDDEN, "not allowed").into_response();
    }
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().expect("header"));
    h.insert("x-frame-options", "DENY".parse().expect("header"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-ancestors 'none'"
            .parse()
            .expect("header"),
    );
    resp
}

pub fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/status.json", get(status))
        .route("/link", post(link))
        .route("/forget", post(forget))
        .route("/tally", post(set_tally))
        .route("/address", post(set_address))
        .layer(middleware::from_fn(guard))
        .with_state(shared)
}

pub async fn serve(shared: Arc<Shared>, port: u16) -> std::io::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router(shared)).await
}

async fn status(State(s): State<Arc<Shared>>) -> impl IntoResponse {
    Json(s.snapshot())
}

#[derive(Deserialize)]
struct LinkBody {
    server: String,
    code: String,
}

fn answer(r: Result<serde_json::Value, String>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "message": e }))).into_response(),
    }
}

async fn link(State(s): State<Arc<Shared>>, _h: HeaderMap, Json(b): Json<LinkBody>) -> Response {
    answer(
        s.link(&b.server, &b.code)
            .await
            .map(|name| json!({ "workspace_name": name })),
    )
}

#[derive(Deserialize)]
struct ForgetBody {
    workspace_id: String,
}

async fn forget(State(s): State<Arc<Shared>>, Json(b): Json<ForgetBody>) -> Response {
    answer(s.forget(&b.workspace_id).map(|_| json!({ "ok": true })))
}

async fn set_tally(State(s): State<Arc<Shared>>, Json(b): Json<TallyAddress>) -> Response {
    answer(s.set_tally(b).map(|_| json!({ "ok": true })))
}

#[derive(Deserialize)]
struct AddressBody {
    server: String,
}

async fn set_address(State(s): State<Arc<Shared>>, Json(b): Json<AddressBody>) -> Response {
    answer(s.set_address(&b.server).map(|a| json!({ "server": a })))
}

const PAGE: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Vahikosha Sync</title>
<style>
  :root { --brand:#24458F; --ink:#14234B; --gold:#E9A51A; --cream:#FFF5DF; --bg:#F6F7FB; --line:#D8DCE8;
          --muted:#4A5573; --ok:#1F7A4D; --warn:#8A5A00; --bad:#B42318; }
  * { box-sizing:border-box; }
  body { margin:0; font:15px/1.5 "Segoe UI", system-ui, sans-serif; color:var(--ink); background:var(--bg); }
  header { background:var(--ink); color:#fff; padding:14px 20px; display:flex; align-items:center; gap:12px; }
  header b { font-size:17px; }
  header .gold { width:10px; height:22px; background:var(--gold); border-radius:2px; }
  main { max-width:760px; margin:0 auto; padding:20px 16px 40px; }
  section { background:#fff; border:1px solid var(--line); border-radius:10px; padding:16px 18px; margin-bottom:16px; }
  h2 { font-size:16px; margin:0 0 10px; }
  .row { display:flex; justify-content:space-between; gap:12px; flex-wrap:wrap; padding:6px 0; border-top:1px solid var(--line); }
  .row:first-of-type { border-top:0; }
  .muted { color:var(--muted); }
  .badge { display:inline-block; padding:2px 10px; border-radius:999px; font-size:13px; font-weight:600; }
  .ok { background:#E3F4EA; color:var(--ok); } .warn { background:#FFF1D6; color:var(--warn); } .bad { background:#FDE7E5; color:var(--bad); }
  label { display:block; font-weight:600; margin:10px 0 4px; }
  input { width:100%; padding:9px 11px; border:1px solid #9AA3BA; border-radius:8px; font:inherit; }
  input:focus-visible, button:focus-visible { outline:3px solid var(--gold); outline-offset:2px; }
  button { margin-top:12px; padding:9px 16px; border-radius:8px; border:0; background:var(--brand); color:#fff; font:inherit; font-weight:600; cursor:pointer; }
  button.plain { background:#fff; color:var(--brand); border:1px solid var(--brand); }
  .msg { margin-top:10px; min-height:1.5em; }
  ul { margin:6px 0 0; padding-left:20px; }
</style>
</head>
<body>
<header><span class="gold" aria-hidden="true"></span><b>Vahikosha Sync</b><span class="muted" style="color:#C9D2EA" id="ver"></span></header>
<main>
  <section aria-labelledby="t1">
    <h2 id="t1">Tally on this PC</h2>
    <div id="tally" class="muted">Checking...</div>
  </section>
  <section aria-labelledby="t2">
    <h2 id="t2">Businesses this PC sends Tally data to</h2>
    <div id="links" class="muted">None yet.</div>
  </section>
  <section aria-labelledby="t3">
    <h2 id="t3">Link this PC to a business</h2>
    <p class="muted">In Vahikosha, open Tally, then "Link the Tally PC", and type the code it shows here.</p>
    <form id="link">
      <label for="server">Vahikosha address</label>
      <input id="server" name="server" value="https://app.vahikosha.space" autocomplete="url" required>
      <label for="code">Link code</label>
      <input id="code" name="code" placeholder="ABCDE-12345" autocomplete="off" required>
      <button type="submit">Link</button>
      <div class="msg" id="linkmsg" role="status"></div>
    </form>
  </section>
  <section aria-labelledby="t4">
    <h2 id="t4">Where Tally listens</h2>
    <form id="tallyform">
      <label for="host">PC running Tally</label><input id="host" required>
      <label for="port">Port</label><input id="port" inputmode="numeric" required>
      <button class="plain" type="submit">Save</button>
      <div class="msg" id="tallymsg" role="status"></div>
    </form>
  </section>
</main>
<script>
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]));
const when = (ms) => ms ? new Date(ms).toLocaleString("en-IN") : "never";
const post = async (path, body) => {
  const r = await fetch(path, { method:"POST", headers:{ "content-type":"application/json", "x-vahikosha":"1" }, body: JSON.stringify(body) });
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(v.message || "Something went wrong");
  return v;
};
const states = { idle:["ok","Working"], syncing:["warn","Syncing now"], pushing:["warn","Pushing to Tally"], starting:["warn","Starting"],
                 offline:["bad","Cannot reach Vahikosha"], error:["bad","Problem"], unlinked:["bad","Unlinked in Vahikosha"] };
let filled = false;
async function refresh() {
  let s;
  try { s = await (await fetch("/status.json")).json(); } catch { return; }
  $("ver").textContent = "version " + s.version + " on " + s.pc_name;
  if (!filled) { $("host").value = s.tally_address.host; $("port").value = s.tally_address.port;
                 if (s.server_address) $("server").value = s.server_address; filled = true; }
  const t = s.tally;
  $("tally").innerHTML = t.reachable
    ? `<span class="badge ok">Tally answers</span> <span class="muted">${esc(t.product === "tally_erp9" ? "Tally.ERP 9" : "TallyPrime")}</span>` +
      (t.companies.length ? `<ul>${t.companies.map(c => `<li>${esc(c.name)}</li>`).join("")}</ul>` : `<p>No company is open in Tally.</p>`)
    : `<span class="badge bad">Tally not reachable</span><p>${esc(t.error || "Open Tally on this PC.")}</p>`;
  $("links").innerHTML = s.links.length ? s.links.map(l => {
    const [cls, label] = states[l.state] || ["warn", l.state];
    const o = l.last_outcome;
    return `<div class="row"><div><b>${esc(l.workspace_name)}</b><div class="muted">${esc(l.company ? "Company: " + l.company : "Choose the Tally company in Vahikosha")}</div>
      <div class="muted">Last sync: ${when(l.last_sync_at)}${o ? ` (${o.masters} masters, ${o.vouchers} vouchers)` : ""}</div>
      ${l.last_error ? `<div style="color:var(--bad)">${esc(l.last_error)}</div>` : ""}</div>
      <div><span class="badge ${cls}">${label}</span><br><button class="plain" data-forget="${esc(l.workspace_id)}">Remove</button></div></div>`;
  }).join("") : "None yet.";
}
$("links").addEventListener("click", async (e) => {
  const id = e.target.dataset && e.target.dataset.forget;
  if (!id) return;
  try { await post("/forget", { workspace_id: id }); refresh(); } catch (err) { $("linkmsg").textContent = err.message; }
});
$("link").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("linkmsg").textContent = "Linking...";
  try {
    const v = await post("/link", { server: $("server").value, code: $("code").value });
    $("linkmsg").textContent = "Linked to " + v.workspace_name + ". Now choose the Tally company in Vahikosha.";
    $("code").value = ""; refresh();
  } catch (err) { $("linkmsg").textContent = err.message; }
});
$("tallyform").addEventListener("submit", async (e) => {
  e.preventDefault();
  try { await post("/tally", { host: $("host").value.trim(), port: Number($("port").value) }); $("tallymsg").textContent = "Saved."; }
  catch (err) { $("tallymsg").textContent = err.message; }
});
refresh(); setInterval(refresh, 3000);
</script>
</body>
</html>
"##;
