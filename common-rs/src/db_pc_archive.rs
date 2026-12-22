//! Archiving of old work items of the paycalc DB, to keep its size limited.
//!
//! The work items (WORK) are grouped into periods of `ARCHIVE_PERIOD_SECS` (by TimeAdd,
//! aligned to multiples of the period, like the workstat shards). A period is archived when:
//! - it ended at least `ARCHIVE_RETENTION_SECS` ago (the dashboard looks back at most 7 days),
//! - all its work items are closed (they got commitments from all BLOCKS_WINDOW blocks,
//!   so they will not change any more), and
//! - it has not been archived yet.
//!
//! Archiving a period:
//! 1. Its work items are copied into a separate DB, `paycalc_work_<period_start>.db` in the DB
//!    dir, with the user names they reference (self-contained). It is written under a temporary
//!    name, verified, then renamed. It is not modified afterwards, and not read in normal
//!    operation (kept for audit or recalculation).
//! 2. In one transaction of the paycalc DB: the per-user and per-pool totals of the period are
//!    added to WORK_SUMMARY, the period is recorded in WORK_ARCHIVE, and its work items are
//!    deleted from WORK. The all-time totals are checked to be unchanged, otherwise it is
//!    rolled back.
//!
//! If interrupted between the two steps, the next attempt verifies the existing archive file
//! against the work items, and continues with step 2.
//! Work totals (db_pc::work_get_total_committed etc.) include WORK_SUMMARY.

use crate::db_pc::{BLOCKS_WINDOW, LATEST_DB_VERSION};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::error::Error;
use std::fs;
use std::path::Path;

/// The time period covered by one archive, in seconds (~11.6 days)
pub const ARCHIVE_PERIOD_SECS: u64 = 1_000_000;
/// Work items are kept (not archived) for at least this long, in seconds
pub const ARCHIVE_RETENTION_SECS: u64 = 30 * 86400;

const ARCHIVE_PREFIX: &str = "paycalc_work_";
const ARCHIVE_SUFFIX: &str = ".db";
/// Prefix of an archive file under construction
const ARCHIVE_TMP_PREFIX: &str = "_new_";
/// The schema name of the archive DB, when attached
const ARCH: &str = "arch";

/// The start of the archive period containing the given time
pub fn archive_period_start(time: f64) -> u64 {
    let t = if time > 0.0 { time.floor() as u64 } else { 0 };
    t - t % ARCHIVE_PERIOD_SECS
}

/// The file name of the archive of the period with the given start
pub fn archive_file_name(start: u64) -> String {
    format!("{ARCHIVE_PREFIX}{start}{ARCHIVE_SUFFIX}")
}

/// Totals of a set of work items
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkTotals {
    pub cnt: u64,
    pub sum_tdiff: u64,
    pub sum_committed: u64,
    pub sum_estimate: u64,
    pub min_id: i64,
    pub max_id: i64,
}

/// Totals of the work items of a period, in the WORK table of the given schema ("main" or ARCH)
fn period_totals(
    conn: &Connection,
    schema: &str,
    start: u64,
    end: u64,
) -> Result<WorkTotals, Box<dyn Error>> {
    let totals = conn.query_row(
        &format!(
            "SELECT COUNT(*), IFNULL(SUM(TDiff), 0), IFNULL(SUM(Committed), 0), \
                IFNULL(SUM(Estimate), 0), IFNULL(MIN(Id), 0), IFNULL(MAX(Id), 0) \
                FROM {schema}.WORK WHERE TimeAdd >= ?1 AND TimeAdd < ?2"
        ),
        (start, end),
        |row| {
            Ok(WorkTotals {
                cnt: row.get(0)?,
                sum_tdiff: row.get(1)?,
                sum_committed: row.get(2)?,
                sum_estimate: row.get(3)?,
                min_id: row.get(4)?,
                max_id: row.get(5)?,
            })
        },
    )?;
    Ok(totals)
}

/// All-time totals: count, diff, committed, estimate, of the live and the archived work items
fn all_totals(conn: &Connection) -> Result<(u64, u64, u64, u64), Box<dyn Error>> {
    let totals = conn.query_row(
        "SELECT \
            (SELECT COUNT(*) FROM WORK) + (SELECT IFNULL(SUM(Cnt), 0) FROM WORK_SUMMARY), \
            (SELECT IFNULL(SUM(TDiff), 0) FROM WORK) + (SELECT IFNULL(SUM(SumTDiff), 0) FROM WORK_SUMMARY), \
            (SELECT IFNULL(SUM(Committed), 0) FROM WORK) + (SELECT IFNULL(SUM(SumCommitted), 0) FROM WORK_SUMMARY), \
            (SELECT IFNULL(SUM(Estimate), 0) FROM WORK) + (SELECT IFNULL(SUM(SumEstimate), 0) FROM WORK_SUMMARY)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    Ok(totals)
}

/// Number of open work items (not yet closed) in a period
fn period_open_count(conn: &Connection, start: u64, end: u64) -> Result<u64, Box<dyn Error>> {
    let cnt = conn.query_row(
        "SELECT COUNT(*) FROM WORK WHERE TimeAdd >= ?1 AND TimeAdd < ?2 AND CommitBlocks < ?3",
        (start, end, BLOCKS_WINDOW),
        |row| row.get(0),
    )?;
    Ok(cnt)
}

fn is_period_archived(conn: &Connection, start: u64) -> Result<bool, Box<dyn Error>> {
    let found: Option<u64> = conn
        .query_row(
            "SELECT PeriodStart FROM WORK_ARCHIVE WHERE PeriodStart = ?1",
            [start],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Find the oldest period that can be archived: it ended at least `retention_secs` before
/// `now`, all its work items are closed, and it is not archived yet. None if there is none.
/// A period that is already archived, but has (new) work items, is reported and skipped.
pub fn find_archivable_period(
    conn: &Connection,
    now: u64,
    retention_secs: u64,
) -> Result<Option<u64>, Box<dyn Error>> {
    // Periods starting before this one ended at least retention_secs ago
    let cutoff = archive_period_start(now.saturating_sub(retention_secs) as f64);
    let mut stmt = conn.prepare(
        "SELECT CAST(TimeAdd / ?1 AS INTEGER) * ?1 AS PStart, SUM(CommitBlocks < ?2) \
            FROM WORK WHERE TimeAdd < ?3 \
            GROUP BY PStart ORDER BY PStart",
    )?;
    let periods = stmt
        .query_map((ARCHIVE_PERIOD_SECS, BLOCKS_WINDOW, cutoff), |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (start, open_cnt) in periods {
        if open_cnt > 0 {
            continue;
        }
        if is_period_archived(conn, start)? {
            println!(
                "WARNING: Period {start} is archived already, but has work items; not archiving them"
            );
            continue;
        }
        return Ok(Some(start));
    }
    Ok(None)
}

/// Write the archive file of a period (under a temporary name, then renamed).
/// The work items are expected to have the given totals.
fn write_archive_file(
    conn: &mut Connection,
    dir: &Path,
    start: u64,
    expected: &WorkTotals,
    now: u64,
) -> Result<(), Box<dyn Error>> {
    let end = start + ARCHIVE_PERIOD_SECS;
    let path = dir.join(archive_file_name(start));
    let tmp_path = dir.join(ARCHIVE_TMP_PREFIX.to_string() + &archive_file_name(start));
    if fs::exists(&tmp_path)? {
        fs::remove_file(&tmp_path)?;
    }
    let tmp_path_str = tmp_path
        .to_str()
        .ok_or("Archive path is not valid UTF-8")?
        .to_string();

    conn.execute(&format!("ATTACH DATABASE ?1 AS {ARCH}"), [&tmp_path_str])?;
    let res = (|| -> Result<(), Box<dyn Error>> {
        let tx = conn.transaction()?;
        tx.execute_batch(&format!(
            "CREATE TABLE {ARCH}.WORK ( \
                Id INTEGER PRIMARY KEY, \
                UNameO INTEGER, \
                UNameOWrkr INTEGER, \
                UNameU INTEGER, \
                UNameUWrkr INTEGER, \
                TDiff INTEGER, \
                USPool INTEGER NOT NULL, \
                TimeAdd INTEGER, \
                Committed INTEGER, \
                CommitBlocks INTEGER, \
                CommitFirstTime INTEGER, \
                CommitNextTime INTEGER, \
                Estimate INTEGER); \
            CREATE TABLE {ARCH}.USERLOOKUP ( \
                Id INTEGER PRIMARY KEY, \
                String VARCHAR(100), \
                Type INTEGER, \
                TimeAdd INTEGER); \
            CREATE TABLE {ARCH}.ARCHIVE_INFO ( \
                PeriodStart INTEGER, \
                PeriodEnd INTEGER, \
                PaycalcDbVersion INTEGER, \
                TimeArchived INTEGER, \
                Cnt INTEGER, \
                SumTDiff INTEGER, \
                SumCommitted INTEGER, \
                SumEstimate INTEGER, \
                MinId INTEGER, \
                MaxId INTEGER);"
        ))?;
        tx.execute(
            &format!(
                "INSERT INTO {ARCH}.WORK \
                    (Id, UNameO, UNameOWrkr, UNameU, UNameUWrkr, TDiff, USPool, TimeAdd, \
                    Committed, CommitBlocks, CommitFirstTime, CommitNextTime, Estimate) \
                SELECT Id, UNameO, UNameOWrkr, UNameU, UNameUWrkr, TDiff, USPool, TimeAdd, \
                    Committed, CommitBlocks, CommitFirstTime, CommitNextTime, Estimate \
                FROM main.WORK WHERE TimeAdd >= ?1 AND TimeAdd < ?2 ORDER BY Id"
            ),
            (start, end),
        )?;
        tx.execute(
            &format!(
                "INSERT INTO {ARCH}.USERLOOKUP (Id, String, Type, TimeAdd) \
                SELECT Id, String, Type, TimeAdd FROM main.USERLOOKUP WHERE Id IN ( \
                    SELECT UNameO FROM {ARCH}.WORK UNION SELECT UNameOWrkr FROM {ARCH}.WORK \
                    UNION SELECT UNameU FROM {ARCH}.WORK UNION SELECT UNameUWrkr FROM {ARCH}.WORK)"
            ),
            [],
        )?;
        tx.execute(
            &format!(
                "INSERT INTO {ARCH}.ARCHIVE_INFO (PeriodStart, PeriodEnd, PaycalcDbVersion, \
                    TimeArchived, Cnt, SumTDiff, SumCommitted, SumEstimate, MinId, MaxId) \
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
            ),
            (
                start,
                end,
                LATEST_DB_VERSION,
                now,
                expected.cnt,
                expected.sum_tdiff,
                expected.sum_committed,
                expected.sum_estimate,
                expected.min_id,
                expected.max_id,
            ),
        )?;
        let written = period_totals(&tx, ARCH, start, end)?;
        if &written != expected {
            return Err(format!(
                "Archive content mismatch, period {start}: {written:?} vs {expected:?}"
            )
            .into());
        }
        tx.commit()?;
        Ok(())
    })();
    let detach_res = conn.execute(&format!("DETACH DATABASE {ARCH}"), []);
    res?;
    detach_res?;

    fs::rename(&tmp_path, &path)?;
    Ok(())
}

/// Check that an existing archive file has the expected totals
fn verify_archive_file(
    path: &Path,
    start: u64,
    expected: &WorkTotals,
) -> Result<(), Box<dyn Error>> {
    let arch = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let found = period_totals(&arch, "main", start, start + ARCHIVE_PERIOD_SECS)?;
    if &found != expected {
        return Err(format!(
            "Existing archive file {} differs from the work items: {found:?} vs {expected:?}",
            path.display()
        )
        .into());
    }
    Ok(())
}

/// Archive the work items of a period (see the module doc).
/// Returns the totals of the archived work items.
pub fn archive_period(
    conn: &mut Connection,
    dir: &Path,
    start: u64,
    now: u64,
) -> Result<WorkTotals, Box<dyn Error>> {
    let end = start + ARCHIVE_PERIOD_SECS;
    if is_period_archived(conn, start)? {
        return Err(format!("Period {start} is archived already").into());
    }
    let open_cnt = period_open_count(conn, start, end)?;
    if open_cnt > 0 {
        return Err(format!("Period {start} has {open_cnt} open work items").into());
    }
    let totals = period_totals(conn, "main", start, end)?;
    if totals.cnt == 0 {
        return Err(format!("Period {start} has no work items").into());
    }

    // 1. The archive file
    let path = dir.join(archive_file_name(start));
    if fs::exists(&path)? {
        // Left from an interrupted attempt
        verify_archive_file(&path, start, &totals)?;
        println!(
            "Archive file exists already, verified OK: {}",
            path.display()
        );
    } else {
        write_archive_file(conn, dir, start, &totals, now)?;
    }

    // 2. Summary, record, delete; in one transaction
    let file_name = archive_file_name(start);
    let tx = conn.transaction()?;
    if period_totals(&tx, "main", start, end)? != totals {
        return Err(format!("Work items of period {start} changed meanwhile").into());
    }
    let pre = all_totals(&tx)?;
    tx.execute(
        "INSERT INTO WORK_SUMMARY \
            (PeriodStart, UNameO, USPool, Cnt, SumTDiff, SumCommitted, SumEstimate, \
            MaxId, MaxTimeAdd, MaxCommitNextTime) \
        SELECT ?1, UNameO, USPool, COUNT(*), SUM(TDiff), SUM(Committed), SUM(Estimate), \
            MAX(Id), MAX(TimeAdd), MAX(CommitNextTime) \
        FROM WORK WHERE TimeAdd >= ?1 AND TimeAdd < ?2 \
        GROUP BY UNameO, USPool",
        (start, end),
    )?;
    tx.execute(
        "INSERT INTO WORK_ARCHIVE \
            (PeriodStart, FileName, Cnt, SumTDiff, SumCommitted, SumEstimate, MinId, MaxId, TimeArchived) \
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        (
            start,
            &file_name,
            totals.cnt,
            totals.sum_tdiff,
            totals.sum_committed,
            totals.sum_estimate,
            totals.min_id,
            totals.max_id,
            now,
        ),
    )?;
    let deleted = tx.execute(
        "DELETE FROM WORK WHERE TimeAdd >= ?1 AND TimeAdd < ?2",
        (start, end),
    )?;
    let post = all_totals(&tx)?;
    if pre != post || deleted as u64 != totals.cnt {
        // Rolled back on drop
        return Err(format!(
            "Totals changed by archiving period {start}, rolled back: {pre:?} vs {post:?}, deleted {deleted}"
        )
        .into());
    }
    tx.commit()?;
    Ok(totals)
}

/// Archive the oldest archivable period, if there is one.
/// Returns the period start and the totals of the archived work items.
pub fn archive_next(
    conn: &mut Connection,
    dir: &Path,
    now: u64,
) -> Result<Option<(u64, WorkTotals)>, Box<dyn Error>> {
    match find_archivable_period(conn, now, ARCHIVE_RETENTION_SECS)? {
        None => Ok(None),
        Some(start) => {
            let totals = archive_period(conn, dir, start, now)?;
            Ok(Some((start, totals)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_pc::{
        db_setup_latest, get_work_count, insert_work_struct_nocommit, work_get_recent,
        work_get_total_committed, work_get_total_estimated, work_get_user_recent,
        work_get_user_totals,
    };
    use crate::dto_pc::Work;
    use tempfile::TempDir;

    const P: u64 = ARCHIVE_PERIOD_SECS;
    const T0: u64 = 1_778_000_000;
    const DAY: u64 = 86400;

    /// Insert a work item; closed (all blocks committed) or open
    fn insert_work(
        conn: &mut Connection,
        user: &str,
        time_add: f64,
        tdiff: u32,
        committed: u64,
        closed: bool,
        pool: u8,
    ) {
        let tx = conn.transaction().unwrap();
        let w = Work::new(
            0,
            user.to_string(),
            "wo".to_string(),
            "up".to_string(),
            "uw".to_string(),
            0,
            0,
            0,
            0,
            tdiff,
            pool,
            time_add,
            committed,
            if closed { BLOCKS_WINDOW as u16 } else { 3 },
            time_add as u32 + 100,
            time_add as u32 + 1000,
            if closed { 0 } else { 77 },
        );
        insert_work_struct_nocommit(&tx, w).unwrap();
        tx.commit().unwrap();
    }

    fn new_db() -> (TempDir, Connection) {
        let dir = TempDir::new().unwrap();
        let conn = Connection::open(dir.path().join("paycalc.db")).unwrap();
        db_setup_latest(&conn).unwrap();
        (dir, conn)
    }

    fn live_count(conn: &Connection) -> u64 {
        conn.query_row("SELECT COUNT(*) FROM WORK", [], |row| row.get(0))
            .unwrap()
    }

    fn user_id(conn: &Connection, user: &str) -> u32 {
        crate::db_pc::userlookup_get_id(conn, user)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn test_period_start_and_names() {
        assert_eq!(archive_period_start(T0 as f64 + 0.5), T0);
        assert_eq!(archive_period_start((T0 + P) as f64 - 0.5), T0);
        assert_eq!(archive_file_name(T0), "paycalc_work_1778000000.db");
    }

    #[test]
    fn test_find_archivable_period() {
        let (_dir, mut conn) = new_db();
        // Empty
        assert_eq!(
            find_archivable_period(&conn, T0 + 100 * DAY, ARCHIVE_RETENTION_SECS).unwrap(),
            None
        );

        insert_work(&mut conn, "u1", T0 as f64 + 10.0, 100, 1000, true, 1);
        insert_work(&mut conn, "u1", (T0 + P) as f64 + 10.0, 100, 1000, false, 1);
        insert_work(
            &mut conn,
            "u1",
            (T0 + 2 * P) as f64 + 10.0,
            100,
            1000,
            true,
            1,
        );

        let r = ARCHIVE_RETENTION_SECS;
        // Not old enough: the period must end at least retention before now
        assert_eq!(
            find_archivable_period(&conn, T0 + P + r - 1, r).unwrap(),
            None
        );
        assert_eq!(
            find_archivable_period(&conn, T0 + P + r, r).unwrap(),
            Some(T0)
        );
        // Much later: the first one; the second is open, so it is skipped
        assert_eq!(
            find_archivable_period(&conn, T0 + 10 * P + r, r).unwrap(),
            Some(T0)
        );
        archive_period(&mut conn, _dir.path(), T0, T0 + 10 * P + r).unwrap();
        assert_eq!(
            find_archivable_period(&conn, T0 + 10 * P + r, r).unwrap(),
            Some(T0 + 2 * P)
        );
    }

    #[test]
    fn test_archive_period() {
        let (dir, mut conn) = new_db();
        // Period T0: u1 2 items (pool 1), u2 1 item (pool 2); next period: u1 1 open item
        insert_work(&mut conn, "u1", T0 as f64 + 10.5, 100, 1000, true, 1);
        insert_work(&mut conn, "u2", T0 as f64 + 20.0, 200, 2000, true, 2);
        insert_work(&mut conn, "u1", T0 as f64 + 30.0, 300, 3000, true, 1);
        insert_work(&mut conn, "u1", (T0 + P) as f64 + 10.0, 400, 4000, false, 1);
        let u1 = user_id(&conn, "u1");
        let u2 = user_id(&conn, "u2");

        let pre_committed = work_get_total_committed(&conn).unwrap();
        let pre_estimated = work_get_total_estimated(&conn).unwrap();
        let pre_count = get_work_count(&conn).unwrap();
        let pre_u1 = work_get_user_totals(&conn, u1).unwrap();
        let pre_u2 = work_get_user_totals(&conn, u2).unwrap();
        assert_eq!(pre_committed, 10000);
        assert_eq!(pre_count, 4);

        let now = T0 + 200 * DAY;
        let res = archive_next(&mut conn, dir.path(), now).unwrap().unwrap();
        assert_eq!(res.0, T0);
        assert_eq!(res.1.cnt, 3);
        assert_eq!(res.1.sum_committed, 6000);
        assert_eq!((res.1.min_id, res.1.max_id), (1, 3));

        // Totals unchanged, live table has only the open item
        assert_eq!(work_get_total_committed(&conn).unwrap(), pre_committed);
        assert_eq!(work_get_total_estimated(&conn).unwrap(), pre_estimated);
        assert_eq!(get_work_count(&conn).unwrap(), pre_count);
        assert_eq!(work_get_user_totals(&conn, u1).unwrap(), pre_u1);
        assert_eq!(work_get_user_totals(&conn, u2).unwrap(), pre_u2);
        assert_eq!(live_count(&conn), 1);

        // Summary per user and pool
        let summary: Vec<(u32, u8, u64, u64)> = conn
            .prepare("SELECT UNameO, USPool, Cnt, SumCommitted FROM WORK_SUMMARY ORDER BY UNameO")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(summary, vec![(u1, 1, 2, 4000), (u2, 2, 1, 2000)]);

        // Archive file: the items, with their user names, and the info
        let path = dir.path().join(archive_file_name(T0));
        assert!(fs::exists(&path).unwrap());
        assert!(!fs::exists(dir.path().join("_new_paycalc_work_1778000000.db")).unwrap());
        let arch = Connection::open(&path).unwrap();
        let t = period_totals(&arch, "main", T0, T0 + P).unwrap();
        assert_eq!(t, res.1);
        let names: Vec<String> = arch
            .prepare("SELECT String FROM USERLOOKUP ORDER BY String")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(names, vec!["u1", "u2", "up", "uw", "wo"]);
        let time_add: f64 = arch
            .query_row("SELECT TimeAdd FROM WORK WHERE Id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(time_add, T0 as f64 + 10.5);
        let info: (u64, u8, u64) = arch
            .query_row(
                "SELECT PeriodStart, PaycalcDbVersion, Cnt FROM ARCHIVE_INFO",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(info, (T0, LATEST_DB_VERSION, 3));

        // Nothing more to archive (the other one is open)
        assert!(archive_next(&mut conn, dir.path(), now).unwrap().is_none());
        // Not twice
        assert!(archive_period(&mut conn, dir.path(), T0, now).is_err());
    }

    #[test]
    fn test_recent_from_summary() {
        let (dir, mut conn) = new_db();
        insert_work(&mut conn, "u1", T0 as f64 + 10.0, 100, 1000, true, 1);
        insert_work(&mut conn, "u2", T0 as f64 + 20.0, 200, 2000, true, 2);
        insert_work(&mut conn, "u1", T0 as f64 + 15.0, 300, 3000, true, 1);
        let u1 = user_id(&conn, "u1");
        let pre = work_get_recent(&conn).unwrap().unwrap();
        let pre_u1 = work_get_user_recent(&conn, u1).unwrap().unwrap();

        archive_next(&mut conn, dir.path(), T0 + 200 * DAY)
            .unwrap()
            .unwrap();
        assert_eq!(live_count(&conn), 0);

        let post = work_get_recent(&conn).unwrap().unwrap();
        assert_eq!(
            (post.db_id, post.time_add, post.uname_o_id, post.pool),
            (pre.db_id, pre.time_add, pre.uname_o_id, pre.pool)
        );
        let post_u1 = work_get_user_recent(&conn, u1).unwrap().unwrap();
        assert_eq!(
            (post_u1.db_id, post_u1.time_add),
            (pre_u1.db_id, pre_u1.time_add)
        );
        assert_eq!((post_u1.db_id, post_u1.time_add), (3, T0 as f64 + 15.0));
        assert!(work_get_user_recent(&conn, 999).unwrap().is_none());

        // New live items take precedence
        insert_work(&mut conn, "u1", (T0 + 2 * P) as f64, 100, 0, false, 1);
        assert_eq!(work_get_user_recent(&conn, u1).unwrap().unwrap().db_id, 4);
    }

    #[test]
    fn test_interrupted_after_file_written() {
        let (dir, mut conn) = new_db();
        insert_work(&mut conn, "u1", T0 as f64 + 10.0, 100, 1000, true, 1);
        insert_work(&mut conn, "u1", T0 as f64 + 20.0, 100, 1000, true, 1);
        let totals = period_totals(&conn, "main", T0, T0 + P).unwrap();
        // Simulate: the file written, but step 2 not done
        write_archive_file(&mut conn, dir.path(), T0, &totals, T0 + 200 * DAY).unwrap();
        assert_eq!(live_count(&conn), 2);

        // Continues, using the existing file
        let res = archive_next(&mut conn, dir.path(), T0 + 200 * DAY)
            .unwrap()
            .unwrap();
        assert_eq!(res.1.cnt, 2);
        assert_eq!(live_count(&conn), 0);
        assert_eq!(get_work_count(&conn).unwrap(), 2);
    }

    #[test]
    fn test_existing_different_file_refused() {
        let (dir, mut conn) = new_db();
        insert_work(&mut conn, "u1", T0 as f64 + 10.0, 100, 1000, true, 1);
        let totals = period_totals(&conn, "main", T0, T0 + P).unwrap();
        write_archive_file(&mut conn, dir.path(), T0, &totals, T0 + 200 * DAY).unwrap();
        // Another item in the period, the file doesn't match any more
        insert_work(&mut conn, "u1", T0 as f64 + 20.0, 100, 1000, true, 1);

        assert!(archive_next(&mut conn, dir.path(), T0 + 200 * DAY).is_err());
        // Nothing changed
        assert_eq!(live_count(&conn), 2);
        assert_eq!(get_work_count(&conn).unwrap(), 2);
    }

    #[test]
    fn test_stale_tmp_file_replaced() {
        let (dir, mut conn) = new_db();
        insert_work(&mut conn, "u1", T0 as f64 + 10.0, 100, 1000, true, 1);
        fs::write(
            dir.path().join("_new_paycalc_work_1778000000.db"),
            b"garbage",
        )
        .unwrap();
        archive_next(&mut conn, dir.path(), T0 + 200 * DAY)
            .unwrap()
            .unwrap();
        assert!(fs::exists(dir.path().join(archive_file_name(T0))).unwrap());
        assert_eq!(live_count(&conn), 0);
    }

    #[test]
    fn test_open_period_not_archived() {
        let (dir, mut conn) = new_db();
        insert_work(&mut conn, "u1", T0 as f64 + 10.0, 100, 1000, true, 1);
        insert_work(&mut conn, "u1", T0 as f64 + 20.0, 100, 1000, false, 1);
        assert!(
            archive_next(&mut conn, dir.path(), T0 + 200 * DAY)
                .unwrap()
                .is_none()
        );
        assert!(archive_period(&mut conn, dir.path(), T0, T0 + 200 * DAY).is_err());
        assert_eq!(live_count(&conn), 2);
    }
}
