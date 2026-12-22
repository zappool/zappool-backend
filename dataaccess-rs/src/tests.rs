use crate::server::{ServerHandle, start_server};
use crate::status::*;
use common_rs::db_pc;
use common_rs::dto_pc::{Block, PayRequest, Payment, Work};
use common_rs::pools::POOL_OCEAN;

use axum::http::StatusCode;
use rusqlite::{Connection, Transaction};
use serde_json::Value;
use serial_test::serial;
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

const PORT: u16 = 15007;
const USER1: &str = "npub1user1aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const USER2: &str = "npub1user2bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const DAY: u32 = 86400;

fn insert_work(
    tx: &Transaction,
    uname_o: &str,
    device: &str,
    tdiff: u32,
    time_add: f64,
) -> Result<(), Box<dyn Error>> {
    let w = Work::new(
        0,
        uname_o.to_string(),
        "".to_string(),
        "upstream".to_string(),
        device.to_string(),
        0,
        0,
        0,
        0,
        tdiff,
        POOL_OCEAN,
        time_add,
        0,
        0,
        0,
        0,
        0,
    );
    let _ = db_pc::insert_work_struct_nocommit(tx, w)?;
    Ok(())
}

fn insert_payment(
    tx: &Transaction,
    miner_id: u32,
    req_amnt_msat: u64,
    status: u8,
    status_time: u32,
) -> Result<(), Box<dyn Error>> {
    let pr = PayRequest::new(
        -1,
        miner_id,
        req_amnt_msat,
        "NOLN".to_string(),
        "npub1recipient000000000000000000xyz".to_string(),
        status_time,
    );
    let req_id = db_pc::payreq_insert_nocommit(tx, &pr)? as i32;
    let paid = if status == 2 { req_amnt_msat } else { 0 };
    let p = Payment::new(
        -1,
        req_id,
        status_time,
        status,
        status_time,
        0,
        if status == 2 {
            "".into()
        } else {
            "some error".into()
        },
        0,
        0,
        "".to_string(),
        "".to_string(),
        paid,
        if status == 2 { 1000 } else { 0 },
        status_time,
        "".to_string(),
    );
    let _ = db_pc::payment_update_or_insert_nocommit(tx, &p)?;
    Ok(())
}

/// A paycalc DB with work items, payments and blocks, relative to `now`:
/// - work: USER1: 100 at now-100 (device d1), 200 at now-2h (device d2), 50 at now-30d (old);
///   USER2: 1000 at now-2d (device d3)
/// - payments: USER1: 1500 msat OK at now-1h, 2000 msat FAILED at now-2h, 9000 msat OK at now-10d (old);
///   USER2: 2500 msat OK at now-1d
/// - blocks: at now-1d and now-2d (in the last 7 days), and at now-30d (old)
fn create_test_db(conn: &mut Connection, now: u32) -> Result<(), Box<dyn Error>> {
    db_pc::db_setup_latest(conn)?;
    let tx = conn.transaction()?;
    let now_f = now as f64;
    insert_work(&tx, USER1, "d1", 100, now_f - 100.0)?;
    insert_work(&tx, USER1, "d2", 200, now_f - 7200.0)?;
    insert_work(&tx, USER1, "d1", 50, now_f - 30.0 * DAY as f64)?;
    insert_work(&tx, USER2, "d3", 1000, now_f - 2.0 * DAY as f64)?;

    let user1 = db_pc::userlookup_get_id(&tx, USER1)?.unwrap();
    let user2 = db_pc::userlookup_get_id(&tx, USER2)?.unwrap();
    insert_payment(&tx, user1, 1500, 2, now - 3600)?;
    insert_payment(&tx, user1, 2000, 4, now - 7200)?;
    insert_payment(&tx, user1, 9000, 2, now - 10 * DAY)?;
    insert_payment(&tx, user2, 2500, 2, now - DAY)?;

    for (time, hash, earned, diff) in [
        (now - 30 * DAY, "hash_old", 1000, 8_000_000_000_000),
        (now - 2 * DAY, "hash_2d", 300, 16_000_000_000_000),
        (now - DAY, "hash_1d", 200, 8_000_000_000_000),
    ] {
        let b = Block::new(time, hash.to_string(), earned, 10, diff, POOL_OCEAN);
        db_pc::block_insert(&tx, &b, now)?;
    }
    tx.commit()?;
    Ok(())
}

fn test_db(now: u32) -> Connection {
    let mut conn = Connection::open_in_memory().unwrap();
    create_test_db(&mut conn, now).unwrap();
    conn
}

const NOW: u32 = 1_800_000_000;

#[test]
fn test_workitem_stat_all() {
    let conn = test_db(NOW);
    let s = get_workitem_stat(&conn, None, NOW).unwrap();
    assert_eq!(s.count_5min, 1);
    assert_eq!(s.count_1hr, 1);
    assert_eq!(s.count_3hr, 2);
    assert_eq!(s.count_1day, 2);
    assert_eq!(s.count_7day, 3);
    assert_eq!(s.hashrate_5min, total_diff_to_hashrate(100.0, 300));
    assert_eq!(s.hashrate_7day, total_diff_to_hashrate(1300.0, 7 * DAY));
    assert_eq!(s.user_count_7d, 2);
    assert_eq!(s.user_device_7d, 3);
    assert_eq!(s.recent_time, NOW - 100);
    assert_eq!(s.recent_age, 100);
    assert_eq!(s.now, NOW);
}

#[test]
fn test_workitem_stat_user() {
    let conn = test_db(NOW);
    let s = get_workitem_stat(&conn, Some(USER2), NOW).unwrap();
    assert_eq!(s.count_1day, 0);
    assert_eq!(s.count_7day, 1);
    assert_eq!(s.hashrate_7day, total_diff_to_hashrate(1000.0, 7 * DAY));
    assert_eq!(s.user_device_7d, 1);
    // the user count is always for all users
    assert_eq!(s.user_count_7d, 2);
    assert_eq!(s.recent_age, 2 * DAY as i64);

    // An unknown user gets the general stats
    let s_unknown = get_workitem_stat(&conn, Some("unknown"), NOW).unwrap();
    assert_eq!(s_unknown, get_workitem_stat(&conn, None, NOW).unwrap());
}

#[test]
fn test_workitem_stat_empty_db() {
    let conn = Connection::open_in_memory().unwrap();
    db_pc::db_setup_latest(&conn).unwrap();
    let s = get_workitem_stat(&conn, None, NOW).unwrap();
    assert_eq!(s.count_7day, 0);
    assert_eq!(s.hashrate_7day, 0.0);
    assert_eq!(s.recent_time, 0);
    assert_eq!(s.recent_age, 0);
}

#[test]
fn test_users_stat() {
    let conn = test_db(NOW);
    let users = get_users_stat(&conn, 0, NOW).unwrap();
    assert_eq!(
        users,
        vec![
            (
                Some("npub1us..bb".to_string()),
                total_diff_to_hashrate(1000.0, 7 * DAY)
            ),
            (
                Some("npub1us..aa".to_string()),
                total_diff_to_hashrate(300.0, 7 * DAY)
            ),
        ]
    );
    // full names, for debugging
    let users_full = get_users_stat(&conn, 2, NOW).unwrap();
    assert_eq!(users_full[0].0.as_deref(), Some(USER2));
}

#[test]
fn test_payments_stat_all() {
    let conn = test_db(NOW);
    let p = get_payments_stat(&conn, None, NOW).unwrap();
    // all-time successful: 1500 + 9000 + 2500 msat
    assert_eq!(p.total_paid, 13);
    assert_eq!(p.total_paid_fee, 3);
    // last 3 days, newest first
    let statuses: Vec<(u64, &str)> = p
        .recent
        .iter()
        .map(|r| (r.amount, r.status.as_str()))
        .collect();
    // 2500 msat -> 2 sat, 2000 -> 2, 1500 -> 2 (ties to even)
    assert_eq!(statuses, vec![(2, "OK"), (2, "FAILED"), (2, "OK")]);
    let ages: Vec<f64> = p.recent.iter().map(|r| r.age_hr).collect();
    assert_eq!(ages, vec![1.0, 2.0, 24.0]);
    assert_eq!(p.recent[1].error, "some error");
    assert_eq!(p.recent[0].pri_id, "npub1re..yz");
}

#[test]
fn test_payments_stat_user() {
    let conn = test_db(NOW);
    let p = get_payments_stat(&conn, Some(USER1), NOW).unwrap();
    // 1500 + 9000 msat -> 10.5 sat -> 10 (ties to even)
    assert_eq!(p.total_paid, 10);
    assert_eq!(p.recent.len(), 2);
    // newest first
    assert_eq!(p.recent[0].status, "OK");
    assert_eq!(p.recent[1].status, "FAILED");
}

#[test]
fn test_payments_stat_user_without_successful_payment() {
    let mut conn = test_db(NOW);
    let tx = conn.transaction().unwrap();
    insert_work(&tx, "npub1user3", "d9", 10, NOW as f64 - 10.0).unwrap();
    let user3 = db_pc::userlookup_get_id(&tx, "npub1user3")
        .unwrap()
        .unwrap();
    insert_payment(&tx, user3, 3000, 4, NOW - 60).unwrap();
    tx.commit().unwrap();

    let p = get_payments_stat(&conn, Some("npub1user3"), NOW).unwrap();
    assert_eq!(p.total_paid, 0);
    assert_eq!(p.total_paid_fee, 0);
    assert_eq!(p.recent.len(), 1);
}

#[test]
fn test_block_stat() {
    let conn = test_db(NOW);
    let b = get_block_stat(&conn, NOW).unwrap();
    assert_eq!(b.earned_total, 1500);
    assert_eq!(b.count_7d, 2);
    assert_eq!(b.earned_7d, 500);
    assert_eq!(b.recent_time, NOW - DAY);
    assert_eq!(b.recent_age, DAY as i64);
    assert_eq!(b.recent_hash, "hash_1d");
    assert_eq!(b.recent_earned, 200);
    assert_eq!(b.recent_diff, 8_000_000_000_000);
    // 8 blocks contribute to each work item
    assert_eq!(b.total_diff_7d, 3_000_000_000_000.0);
    let hashrate = total_diff_to_hashrate(3_000_000_000_000.0, 7 * DAY);
    assert!((b.hash_value_7d - 500.0 / hashrate / 7.0).abs() < 0.0006);
}

#[test]
fn test_block_stat_empty_db() {
    let conn = Connection::open_in_memory().unwrap();
    db_pc::db_setup_latest(&conn).unwrap();
    let b = get_block_stat(&conn, NOW).unwrap();
    assert_eq!(b.count_7d, 0);
    assert_eq!(b.recent_hash, "?");
    assert_eq!(b.hash_value_7d, 0.0);
    assert_eq!(b.earned_total, 0);
}

#[test]
fn test_blocks_recent() {
    let conn = test_db(NOW);
    let b = get_blocks_recent(&conn, NOW).unwrap();
    assert_eq!(b.count, 2);
    assert_eq!(b.b[0].block_hash, "hash_2d");
    assert_eq!(b.b[1].block_hash, "hash_1d");
    assert_eq!(b.b[1].difficulty, 8_000_000_000_000);
    assert_eq!(b.b[1].pool_fee, 10);
}

// Server tests

fn now_utc() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as u32
}

async fn make_test_server() -> (NamedTempFile, ServerHandle) {
    let tmpfile = NamedTempFile::new().unwrap();
    let path = tmpfile.path().to_str().unwrap().to_string();
    let mut conn = Connection::open(&path).unwrap();
    create_test_db(&mut conn, now_utc()).unwrap();
    drop(conn);
    let server_handle = start_server(PORT, path).await;
    (tmpfile, server_handle)
}

async fn get(path: &str) -> reqwest::Response {
    reqwest::get(format!("http://localhost:{PORT}{path}"))
        .await
        .unwrap()
}

#[tokio::test]
#[serial]
async fn test_pages() {
    let (_tmp, server_handle) = make_test_server().await;
    for path in ["/", "/user/npub1abc"] {
        let response = get(path).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.text().await.unwrap().contains("ZapPool Dashboard"));
    }
    let response = get("/static/script.js").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    let response = get("/static/style.css").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/css")
    );
    assert_eq!(
        get("/static/other.js").await.status(),
        StatusCode::NOT_FOUND
    );
    server_handle.stop().await;
}

#[tokio::test]
#[serial]
async fn test_admin_page() {
    let (_tmp, server_handle) = make_test_server().await;
    // `/admin` redirects to `/admin/` (reqwest follows it)
    for path in ["/admin", "/admin/"] {
        let response = get(path).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.url().path(), "/admin/");
        assert!(response.text().await.unwrap().contains("ZapPool admin"));
    }
    let response = get("/admin/config.json").await;
    assert_eq!(response.status(), StatusCode::OK);
    let config: Value = response.json().await.unwrap();
    // Every source is an API endpoint of this server
    for m in config["measurements"].as_array().unwrap() {
        let source = m["source"].as_str().unwrap();
        assert!(source.starts_with("/api/"), "{source}");
        assert_eq!(get(source).await.status(), StatusCode::OK);
    }
    let response = get("/admin/dashsnap.iife.js").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    assert_eq!(get("/admin/other.js").await.status(), StatusCode::NOT_FOUND);
    server_handle.stop().await;
}

#[tokio::test]
#[serial]
async fn test_api() {
    let (_tmp, server_handle) = make_test_server().await;

    let ws: Value = get("/api/workstatus").await.json().await.unwrap();
    assert_eq!(ws["count_7day"], 3);
    assert_eq!(ws["user_count_7d"], 2);
    let ws_user: Value = get(&format!("/api/workstatus?user={USER2}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(ws_user["count_7day"], 1);

    let users: Value = get("/api/users").await.json().await.unwrap();
    assert_eq!(users[0][0], "npub1us..bb");
    let users_full: Value = get("/api/users?debug_fullnames=2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(users_full[0][0], USER2);
    // non-numeric: as 0
    let users_bad: Value = get("/api/users?debug_fullnames=x")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(users_bad[0][0], "npub1us..bb");

    let pay: Value = get("/api/payments").await.json().await.unwrap();
    assert_eq!(pay["total_paid"], 13);
    assert_eq!(pay["recent"].as_array().unwrap().len(), 3);
    let pay_user: Value = get(&format!("/api/payments?user={USER1}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(pay_user["recent"].as_array().unwrap().len(), 2);

    let bs: Value = get("/api/blockstatus").await.json().await.unwrap();
    assert_eq!(bs["count_7d"], 2);
    assert_eq!(bs["earned_total"], 1500);

    let br: Value = get("/api/blocksrecent").await.json().await.unwrap();
    assert_eq!(br["count"], 2);

    server_handle.stop().await;
}

#[tokio::test]
#[serial]
async fn test_api_db_error() {
    // DB file does not exist: 500 with error message
    let server_handle = start_server(PORT, "/nonexistent/paycalc.db".to_string()).await;
    let response = get("/api/workstatus").await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body: Value = response.json().await.unwrap();
    assert!(body["error"].is_string());
    server_handle.stop().await;
}
