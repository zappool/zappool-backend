//! The admin status page, served at `/admin/`: a DashSnap page that reads the `/api/...` endpoints
//! in the browser. Its files are in `static/admin/`, built into the binary.

use axum::{
    Router,
    http::header,
    response::{Html, IntoResponse, Redirect},
    routing::get,
};

const INDEX_HTML: &str = include_str!("../static/admin/index.html");
const CONFIG_JSON: &str = include_str!("../static/admin/config.json");
const DASHSNAP_JS: &str = include_str!("../static/admin/dashsnap.iife.js");

/// The page refers to its files relative to `/admin/`, so `/admin` is redirected there
async fn redirect_to_index() -> Redirect {
    Redirect::permanent("/admin/")
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn config_json() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/json")], CONFIG_JSON)
}

async fn dashsnap_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        DASHSNAP_JS,
    )
}

/// The routes of the admin page, under `/admin`
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/admin", get(redirect_to_index))
        .route("/admin/", get(index))
        .route("/admin/config.json", get(config_json))
        .route("/admin/dashsnap.iife.js", get(dashsnap_js))
}
