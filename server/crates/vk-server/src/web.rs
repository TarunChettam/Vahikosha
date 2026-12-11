//! The web app, served by the online server next to the API.
//!
//! Files come from the built web app folder (`web-app/dist`). Any path that is not a file gets
//! `index.html`, so links into the app work. Every answer carries strict browser security
//! headers: only this site's own scripts run, the app cannot be framed by another site, and
//! API answers are never cached.

use std::path::Path;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use tower_http::services::{ServeDir, ServeFile};

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; \
form-action 'self'; frame-ancestors 'none'";

async fn headers(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    let set = |h: &mut axum::http::HeaderMap, k: header::HeaderName, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    // A route that set its own policy (a PDF attachment: sandbox) or caching keeps it.
    h.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(CSP));
    set(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(h, header::X_FRAME_OPTIONS, "DENY");
    set(h, header::REFERRER_POLICY, "no-referrer");
    set(
        h,
        header::HeaderName::from_static("permissions-policy"),
        "camera=(), microphone=(), geolocation=(), payment=()",
    );
    set(
        h,
        header::HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    );
    let cache = if path.starts_with("/api/") {
        "no-store"
    } else if path.starts_with("/assets/") {
        // Built files carry a content hash in their name.
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static(cache));
    resp
}

/// The API plus the web app from `web_dir`.
pub fn with_web(api: Router, web_dir: &Path) -> Router {
    let files = ServeDir::new(web_dir).fallback(ServeFile::new(web_dir.join("index.html")));
    api.fallback_service(files)
        .layer(middleware::from_fn(headers))
}

/// The API alone, with the same headers (when the web app is served elsewhere).
pub fn api_only(api: Router) -> Router {
    api.layer(middleware::from_fn(headers))
}
