use crate::server::{DEFAULT_POOL, ServerHandle, start_server};
use common_rs::db_ws_shards::{ShardWriter, WorkShards};

use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::{Value, json};
use serial_test::serial;
use std::collections::HashMap;
use tempfile::TempDir;

const PORT: u16 = 5004;
const TEST_SECRET: &str = "test_secret_xyz";

async fn make_test_state() -> (TempDir, ServerHandle) {
    let tmpdir = TempDir::new().unwrap();
    let writer = ShardWriter::open(WorkShards::new(tmpdir.path())).unwrap();
    let server_handle = start_server(PORT, writer, TEST_SECRET.into()).await;
    (tmpdir, server_handle)
}

#[tokio::test]
#[serial]
async fn test_ping() {
    let (_tmp, server_handle) = make_test_state().await;
    let response = reqwest::get(format!("http://localhost:{}/api/ping", PORT))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let parsed = response.json::<HashMap<String, String>>().await.unwrap();
    assert_eq!(parsed["pong"], "ok");
    server_handle.stop().await;
}

#[tokio::test]
#[serial]
async fn test_work_count_empty() {
    let (_tmp, server_handle) = make_test_state().await;
    let response = reqwest::get(format!("http://localhost:{}/api/work-count", PORT))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let parsed = response.json::<HashMap<String, Value>>().await.unwrap();
    assert_eq!(parsed["work_count"], Value::Number(0.into()));
    server_handle.stop().await;
}

#[tokio::test]
#[serial]
async fn test_work_insert() {
    let (_tmp, server_handle) = make_test_state().await;
    let payload = json!({
        "uname_o": "user1.worker1",
        "uname_u": "upstream.worker2",
        "tdiff": 131072,
        "sec": TEST_SECRET,
    });
    let response = reqwest::Client::new()
        .post(format!("http://localhost:{}/api/work-insert", PORT))
        .header("Content-Type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let parsed = response.json::<HashMap<String, String>>().await.unwrap();
    assert!(parsed["message"].contains("uccess"));
    server_handle.stop().await;
}

#[tokio::test]
#[serial]
async fn test_work_count_after_insert() {
    let (_tmp, server_handle) = make_test_state().await;
    {
        let response = reqwest::get(format!("http://localhost:{}/api/work-count", PORT))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let parsed = response.json::<HashMap<String, Value>>().await.unwrap();
        assert_eq!(parsed["work_count"], Value::Number(0.into()));
    }
    {
        let payload = json!({
            "uname_o": "user1.worker1",
            "uname_u": "upstream.worker2",
            "tdiff": 131072,
            "sec": TEST_SECRET,
            "pool": 1,
        });
        let response = reqwest::Client::new()
            .post(format!("http://localhost:{}/api/work-insert", PORT))
            .header("Content-Type", "application/json")
            .body(payload.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let parsed = response.json::<HashMap<String, String>>().await.unwrap();
        assert!(parsed["message"].contains("uccess"));
    }
    {
        let response = reqwest::get(format!("http://localhost:{}/api/work-count", PORT))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let parsed = response.json::<HashMap<String, Value>>().await.unwrap();
        assert_eq!(parsed["work_count"], Value::Number(1.into()));
    }
    server_handle.stop().await;
}

async fn post_work_with_pool(pool: Option<Value>) -> (StatusCode, HashMap<String, String>) {
    let mut payload = json!({
        "uname_o": "user1.worker1",
        "uname_u": "upstream.worker2",
        "tdiff": 131072,
        "sec": TEST_SECRET,
    });
    if let Some(p) = pool {
        payload["pool"] = p;
    }
    let response = reqwest::Client::new()
        .post(format!("http://localhost:{}/api/work-insert", PORT))
        .header("Content-Type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status();
    (
        status,
        response.json::<HashMap<String, String>>().await.unwrap(),
    )
}

#[tokio::test]
#[serial]
async fn test_work_insert_pool() {
    let (tmp, server_handle) = make_test_state().await;

    // Accepted: no pool (default), valid pool as number, valid pool as string
    for pool in [None, Some(json!(1)), Some(json!("1"))] {
        let (status, _) = post_work_with_pool(pool).await;
        assert_eq!(status, StatusCode::CREATED);
    }

    // Rejected
    let (status, parsed) = post_work_with_pool(Some(json!(2))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(parsed["error"], "Unknown pool 2");
    let (status, parsed) = post_work_with_pool(Some(json!(300))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(parsed["error"], "Pool must be a byte");
    let (status, parsed) = post_work_with_pool(Some(json!("x"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(parsed["error"], "Pool must be an integer");

    // The pool is returned by get-work-after-id
    let response = reqwest::get(format!(
        "http://localhost:{}/api/get-work-after-id?start_id=-1&start_time=1",
        PORT
    ))
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let work_list = response.json::<Vec<Value>>().await.unwrap();
    assert_eq!(work_list.len(), 3);
    for w in &work_list {
        assert_eq!(w["pool"], json!(DEFAULT_POOL));
    }

    server_handle.stop().await;

    // Only the 3 accepted items are in the DB (one shard), all with the default pool
    let shards = WorkShards::new(tmp.path());
    let shard_list = shards.list_shards().unwrap();
    assert_eq!(shard_list.len(), 1);
    let conn = Connection::open(shards.shard_path(shard_list[0])).unwrap();
    let pools: Vec<u8> = conn
        .prepare("SELECT USPool FROM WORK ORDER BY Id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(pools, vec![DEFAULT_POOL; 3]);
}
