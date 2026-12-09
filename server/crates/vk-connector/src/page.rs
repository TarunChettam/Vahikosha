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
<title>Tally Sync - Vahikosha</title>
<style>
  /* Minimal, like the Chittam Enterprises app's Tally Sync window (Tarun, 9 Dec 2026): one plain
     window, a title line, small white cards with small capital headings, no banner or big blocks. */
  :root { --brand:#24458F; --ink:#14234B; --gold:#E9A51A; --page:#FAFAFA; --line:#E4E6EC; --soft:#5B6478;
          --ok:#1F7A4D; --warn:#B26B00; --bad:#B42318; }
  * { box-sizing:border-box; }
  body { margin:0; font:13px/1.45 "Segoe UI", system-ui, sans-serif; color:var(--ink); background:var(--page); }
  .wrap { max-width:900px; margin:0 auto; padding:16px 20px 20px; }
  h1 { font-size:20px; margin:0; font-weight:700; }
  .sub { color:var(--soft); margin:2px 0 14px; }
  .grid { display:grid; grid-template-columns:1fr 1fr; gap:12px; align-items:start; }
  @media (max-width:700px) { .grid { grid-template-columns:1fr; } }
  .card { background:#fff; border:1px solid var(--line); border-radius:6px; padding:12px 14px; }
  .card + .card { margin-top:12px; }
  h2 { font-size:11px; letter-spacing:.06em; text-transform:uppercase; color:var(--soft); margin:0 0 8px; font-weight:700; }
  .head { display:flex; align-items:center; gap:8px; font-weight:700; font-size:14px; }
  .dot { width:10px; height:10px; border-radius:50%; background:var(--ok); flex:none; }
  .dot.warn { background:var(--gold); } .dot.bad { background:var(--bad); }
  table { width:100%; border-collapse:collapse; margin-top:8px; }
  td { padding:5px 0; border-top:1px solid var(--line); vertical-align:top; }
  td.r { text-align:right; white-space:nowrap; padding-left:8px; }
  .soft { color:var(--soft); } .err { color:var(--bad); }
  .st { font-weight:600; } .st.ok { color:var(--ok); } .st.warn { color:var(--warn); } .st.bad { color:var(--bad); }
  ul { margin:0; padding-left:18px; }
  label { display:block; font-weight:600; margin:8px 0 3px; }
  input { width:100%; padding:6px 8px; border:1px solid #A7AEC0; border-radius:4px; font:inherit; color:inherit; }
  .row2 { display:grid; grid-template-columns:1fr 90px; gap:8px; }
  input:focus-visible, button:focus-visible, summary:focus-visible { outline:2px solid var(--gold); outline-offset:1px; }
  button { margin-top:10px; padding:6px 14px; border-radius:4px; border:0; background:var(--brand); color:#fff; font:inherit; font-weight:600; cursor:pointer; }
  button.link { background:none; color:var(--soft); margin:0; padding:0; font-weight:400; font-size:12px; text-decoration:underline; }
  .msg { margin-top:6px; min-height:1.3em; }
  details summary { cursor:pointer; color:var(--brand); font-weight:600; }
  .foot { margin-top:12px; color:var(--soft); font-size:12px; }
</style>
</head>
<body>
<div class="wrap">
  <h1>Tally Sync</h1>
  <p class="sub">Sends balances, bills, stock and entries from Tally on this PC to Vahikosha. Nothing is written into Tally unless an Owner or Accountant presses Push to Tally.</p>
  <div class="grid">
    <div>
      <section class="card" aria-labelledby="t1">
        <h2 id="t1">Status</h2>
        <div class="head" role="status"><span class="dot warn" id="dot" aria-hidden="true"></span><span id="headline">Checking...</span></div>
        <table id="links" aria-label="Companies this PC sends"></table>
      </section>
      <section class="card" aria-labelledby="t2">
        <h2 id="t2">Open in Tally</h2>
        <div id="tally" class="soft">Checking...</div>
      </section>
    </div>
    <div>
      <section class="card" aria-labelledby="t3">
        <h2 id="t3">Link a company</h2>
        <details id="linkbox">
          <summary>Link this PC with a code</summary>
          <p class="soft">In Vahikosha open Tally, press "Link the Tally PC" and type the code here. One link sends every company you tick there.</p>
          <form id="link">
            <label for="code">Link code</label>
            <input id="code" name="code" placeholder="ABCDE-12345" autocomplete="off" required>
            <label for="server">Vahikosha address</label>
            <input id="server" name="server" value="https://app.vahikosha.space" autocomplete="url" required>
            <button type="submit">Link</button>
            <div class="msg" id="linkmsg" role="status"></div>
          </form>
        </details>
      </section>
      <section class="card" aria-labelledby="t4">
        <h2 id="t4">Tally address</h2>
        <form id="tallyform">
          <div class="row2">
            <div><label for="host">PC running Tally</label><input id="host" required></div>
            <div><label for="port">Port</label><input id="port" inputmode="numeric" required></div>
          </div>
          <button type="submit">Save</button>
          <div class="msg" id="tallymsg" role="status"></div>
        </form>
      </section>
    </div>
  </div>
  <div class="foot" id="ver"></div>
</div>
<script>
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]));
const time = (ms) => {
  if (!ms) return "not yet";
  const d = new Date(ms), now = new Date();
  const t = d.toLocaleTimeString("en-IN", { hour:"numeric", minute:"2-digit" });
  return d.toDateString() === now.toDateString() ? t : d.toLocaleDateString("en-IN", { day:"numeric", month:"short" }) + " " + t;
};
const post = async (path, body) => {
  const r = await fetch(path, { method:"POST", headers:{ "content-type":"application/json", "x-vahikosha":"1" }, body: JSON.stringify(body) });
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(v.message || "Something went wrong");
  return v;
};
const states = { idle:["ok","Synced"], syncing:["warn","Syncing"], pushing:["warn","Pushing to Tally"], starting:["warn","Starting"],
                 offline:["bad","No internet"], error:["bad","Problem"], unlinked:["bad","Unlinked"] };
let filled = false;
async function refresh() {
  let s;
  try { s = await (await fetch("/status.json")).json(); } catch { return; }
  $("ver").textContent = "Vahikosha Sync " + s.version + " on " + s.pc_name + (s.update ? " · update " + s.update + " ready" : "");
  if (!filled) { $("host").value = s.tally_address.host; $("port").value = s.tally_address.port;
                 if (s.server_address) $("server").value = s.server_address; filled = true; }
  const t = s.tally;
  $("tally").innerHTML = t.reachable
    ? (t.companies.length ? `<ul>${t.companies.map(c => `<li>${esc(c.name)}</li>`).join("")}</ul>` : `No company is open in Tally.`)
      + `<div class="soft" style="margin-top:4px">${esc(t.product === "tally_erp9" ? "Tally.ERP 9" : "TallyPrime")} answers.</div>`
    : `<span class="err">Tally is not reachable.</span> ${esc(t.error || "Open Tally on this PC.")}`;
  const bad = s.links.filter(l => (states[l.state] || ["warn"])[0] === "bad" || l.last_error);
  const busy = s.links.some(l => (states[l.state] || ["warn"])[0] === "warn");
  const last = Math.max(0, ...s.links.map(l => l.last_sync_at || 0));
  let lvl = "ok", head = last ? "Synced at " + time(last) : "Not synced yet";
  if (!s.links.length) { lvl = "warn"; head = "Not linked yet"; }
  else if (!t.reachable) { lvl = "bad"; head = "Tally not reachable"; }
  else if (bad.length) { lvl = "bad"; head = bad.length === 1 ? "Problem with " + bad[0].workspace_name : "Problem with " + bad.length + " companies"; }
  else if (busy) { lvl = "warn"; head = "Syncing..."; }
  $("dot").className = "dot " + lvl;
  $("headline").textContent = head;
  $("linkbox").open = $("linkbox").open || !s.links.length;
  $("links").innerHTML = s.links.map(l => {
    const [cls, label] = states[l.state] || ["warn", l.state];
    const o = l.last_outcome;
    return `<tr><td><b>${esc(l.workspace_name)}</b><div class="soft">${l.company ? esc(l.company) : "Choose its Tally company in Vahikosha"}${o ? ` · ${o.vouchers} entries` : ""}</div>
      ${l.last_error ? `<div class="err">${esc(l.last_error)}</div>` : ""}</td>
      <td class="r"><span class="st ${cls}">${label}</span> <span class="soft">${time(l.last_sync_at)}</span><br>
      <button class="link" data-forget="${esc(l.workspace_id)}" aria-label="Stop sending ${esc(l.workspace_name)}">Remove</button></td></tr>`;
  }).join("");
}
$("links").addEventListener("click", async (e) => {
  const id = e.target.dataset && e.target.dataset.forget;
  if (!id || !confirm("Stop sending this company from this PC? You can link it again with a new code.")) return;
  try { await post("/forget", { workspace_id: id }); refresh(); } catch (err) { $("linkmsg").textContent = err.message; }
});
$("link").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("linkmsg").textContent = "Linking...";
  try {
    const v = await post("/link", { server: $("server").value, code: $("code").value });
    $("linkmsg").textContent = "Linked to " + v.workspace_name + ". Now tick its companies in Vahikosha.";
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
