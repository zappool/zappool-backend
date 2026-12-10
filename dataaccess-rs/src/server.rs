use crate::{admin, status};

use common_rs::common::shorten_id;

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse},
    routing::get,
};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{net::SocketAddr, sync::Arc};
use tokio::sync::oneshot;

/// The dashboard page and its static files, built into the binary
const INDEX_HTML: &str = include_str!("../static/index.html");
const SCRIPT_JS: &str = include_str!("../static/script.js");
const STYLE_CSS: &str = include_str!("../static/style.css");

#[derive(Clone, Debug)]
struct AppState {
    /// The paycalc DB, opened read-only
    dbfile: String,
}

fn get_db_connection_ro(dbfile: &str) -> Result<Connection, rusqlite::Error> {
    Connection::open_with_flags(dbfile, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn now_utc() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32
}

/// Compute a response from the DB: 200 with the JSON of the result, or 500 with the error
fn json_response<T, F>(dbfile: &str, f: F) -> (StatusCode, Json<Value>)
where
    T: Serialize,
    F: FnOnce(&Connection) -> Result<T, Box<dyn Error>>,
{
    let res = get_db_connection_ro(dbfile)
        .map_err(|e| e.into())
        .and_then(|conn| f(&conn));
    match res {
        Ok(v) => (StatusCode::OK, Json(json!(v))),
        Err(e) => {
            println!("Error: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        }
    }
}

/// The dashboard page
async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

/// The dashboard page for a user; the page reads the user from the URL path
async fn user_page() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn script_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        SCRIPT_JS,
    )
}

async fn style_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLE_CSS,
    )
}

#[derive(Deserialize)]
struct UserParams {
    user: Option<String>,
}

#[derive(Deserialize)]
struct UsersParams {
    debug_fullnames: Option<String>,
}

async fn api_workstatus(
    State(state): State<Arc<AppState>>,
    Query(params): Query<UserParams>,
) -> (StatusCode, Json<Value>) {
    println!(
        "Received workstatus, user {}",
        params.user.as_deref().map(shorten_id).unwrap_or_default()
    );
    json_response(&state.dbfile, |conn| {
        status::get_workitem_stat(conn, params.user.as_deref(), now_utc())
    })
}

async fn api_users(
    State(state): State<Arc<AppState>>,
    Query(params): Query<UsersParams>,
) -> (StatusCode, Json<Value>) {
    let debug_fullnames: i64 = params
        .debug_fullnames
        .as_deref()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    println!("Received users");
    json_response(&state.dbfile, |conn| {
        status::get_users_stat(conn, debug_fullnames, now_utc())
    })
}

async fn api_payments(
    State(state): State<Arc<AppState>>,
    Query(params): Query<UserParams>,
) -> (StatusCode, Json<Value>) {
    json_response(&state.dbfile, |conn| {
        status::get_payments_stat(conn, params.user.as_deref(), now_utc())
    })
}

async fn api_blockstatus(State(state): State<Arc<AppState>>) -> (StatusCode, Json<Value>) {
    println!("Received blockstatus");
    json_response(&state.dbfile, |conn| {
        status::get_block_stat(conn, now_utc())
    })
}

async fn api_blocksrecent(State(state): State<Arc<AppState>>) -> (StatusCode, Json<Value>) {
    println!("Received blocksrecent");
    json_response(&state.dbfile, |conn| {
        status::get_blocks_recent(conn, now_utc())
    })
}

fn create_app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/user/:user", get(user_page))
        .route("/static/script.js", get(script_js))
        .route("/static/style.css", get(style_css))
        .route("/api/workstatus", get(api_workstatus))
        .route("/api/users", get(api_users))
        .route("/api/payments", get(api_payments))
        .route("/api/blockstatus", get(api_blockstatus))
        .route("/api/blocksrecent", get(api_blocksrecent))
        .merge(admin::routes())
        .with_state(state)
}

pub struct ServerHandle {
    pub addr: SocketAddr,
    #[cfg_attr(not(test), allow(dead_code))]
    shutdown_tx: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

impl ServerHandle {
    #[cfg(test)]
    pub async fn stop(self) {
        let _ = self.shutdown_tx.send(());
        let _ = self.task.await;
    }

    pub async fn wait(self) {
        let _ = self.task.await;
    }
}

pub async fn start_server(port: u16, dbfile: String) -> ServerHandle {
    let state = Arc::new(AppState { dbfile });
    let app = create_app(state);
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}"))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        println!("Starting axum serve...");
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                shutdown_rx.await.ok();
            })
            .await
            .unwrap();
        println!("axum serve done");
    });
    ServerHandle {
        addr,
        shutdown_tx,
        task,
    }
}
