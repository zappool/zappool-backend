use crate::common_db::{
    ensure_db_version, get_current_db_version_opt, set_current_db_version, table_exists,
};
use crate::dto_ws::Work;
use crate::username::split_full_username;

use rusqlite::{Connection, OptionalExtension, Row};
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH};

/// Versions:
/// - v1: original schema. Note: v1 has no VERSION table (versioning came with v2).
/// - v2: VERSION table introduced, no other schema change.
/// - v3: Add column WORK.USPool
pub static LATEST_DB_VERSION: u8 = 3;

/// Create a new DB (vfrom = 0), or update an existing one, from version vfrom to vto.
pub fn db_setup_from_to(conn: &Connection, vfrom: u8, vto: u8) -> Result<(), Box<dyn Error>> {
    if vfrom >= vto || vto > LATEST_DB_VERSION {
        return Err(format!(
            "Invalid DB update versions, v{vfrom} -> v{vto} (latest v{LATEST_DB_VERSION})"
        )
        .into());
    }
    println!("Updating workstat DB from v{vfrom} to v{vto}");

    if vfrom <= 0 && vto >= 1 {
        db_update_0_1(conn)?;
    }
    if vfrom <= 1 && vto >= 2 {
        db_update_1_2(conn)?;
    }
    if vfrom <= 2 && vto >= 3 {
        db_update_2_3(conn)?;
    }

    Ok(())
}

/// Create a new DB with the latest version
pub fn db_setup_latest(conn: &Connection) -> Result<(), Box<dyn Error>> {
    db_setup_from_to(conn, 0, LATEST_DB_VERSION)
}

// v1: the original schema (without VERSION table)
fn db_update_0_1(conn: &Connection) -> Result<(), Box<dyn Error>> {
    // Create table ORUser  (ORiginal User)
    conn.execute(
        "CREATE TABLE ORUSER \
            (Id INTEGER PRIMARY KEY AUTOINCREMENT, UNameO VARCHAR(100), UNameO_wrkr VARCHAR(100), UNameU_wrkr VARCHAR(100), TimeAdd INTEGER);",
        [],
    )?;

    // Create table USUser  (UpStream User)
    conn.execute(
        "CREATE TABLE USUSER \
            (Id INTEGER PRIMARY KEY AUTOINCREMENT, UNameU VARCHAR(100), TimeAdd INTEGER);",
        [],
    )?;

    // Create table WORK
    // UNameO -- original username (without worker name)
    // UNameO_wrkr - Optional worker in the original username
    // UNameU -- upstream username (without worker name)
    // UNameU_wrkr - Worker in the upstream username
    // TDiff - The target difficulty of the work request
    // TimeAdd - Time when package was added
    // TimeCalc - Time when payout was calculated
    // CalcPayout - The calculated estimated payout, sats
    conn.execute(
        "CREATE TABLE WORK (\
            Id INTEGER PRIMARY KEY AUTOINCREMENT,\
            UNameO INTEGER,\
            UNameU INTEGER,\
            TDiff INTEGER,\
            TimeAdd INTEGER,\
            TimeCalc INTEGER,\
            CalcPayout INTEGER,\
            FOREIGN KEY (UNameO) REFERENCES ORUSER(Id)\
            FOREIGN KEY (UNameU) REFERENCES USUSER(Id)\
        );",
        [],
    )?;
    conn.execute("CREATE INDEX WorkTimeAdd ON WORK (TimeAdd);", [])?;

    // Note: auto commit

    Ok(())
}

// v2: introduce the VERSION table, no other schema change
fn db_update_1_2(conn: &Connection) -> Result<(), Box<dyn Error>> {
    // A v1 DB has the WORK table, but no VERSION table
    if !table_exists(conn, "WORK")? {
        return Err("Invalid DB, expecting v1, but there is no WORK table".into());
    }
    if let Some(ver) = get_current_db_version_opt(conn)? {
        return Err(
            format!("Invalid DB version, expecting v1 (no VERSION table), actual v{ver}").into(),
        );
    }

    let _ = conn.execute("CREATE TABLE VERSION (Version INTEGER)", [])?;
    let _ = conn.execute("INSERT INTO VERSION (Version) VALUES (2)", [])?;

    // Note: auto commit

    Ok(())
}

// v3: Add WORK.USPool field
fn db_update_2_3(conn: &Connection) -> Result<(), Box<dyn Error>> {
    // All or nothing: rolled back if any step fails (on drop without commit)
    let tx = conn.unchecked_transaction()?;

    // From v2 on there is a VERSION table, check it
    let _ = ensure_db_version(&tx, 2)?;

    // Upstream Pool, u8. Valid values: 1: Ocean, etc.
    // Existing rows get the default 1 (Ocean), without rewriting the table
    let _ = tx.execute("ALTER TABLE WORK ADD USPool INTEGER NOT NULL DEFAULT 1", [])?;

    let _ = set_current_db_version(&tx, 3)?;

    tx.commit()?;

    Ok(())
}

// Get or insert original username, returns the row Id
fn get_or_insert_orig_user(
    conn: &Connection,
    uname_o: &str,
    uname_o_wrkr: &str,
    uname_u_wrkr: &str,
    time_add: f64,
) -> Result<i64, Box<dyn Error>> {
    let existing: Result<i64, _> = conn.query_row(
        "SELECT Id FROM ORUSER WHERE UNameO = ?1 AND UNameO_wrkr = ?2",
        [uname_o, uname_o_wrkr],
        |row| row.get(0),
    );
    if let Ok(id) = existing {
        return Ok(id);
    }

    conn.execute(
        "INSERT INTO ORUSER (UNameO, UNameO_wrkr, UNameU_wrkr, TimeAdd) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![uname_o, uname_o_wrkr, uname_u_wrkr, time_add],
    )?;

    let id: i64 = conn.query_row(
        "SELECT Id FROM ORUSER WHERE UNameO = ?1 AND UNameO_wrkr = ?2",
        [uname_o, uname_o_wrkr],
        |row| row.get(0),
    )?;
    Ok(id)
}

// Get or insert upstream username, returns the row Id
fn get_or_insert_us_user(
    conn: &Connection,
    uname_u: &str,
    time_add: f64,
) -> Result<i64, Box<dyn Error>> {
    let existing: Result<i64, _> = conn.query_row(
        "SELECT Id FROM USUSER WHERE UNameU = ?1",
        [uname_u],
        |row| row.get(0),
    );
    if let Ok(id) = existing {
        return Ok(id);
    }

    conn.execute(
        "INSERT INTO USUSER (UNameU, TimeAdd) VALUES (?1, ?2)",
        rusqlite::params![uname_u, time_add],
    )?;

    let id: i64 = conn.query_row(
        "SELECT Id FROM USUSER WHERE UNameU = ?1",
        [uname_u],
        |row| row.get(0),
    )?;
    Ok(id)
}

/// Insert a work item, returns the WORK row Id.
/// If w.db_id is 0, the Id is assigned by the DB (AUTOINCREMENT), otherwise w.db_id is used
/// (used when copying work items between DBs, keeping their Ids).
pub fn insert_work_raw(conn: &Connection, w: Work) -> Result<i64, Box<dyn Error>> {
    let user_orig_id = get_or_insert_orig_user(
        conn,
        &w.uname_o,
        &w.uname_o_wrkr,
        &w.uname_u_wrkr,
        w.time_add,
    )?;
    let user_us_id = get_or_insert_us_user(conn, &w.uname_u, w.time_add)?;

    let id: Option<u32> = if w.db_id == 0 { None } else { Some(w.db_id) };
    conn.execute(
        "INSERT INTO WORK (Id, UNameO, UNameU, TDiff, TimeAdd, TimeCalc, CalcPayout, USPool) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![id, user_orig_id, user_us_id, w.tdiff, w.time_add, w.time_calc, w.calc_payout, w.pool],
    )?;

    Ok(conn.last_insert_rowid())
}

/// Insert a work item with the current time, returns the WORK row Id
pub fn insert_work_fullname(
    conn: &Connection,
    uname_o: &str,
    uname_u: &str,
    tdiff: u32,
    pool: u8,
) -> Result<i64, Box<dyn Error>> {
    let time_add = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    insert_work_fullname_at(conn, uname_o, uname_u, tdiff, pool, time_add)
}

/// Insert a work item with the given time, returns the WORK row Id
pub fn insert_work_fullname_at(
    conn: &Connection,
    uname_o: &str,
    uname_u: &str,
    tdiff: u32,
    pool: u8,
    time_add: f64,
) -> Result<i64, Box<dyn Error>> {
    let (uname_o, uname_o_wrkr) = split_full_username(uname_o);
    let (uname_u, uname_u_wrkr) = split_full_username(uname_u);
    let w = Work {
        db_id: 0,
        uname_o,
        uname_o_wrkr,
        uname_u,
        uname_u_wrkr,
        tdiff,
        pool,
        time_add,
        time_calc: 0,
        calc_payout: 0,
    };

    insert_work_raw(conn, w)
}

/// The last used WORK Id (from sqlite_sequence), 0 if none yet.
/// Note: this can be larger than the max Id present (a new shard is seeded with the previous one's last Id).
pub fn get_last_work_id(conn: &Connection) -> Result<i64, Box<dyn Error>> {
    let seq: Option<i64> = conn
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'WORK'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(seq.unwrap_or(0))
}

/// Set the last used WORK Id (in sqlite_sequence), new Ids will continue after it.
/// Never decreases it.
pub fn set_last_work_id(conn: &Connection, last_id: i64) -> Result<(), Box<dyn Error>> {
    let cur = get_last_work_id(conn)?;
    if last_id <= cur {
        return Ok(());
    }
    let updated = conn.execute(
        "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'WORK'",
        [last_id],
    )?;
    if updated == 0 {
        conn.execute(
            "INSERT INTO sqlite_sequence (name, seq) VALUES ('WORK', ?1)",
            [last_id],
        )?;
    }
    Ok(())
}

/// The max TimeAdd of the work items, None if there are none
pub fn get_last_work_time(conn: &Connection) -> Result<Option<f64>, Box<dyn Error>> {
    let t: Option<f64> = conn.query_row("SELECT MAX(TimeAdd) FROM WORK", [], |row| row.get(0))?;
    Ok(t)
}

/// The schema version of a DB: from the VERSION table, or 1 if there is a WORK table but no
/// VERSION table (v1), or 0 for an empty DB.
pub fn get_db_version(conn: &Connection) -> Result<u8, Box<dyn Error>> {
    match get_current_db_version_opt(conn)? {
        Some(v) => Ok(v),
        None => Ok(if table_exists(conn, "WORK")? { 1 } else { 0 }),
    }
}

/// The common part of work queries, columns in the order expected by work_from_row
pub(crate) const WORK_SELECT_FROM: &str = "SELECT WORK.Id, ORUSER.UNameO, ORUSER.UNameO_wrkr, USUSER.UNameU, ORUSER.UNameU_wrkr, WORK.TDiff, WORK.USPool, WORK.TimeAdd, WORK.TimeCalc, WORK.CalcPayout \
        FROM WORK \
        LEFT OUTER JOIN ORUSER ON WORK.UNameO = ORUSER.Id \
        LEFT OUTER JOIN USUSER ON WORK.UNameU = USUSER.Id";

pub(crate) fn work_from_row(row: &Row) -> Result<Work, rusqlite::Error> {
    Ok(Work::new(
        row.get(0)?,
        row.get::<_, String>(1)?,
        row.get::<_, String>(2)?,
        row.get::<_, String>(3)?,
        row.get::<_, String>(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}

pub fn get_all_work_limit(conn: &Connection, limit: u32) -> Result<Vec<Work>, Box<dyn Error>> {
    let query_str = format!("{WORK_SELECT_FROM} ORDER BY WORK.TimeAdd DESC");

    let vector = if limit == 0 {
        let mut stmt = conn.prepare(&query_str)?;
        stmt.query_map([], |row| work_from_row(row))?
            .filter_map(|r| r.ok())
            .collect()
    } else {
        let query_with_limit = query_str.clone() + " LIMIT ?1;";
        let mut stmt = conn.prepare(&query_with_limit)?;
        stmt.query_map([limit], |row| work_from_row(row))?
            .filter_map(|r| r.ok())
            .collect()
    };
    Ok(vector)
}

/// - start_id: Start after this ID, exclusive
/// - start_time: Start at this time, inclusive
/// - limit: limit the number of entries returned (0=unlimited)
pub fn get_work_after_id(
    conn: &Connection,
    start_id: i32,
    start_time: u32,
    limit: u32,
) -> Result<Vec<Work>, Box<dyn Error>> {
    let query_str = format!(
        "{WORK_SELECT_FROM} WHERE WORK.Id > ?1 AND WORK.TimeAdd >= ?2 ORDER BY WORK.Id ASC"
    );

    let vector = if limit == 0 {
        let params = [start_id.to_string(), start_time.to_string()];
        let mut stmt = conn.prepare(&query_str)?;
        stmt.query_map(params, |row| work_from_row(row))?
            .filter_map(|r| r.ok())
            .collect()
    } else {
        let query_with_limit = query_str.clone() + " LIMIT ?3;";
        let params = [
            start_id.to_string(),
            start_time.to_string(),
            limit.to_string(),
        ];
        let mut stmt = conn.prepare(&query_with_limit)?;
        stmt.query_map(params, |row| work_from_row(row))?
            .filter_map(|r| r.ok())
            .collect()
    };
    Ok(vector)
}

pub fn get_work_count(conn: &Connection) -> Result<u32, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT COUNT(*) FROM WORK")?;
    let res = stmt.query_one([], |row| Ok(row.get::<_, u32>(0).unwrap_or(0)))?;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common_db::ensure_db_version;
    use rusqlite::Connection;

    fn create_test_db(conn: &Connection) -> Result<(), Box<dyn Error>> {
        // Create a test database with WORK table
        db_setup_latest(&conn)?;
        conn.execute("INSERT INTO ORUSER (Id, UNameO, UNameO_wrkr, UNameU_wrkr, TimeAdd) VALUES (11, 'uname_o_11', 'wrk_o_11', 'wrk_u_11', 100);", [])?;
        conn.execute(
            "INSERT INTO USUSER (Id, UNameU, TimeAdd) VALUES (12, 'uname_u_12', 100);",
            [],
        )?;
        for i in 0..5 {
            let time_add = 1_000_000 + i * 1_000;
            let pool: u8 = if i >= 4 { 2 } else { 1 };
            conn.execute("INSERT INTO WORK (UNameO, UNameU, TDiff, TimeAdd, TimeCalc, CalcPayout, USPool) VALUES (11, 12, 131072, ?1, 0, 0, ?2);", [time_add.to_string(), pool.to_string()])?;
        }
        Ok(())
    }

    /// Insert work items into a DB older than v3 (without the USPool column)
    fn insert_work_pre_v3(conn: &Connection, count: u32) -> Result<(), Box<dyn Error>> {
        conn.execute("INSERT INTO ORUSER (Id, UNameO, UNameO_wrkr, UNameU_wrkr, TimeAdd) VALUES (11, 'uname_o_11', 'wrk11', 'uname_u_11', 100);", [])?;
        conn.execute(
            "INSERT INTO USUSER (Id, UNameU, TimeAdd) VALUES (12, 'uname_u_12', 100);",
            [],
        )?;
        for i in 0..count {
            let time_add = 1_000_000 + i * 1_000;
            conn.execute("INSERT INTO WORK (UNameO, UNameU, TDiff, TimeAdd, TimeCalc, CalcPayout) VALUES (11, 12, 131072, ?1, 0, 0);", [time_add.to_string()])?;
        }
        Ok(())
    }

    #[test]
    fn test_pool_defaults_to_1() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_latest(&conn).unwrap();
        // Insert without the USPool column
        insert_work_pre_v3(&conn, 1).unwrap();

        let pool: u8 = conn
            .query_row("SELECT USPool FROM WORK", [], |row| row.get(0))
            .unwrap();
        assert_eq!(pool, 1);
    }

    #[test]
    fn test_update_2_3_rolls_back_on_failure() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 2).unwrap();
        // Make the version update fail, after the ALTER TABLE has succeeded
        conn.execute_batch(
            "CREATE TRIGGER VersionNoUpdate BEFORE UPDATE ON VERSION \
             BEGIN SELECT RAISE(ABORT, 'test: version update blocked'); END;",
        )
        .unwrap();

        assert!(db_setup_from_to(&conn, 2, 3).is_err());

        // Nothing changed: no USPool column, still v2
        let pool_cols: u32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('WORK') WHERE name = 'USPool'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pool_cols, 0);
        assert_eq!(get_current_db_version_opt(&conn).unwrap(), Some(2));
    }

    #[test]
    fn test_insert_sets_pool() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_latest(&conn).unwrap();
        insert_work_fullname(&conn, "user1.worker1", "upstream1.w1", 131072, 1).unwrap();

        let pool: u8 = conn
            .query_row("SELECT USPool FROM WORK", [], |row| row.get(0))
            .unwrap();
        assert_eq!(pool, 1);
    }

    #[test]
    fn test_get_work_count() {
        let conn = Connection::open_in_memory().unwrap();
        create_test_db(&conn).unwrap();

        let count = get_work_count(&conn).unwrap();
        assert_eq!(count, 5);
    }

    #[test]
    fn test_get_all_work_limit() {
        let conn = Connection::open_in_memory().unwrap();
        create_test_db(&conn).unwrap();

        let all = get_all_work_limit(&conn, 0).unwrap();
        assert_eq!(all.len(), 5);
        // check a work item fully
        assert_eq!(
            all[0],
            Work::new(
                5,
                "uname_o_11".to_string(),
                "wrk_o_11".to_string(),
                "uname_u_12".to_string(),
                "wrk_u_11".to_string(),
                131072,
                2,
                1004000.0,
                0,
                0,
            )
        );
        // check that time_added varies
        assert_eq!(all[0].time_add, 1004000.0);
        assert_eq!(all[4].time_add, 1000000.0);
        // check that pool varies
        assert_eq!(all[0].pool, 2);
        assert_eq!(all[4].pool, 1);

        let limited = get_all_work_limit(&conn, 2).unwrap();
        assert_eq!(limited.len(), 2);
    }

    #[test]
    fn test_get_work_after_id() {
        let conn = Connection::open_in_memory().unwrap();
        create_test_db(&conn).unwrap();

        {
            // all
            let count = get_work_after_id(&conn, 0, 1, 0).unwrap();
            assert_eq!(count.iter().len(), 5);
        }
        {
            // later ID
            let count = get_work_after_id(&conn, 2, 1, 0).unwrap();
            assert_eq!(count.iter().len(), 3);
        }
        {
            // later time
            let count = get_work_after_id(&conn, 0, 1_002_500, 0).unwrap();
            assert_eq!(count.iter().len(), 2);
        }
        {
            // limit
            let count = get_work_after_id(&conn, 0, 1, 2).unwrap();
            assert_eq!(count.iter().len(), 2);
        }
    }

    #[test]
    fn test_setup_latest_version() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_latest(&conn).unwrap();
        assert_eq!(
            get_current_db_version_opt(&conn).unwrap(),
            Some(LATEST_DB_VERSION)
        );
    }

    #[test]
    fn test_setup_v1_has_no_version_table() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 1).unwrap();
        assert!(table_exists(&conn, "WORK").unwrap());
        assert_eq!(get_current_db_version_opt(&conn).unwrap(), None);
    }

    #[test]
    fn test_update_1_2_keeps_data() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 1).unwrap();
        insert_work_pre_v3(&conn, 2).unwrap();

        db_setup_from_to(&conn, 1, 2).unwrap();

        assert_eq!(get_current_db_version_opt(&conn).unwrap(), Some(2));
        assert_eq!(get_work_count(&conn).unwrap(), 2);
    }

    #[test]
    fn test_update_1_2_fails_on_v2() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 2).unwrap();
        assert!(db_setup_from_to(&conn, 1, 2).is_err());
        assert_eq!(get_current_db_version_opt(&conn).unwrap(), Some(2));
    }

    #[test]
    fn test_update_2_3_keeps_data_sets_pool() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 2).unwrap();
        insert_work_pre_v3(&conn, 2).unwrap();

        db_setup_from_to(&conn, 2, 3).unwrap();

        assert_eq!(get_current_db_version_opt(&conn).unwrap(), Some(3));
        assert_eq!(get_work_count(&conn).unwrap(), 2);
        let cnt_pool_1: u32 = conn
            .query_row("SELECT COUNT(*) FROM WORK WHERE USPool = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(cnt_pool_1, 2);
    }

    #[test]
    fn test_update_2_3_fails_on_v1() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 1).unwrap();
        assert!(db_setup_from_to(&conn, 2, 3).is_err());
        assert_eq!(get_current_db_version_opt(&conn).unwrap(), None);
    }

    #[test]
    fn test_update_2_3_fails_on_v3() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 3).unwrap();
        assert!(db_setup_from_to(&conn, 2, 3).is_err());
        assert_eq!(get_current_db_version_opt(&conn).unwrap(), Some(3));
    }

    #[test]
    fn test_update_1_2_fails_on_empty_db() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(db_setup_from_to(&conn, 1, 2).is_err());
        assert!(!table_exists(&conn, "VERSION").unwrap());
    }

    #[test]
    fn test_setup_invalid_versions() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(db_setup_from_to(&conn, 2, 2).is_err());
        assert!(db_setup_from_to(&conn, 2, 1).is_err());
        assert!(db_setup_from_to(&conn, 0, LATEST_DB_VERSION + 1).is_err());
    }

    #[test]
    fn test_ensure_db_version() {
        let conn = Connection::open_in_memory().unwrap();
        db_setup_from_to(&conn, 0, 1).unwrap();
        // v1: no VERSION table
        assert!(ensure_db_version(&conn, LATEST_DB_VERSION).is_err());

        db_setup_from_to(&conn, 1, 2).unwrap();
        assert!(ensure_db_version(&conn, 2).is_ok());
        assert!(ensure_db_version(&conn, 3).is_err());
    }
}
