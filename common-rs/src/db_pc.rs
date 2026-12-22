use crate::common_db::{
    ensure_db_version, get_db_update_versions_from_args, set_current_db_version,
};
use crate::dto_pc::{Block, MinerSnapshot, PayRequest, Payment, Work};

use rusqlite::{Connection, OptionalExtension, Params, Row, Transaction};
use std::error::Error;

/// The number of blocks a work item gets commitments from; with that many, it is closed
pub(crate) static BLOCKS_WINDOW: u8 = 8;
pub static LATEST_DB_VERSION: u8 = 8;

// Upgrade from an older version, versions taken from args
pub fn db_setup(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let (vto, vfrom) = get_db_update_versions_from_args(LATEST_DB_VERSION);
    db_setup_from_to(conn, Some(vfrom), Some(vto))
}

/// Create a new DB with the latest version
pub fn db_setup_latest(conn: &Connection) -> Result<(), Box<dyn Error>> {
    db_setup_from_to(conn, Some(0), None)
}

// Upgrade from an older version, versions have default values
fn db_setup_from_to(
    conn: &Connection,
    vfrom: Option<u8>,
    vto: Option<u8>,
) -> Result<(), Box<dyn Error>> {
    let vfrom = vfrom.unwrap_or(0);
    let vto = vto.unwrap_or(LATEST_DB_VERSION);
    println!("Updating DB from v{vfrom} to v{vto}");

    if vfrom <= 0 && vto >= 3 {
        db_update_0_3(conn)?;
    }
    if vfrom <= 3 && vto >= 4 {
        db_update_3_4(conn)?;
    }
    if vfrom <= 4 && vto >= 5 {
        db_update_4_5(conn)?;
    }
    if vfrom <= 5 && vto >= 6 {
        db_update_5_6(conn)?;
    }
    if vfrom <= 6 && vto >= 7 {
        db_update_6_7(conn)?;
    }
    if vfrom <= 7 && vto >= 8 {
        db_update_7_8(conn)?;
    }

    Ok(())
}

// Note: v3 is used to be at par with original prototype impl (python)
fn db_update_0_3(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let _ = conn.execute("CREATE TABLE VERSION (Version INTEGER)", [])?;
    let _ = conn.execute("INSERT INTO VERSION (Version) VALUES (3)", [])?;

    let _ = conn.execute(
        "CREATE TABLE STATUS ( \
            LastWorkItemRetrvd INTEGER, \
            LastWorkItemTimeRetrvd INTEGER, \
            LastBlockRetrvd INTEGER, \
            LastBlockProcd INTEGER, \
            LastPaymentProcd INTEGER)",
        [],
    )?;
    let _ = conn.execute(
        "INSERT INTO STATUS \
                (LastWorkItemRetrvd, LastWorkItemTimeRetrvd, LastBlockRetrvd, LastBlockProcd, LastPaymentProcd) \
            VALUES \
                (-1, 0, 0, 0, 0)",
        [])?;

    // Create table USERLOOKUP, lookup table for user strings (original, upstream, worker, all)
    let _ = conn.execute(
        "CREATE TABLE USERLOOKUP \
            (Id INTEGER PRIMARY KEY AUTOINCREMENT, String VARCHAR(100), Type INTEGER, TimeAdd INTEGER)",
        [])?;

    let _ = conn.execute("CREATE INDEX UserlookupId ON USERLOOKUP (Id)", [])?;
    let _ = conn.execute("CREATE INDEX UserlookupString ON USERLOOKUP (String)", [])?;

    // Create table WORK
    // UNameO -- original username id (without worker name)
    // UNameOWrkr - Optional worker in the original username id
    // UNameU -- upstream username id (without worker name)
    // UNameUWrkr - Worker in the upstream username id
    // TDiff - The target diffuclty of the work request
    // TimeAdd - Time when package was added
    // Payed - Amount already paid -- removed in v6, never used
    // PayedTime - Time when payout was completed -- removed in v6, never used
    // PayedRef - Reference of completed payment -- removed in v6, never used
    // Committed - Amount committed, in Msat
    // CommitBlocks - Number of blocks that are the source of commitments, 0 or 1--7 or 8
    // CommitFirstTime - Time when commitment from first block was done
    // CommitNextTime - Time when commitment from the current last block was done
    // Estimate - Estimate for the unaccounted blocks in Msat (in addition to committed)
    // // TimeCalc - Time when payout was calculated
    // // CalcPayout - The calculated estimated payout, sats
    let _ = conn.execute(
        "CREATE TABLE WORK ( \
            Id INTEGER PRIMARY KEY AUTOINCREMENT, \
            UNameO INTEGER, \
            UNameOWrkr INTEGER, \
            UNameU INTEGER, \
            UNameUWrkr INTEGER, \
            TDiff INTEGER, \
            TimeAdd INTEGER, \
            Payed INTEGER, \
            PayedTime INTEGER, \
            PayedRef VARCHAR(500), \
            Committed INTEGER, \
            CommitBlocks INTEGER, \
            CommitFirstTime INTEGER, \
            CommitNextTime INTEGER, \
            Estimate INTEGER, \
            FOREIGN KEY (UNameO) REFERENCES USERLOOKUP(Id), \
            FOREIGN KEY (UNameOWrkr) REFERENCES USERLOOKUP(Id), \
            FOREIGN KEY (UNameU) REFERENCES USERLOOKUP(Id) \
            FOREIGN KEY (UNameUWrkr) REFERENCES USERLOOKUP(Id))",
        [],
    )?;
    let _ = conn.execute("CREATE INDEX WorkTimeAdd ON WORK (TimeAdd)", [])?;

    let _ = conn.execute(
        "CREATE TABLE PC_BLOCK ( \
            Time INTEGER, \
            BlockHash VARCHAR(100), \
            Earning INTEGER, \
            PoolFee INTEGER, \
            TimeAddedFirst INTEGER, \
            TimeUpdated INTEGER, \
            AccTotalDiff INTEGER)",
        [],
    )?;
    let _ = conn.execute("CREATE INDEX OcBlockEarnTime ON PC_BLOCK (Time)", [])?;

    // Create table MINER_SS (Snapshot)
    // At most one record per miner
    // UserId -- the base miner username (without worker name) id
    // User -- the base miner username (without worker name)
    // Time -- Current time when shapshot is valid
    // TotCommit -- Total amount committed in all workitems, Msat
    // TotEstimate -- Total amount estimated (incl. committed) in all workitems, Msat
    // TotPaid -- Total amount paid, Msat
    // Unpaid -- Unpaid, diff bewteen full estimate and paid; Msat
    // UnpaidCons -- Diff between conservative estimate (committed + most estimate) and paid, may be negative; Msat
    // PayReqId -- Id of the payrequest, if a payment is currently scheduled
    let _ = conn.execute(
        "CREATE TABLE MINER_SS ( \
            UserId INTEGER PRIMARY KEY, \
            UserS VARCHAR(100), \
            Time INTEGER, \
            TotCommit INTEGER, \
            TotEstimate INTEGER, \
            TotPaid INTEGER, \
            Unpaid INTEGER, \
            UnpaidCons INTEGER, \
            PayReqId INTEGER)",
        [],
    )?;
    let _ = conn.execute("CREATE INDEX MinerSSUserId ON MINER_SS (UserId)", [])?;
    let _ = conn.execute("CREATE INDEX MinerSSUserS ON MINER_SS (UserS)", [])?;

    // Create table MINER_SS_HIST (Historical Snapshots)
    // Columns mostly as in MINER_SS
    let _ = conn.execute(
        "CREATE TABLE MINER_SS_HIST ( \
            UserId VARCHAR(100), \
            Time INTEGER, \
            TotCommit INTEGER, \
            TotEstimate INTEGER, \
            TotPaid INTEGER, \
            Unpaid INTEGER, \
            UnpaidCons INTEGER, \
            PayReqId INTEGER)",
        [],
    )?;
    let _ = conn.execute("CREATE INDEX MinerHistUserId ON MINER_SS_HIST (UserId)", [])?;
    let _ = conn.execute("CREATE INDEX MinerHistTime ON MINER_SS_HIST (Time)", [])?;

    // Create table PAYREQ Payment Requests
    // ReqAmnt -- Requested amount, Msat
    // PayMethod -- Payment method, "LNAD" Lightning Address  "NOLN" Nostr Lightning
    // PriId -- Primary ID of the reciepient, e.g. LN Address or Nostr ID
    let _ = conn.execute(
        "CREATE TABLE PAYREQ ( \
            Id INTEGER PRIMARY KEY AUTOINCREMENT, \
            MinerId INTEGER, \
            ReqAmnt INTEGER, \
            PayMethod VARCHAR(10), \
            PriId VARCHAR(200), \
            ReqTime INTEGER)",
        [],
    )?;
    let _ = conn.execute("CREATE INDEX PayreqId ON PAYREQ (Id)", [])?;
    let _ = conn.execute("CREATE INDEX PayreqTime ON PAYREQ (ReqTime)", [])?;

    // Create table PAYMENT Payments
    // Status -- 0 NotTried 1 InProgress 2 SuccessFinal 3 FailedRetry 4 FailedFinal
    // ErrorCode -- See error_codes.py
    // PaidAmnt -- The amount paid including fees
    // PaidFee -- The fee, if any (if applicable and known). Fee is included in amount paid.
    let _ = conn.execute(
        "CREATE TABLE PAYMENT ( \
            Id INTEGER PRIMARY KEY AUTOINCREMENT, \
            ReqId INTEGER, \
            CreateTime INTEGER, \
            Status INTEGER, \
            StatusTime INTEGER, \
            ErrorCode INTEGER, \
            ErrorStr VARCHAR(200), \
            RetryCnt INTEGER, \
            FailTime INTEGER, \
            PaidAmnt INTEGER, \
            PaidFee INTEGER, \
            PayTime INTEGER, \
            PayRef VARCHAR(200), \
            SeconId VARCHAR(1000), \
            TertiId VARCHAR(1000), \
            FOREIGN KEY (ReqId) REFERENCES PAYREQ(Id))",
        [],
    )?;
    let _ = conn.execute("CREATE INDEX PaymentId ON PAYMENT (Id)", [])?;
    let _ = conn.execute("CREATE INDEX PaymentReqId ON PAYMENT (ReqId)", [])?;
    let _ = conn.execute("CREATE INDEX PaymentStatusTime ON PAYMENT (StatusTime)", [])?;

    // Note: auto commit

    Ok(())
}

fn db_update_3_4(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let _ = ensure_db_version(conn, 3)?;

    // CommitLastTime: Time of (currently) last time when committed was updated (due to new worktiem or block)
    let _ = conn.execute("ALTER TABLE MINER_SS ADD CommitLastTime INTEGER", [])?;
    let _ = conn.execute("UPDATE MINER_SS SET CommitLastTime = Time", [])?;

    let _ = set_current_db_version(conn, 4)?;

    // Note: auto commit

    Ok(())
}

// v5: Indexes only, for performance (no schema change)
fn db_update_4_5(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let _ = ensure_db_version(conn, 4)?;

    // For per-miner work totals (work_get_user_totals), avoids a full WORK scan per miner.
    // Covering index: the query is answered from the index alone.
    let _ = conn.execute(
        "CREATE INDEX WorkUNameO ON WORK (UNameO, Committed, Estimate, CommitNextTime)",
        [],
    )?;
    // For per-miner paid totals (payment_get_total_paid_to_miner)
    let _ = conn.execute("CREATE INDEX PayreqMinerId ON PAYREQ (MinerId)", [])?;

    let _ = set_current_db_version(conn, 5)?;

    // Note: auto commit

    Ok(())
}

// v6: Remove the unused WORK.Payed, PayedTime, PayedRef columns
// (leftover from the prototype; payments are tracked per miner, in PAYREQ)
fn db_update_5_6(conn: &Connection) -> Result<(), Box<dyn Error>> {
    // All or nothing: rolled back if any step fails (on drop without commit)
    let tx = conn.unchecked_transaction()?;

    let _ = ensure_db_version(&tx, 5)?;

    // Safety check: the columns must not hold any data, nothing is lost by dropping them
    let used: u32 = tx.query_row(
        "SELECT COUNT(*) FROM WORK WHERE \
            IFNULL(Payed, 0) <> 0 OR IFNULL(PayedTime, 0) <> 0 OR IFNULL(PayedRef, '') <> ''",
        [],
        |row| row.get(0),
    )?;
    if used > 0 {
        return Err(format!(
            "{used} WORK rows have non-empty Payed/PayedTime/PayedRef, refusing to drop them"
        )
        .into());
    }

    // Note: needs SQLite 3.35+; it rewrites the table
    let _ = tx.execute("ALTER TABLE WORK DROP COLUMN Payed", [])?;
    let _ = tx.execute("ALTER TABLE WORK DROP COLUMN PayedTime", [])?;
    let _ = tx.execute("ALTER TABLE WORK DROP COLUMN PayedRef", [])?;

    let _ = set_current_db_version(&tx, 6)?;

    tx.commit()?;

    Ok(())
}

// v7: Add the upstream pool, WORK.USPool and PC_BLOCK.USPool (u8, see pools)
fn db_update_6_7(conn: &Connection) -> Result<(), Box<dyn Error>> {
    // All or nothing: rolled back if any step fails (on drop without commit)
    let tx = conn.unchecked_transaction()?;

    let _ = ensure_db_version(&tx, 6)?;

    // Existing rows get the default 1 (Ocean), all of them are from Ocean.
    // Without rewriting the table.
    let _ = tx.execute("ALTER TABLE WORK ADD USPool INTEGER NOT NULL DEFAULT 1", [])?;
    let _ = tx.execute(
        "ALTER TABLE PC_BLOCK ADD USPool INTEGER NOT NULL DEFAULT 1",
        [],
    )?;

    let _ = set_current_db_version(&tx, 7)?;

    tx.commit()?;

    Ok(())
}

// v8: Work archiving: old, closed WORK rows are moved into per-period archive DBs
// (see db_pc_archive), their totals are kept in WORK_SUMMARY
fn db_update_7_8(conn: &Connection) -> Result<(), Box<dyn Error>> {
    // All or nothing: rolled back if any step fails (on drop without commit)
    let tx = conn.unchecked_transaction()?;

    let _ = ensure_db_version(&tx, 7)?;

    // Table WORK_SUMMARY: totals of the archived work items, per period, user and pool
    // PeriodStart -- start of the archived period
    // UNameO -- original username id (USERLOOKUP)
    // USPool -- upstream pool
    // Cnt -- number of work items
    // SumTDiff, SumCommitted, SumEstimate -- sums of WORK.TDiff, Committed (Msat), Estimate (Msat)
    // MaxId, MaxTimeAdd -- Id and TimeAdd of the latest work item
    // MaxCommitNextTime -- max of WORK.CommitNextTime
    let _ = tx.execute(
        "CREATE TABLE WORK_SUMMARY ( \
            PeriodStart INTEGER NOT NULL, \
            UNameO INTEGER NOT NULL, \
            USPool INTEGER NOT NULL, \
            Cnt INTEGER NOT NULL, \
            SumTDiff INTEGER NOT NULL, \
            SumCommitted INTEGER NOT NULL, \
            SumEstimate INTEGER NOT NULL, \
            MaxId INTEGER NOT NULL, \
            MaxTimeAdd INTEGER NOT NULL, \
            MaxCommitNextTime INTEGER NOT NULL, \
            PRIMARY KEY (PeriodStart, UNameO, USPool), \
            FOREIGN KEY (UNameO) REFERENCES USERLOOKUP(Id))",
        [],
    )?;
    let _ = tx.execute(
        "CREATE INDEX WorkSummaryUNameO ON WORK_SUMMARY (UNameO)",
        [],
    )?;

    // Table WORK_ARCHIVE: the archived periods, one record each
    // PeriodStart -- start of the archived period
    // FileName -- the archive DB file (in the DB dir)
    // Cnt, SumTDiff, SumCommitted, SumEstimate, MinId, MaxId -- of the archived work items
    // TimeArchived -- when archived
    let _ = tx.execute(
        "CREATE TABLE WORK_ARCHIVE ( \
            PeriodStart INTEGER PRIMARY KEY, \
            FileName VARCHAR(100) NOT NULL, \
            Cnt INTEGER NOT NULL, \
            SumTDiff INTEGER NOT NULL, \
            SumCommitted INTEGER NOT NULL, \
            SumEstimate INTEGER NOT NULL, \
            MinId INTEGER NOT NULL, \
            MaxId INTEGER NOT NULL, \
            TimeArchived INTEGER NOT NULL)",
        [],
    )?;

    let _ = set_current_db_version(&tx, 8)?;

    tx.commit()?;

    Ok(())
}

pub fn get_status(conn: &Connection) -> Result<(i32, u32, u32, i32, u32), Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT \
            LastWorkItemRetrvd, LastBlockRetrvd, LastBlockProcd, LastPaymentProcd, LastWorkItemTimeRetrvd \
            FROM STATUS LIMIT 1")?;

    let res = stmt.query_one([], |row| {
        Ok((
            row.get::<_, i32>(0)?,
            row.get::<_, u32>(1)?,
            row.get::<_, u32>(2)?,
            row.get::<_, i32>(3)?,
            row.get::<_, u32>(4)?,
        ))
    })?;
    Ok(res)
}

fn _block_from_row(row: &Row) -> Result<Block, rusqlite::Error> {
    // println!("_block_from_row {0:?}", row);
    let b = Block::new(
        row.get::<_, u32>(0)?,
        row.get::<_, String>(1)?,
        row.get::<_, u64>(2)?,
        row.get::<_, u32>(3)?,
        row.get::<_, u64>(4)?,
        row.get::<_, u8>(5)?,
    );
    // println!("_block_from_row {0}", b.block_hash);
    Ok(b)
}

// Doesn't commit
pub fn set_status_last_workitem_retrvd(
    conntx: &Transaction,
    newval: i32,
    new_time_val: u32,
) -> Result<(), Box<dyn Error>> {
    let _ = conntx.execute(
        "UPDATE STATUS SET LastWorkItemRetrvd = ?1, LastWorkItemTimeRetrvd = ?2",
        [newval, new_time_val as i32],
    )?;
    Ok(())
}

// Doesn't commit
pub fn set_status_last_block_retrvd(
    conntx: &Transaction,
    newval: u32,
) -> Result<(), Box<dyn Error>> {
    let _ = conntx.execute("UPDATE STATUS SET LastBlockRetrvd = ?1", (newval,))?;
    Ok(())
}

// Doesn't commit
pub fn set_status_last_block_procd(
    conntx: &Transaction,
    newval: u32,
) -> Result<(), Box<dyn Error>> {
    let _ = conntx.execute("UPDATE STATUS SET LastBlockProcd = ?1", (newval,))?;
    Ok(())
}

// Doesn't commit
pub fn set_status_last_payment_procd(
    conntx: &Transaction,
    newval: u32,
) -> Result<(), Box<dyn Error>> {
    let _ = conntx.execute("UPDATE STATUS SET LastPaymentProcd = ?1", (newval,))?;
    Ok(())
}

// Get Id of a username string, return Id, or None if not found
pub fn userlookup_get_id(
    conn: &Connection,
    username_string: &str,
) -> Result<Option<u32>, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT Id FROM USERLOOKUP WHERE String = ?1")?;
    if let Ok(id) = stmt.query_one((username_string,), |row| row.get::<_, u32>(0)) {
        // found in DB
        return Ok(Some(id));
    }
    return Ok(None);
}

// Get Id or insert username string, return Id
// Note: it does'n commit
fn userlookup_get_or_insert_id_nocommit(
    conn: &Transaction,
    username_string: &str,
    typ: u8,
    time_add: u32,
) -> Result<u32, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT Id FROM USERLOOKUP WHERE String = ?1")?;
    if let Ok(id) = stmt.query_one([username_string], |row| row.get::<_, u32>(0)) {
        // Found in DB
        return Ok(id);
    }

    // Not found, insert
    let mut stmt2 = conn.prepare(
        "INSERT INTO USERLOOKUP \
            (String, Type, TimeAdd) \
            VALUES (?1, ?2, ?3) \
            RETURNING Id \
        ",
    )?;
    if let Ok(id) = stmt2.query_one((username_string, typ, time_add), |row| row.get::<_, u32>(0)) {
        // Added to DB
        return Ok(id);
    }

    Err(format!("ERROR Could not insert original user {username_string} {typ}").into())
}

pub fn userlookup_get_string(conn: &Connection, id: u32) -> Result<String, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT String FROM USERLOOKUP WHERE Id = ?1")?;
    if let Ok(string) = stmt.query_one((id,), |row| row.get::<_, String>(0)) {
        return Ok(string);
    }
    return Ok("?".to_string());
}

/// Updates username IDs if unset
/// Note: It doesn't commit
pub fn insert_work_struct_nocommit(
    conn: &Transaction,
    mut w: Work,
) -> Result<(Work, usize), Box<dyn Error>> {
    if w.uname_o_id == 0 {
        w.uname_o_id =
            userlookup_get_or_insert_id_nocommit(conn, &w.uname_o, 11, w.time_add as u32)?;
    }
    if w.uname_o_wrkr_id == 0 {
        w.uname_o_wrkr_id =
            userlookup_get_or_insert_id_nocommit(conn, &w.uname_o_wrkr, 12, w.time_add as u32)?;
    }
    if w.uname_u_id == 0 {
        w.uname_u_id =
            userlookup_get_or_insert_id_nocommit(conn, &w.uname_u, 21, w.time_add as u32)?;
    }
    if w.uname_u_wrkr_id == 0 {
        w.uname_u_wrkr_id =
            userlookup_get_or_insert_id_nocommit(conn, &w.uname_u_wrkr, 22, w.time_add as u32)?;
    }
    // println!("user ids: {} {} {} {}",
    //     w.uname_o_id, w.uname_o_wrkr_id, w.uname_u_id, w.uname_u_wrkr_id);

    // user_orig_id2 = get_or_insert_orig_user(conn, w.uname_o, w.uname_o_wrkr, w.uname_u_wrkr, w.time_add)
    // # print(f"user_orig_id = {user_orig_id}")
    // user_us_id2 = get_or_insert_us_user(conn, w.uname_u, w.time_add)
    // # print(f"user_us_id = {user_us_id}")

    let cnt = conn.execute(
        "INSERT INTO WORK \
                ( \
                    UNameO, UNameOWrkr, UNameU, UNameUWrkr, \
                    TDiff, USPool, TimeAdd, \
                    Committed, CommitBlocks, CommitFirstTime, CommitNextTime, Estimate \
                ) \
            VALUES \
                ( \
                    ?1, ?2, ?3, ?4, \
                    ?5, ?6, ?7, \
                    ?8, ?9, ?10, ?11, ?12 \
                )",
        (
            w.uname_o_id,
            w.uname_o_wrkr_id,
            w.uname_u_id,
            w.uname_u_wrkr_id,
            w.tdiff,
            w.pool,
            w.time_add,
            w.committed,
            w.commit_blocks,
            w.commit_first_time,
            w.commit_next_time,
            w.estimate,
        ),
    )?;
    Ok((w, cnt))
}

// pub fn insert_work_struct(conn: &mut Connection, w: Work) -> Result<usize, Box<dyn Error>> {
//     let conntx = conn.transaction()?;
//     let res = insert_work_struct_nocommit(&conntx, w)?;
//     let _ = conntx.commit()?;
//     Ok(res)
// }

// Note on work totals: they include the archived work items (from WORK_SUMMARY, see db_pc_archive)

/// Number of work items (incl. archived)
pub fn get_work_count(conn: &Connection) -> Result<u64, Box<dyn Error>> {
    let cnt: u64 = conn.query_row(
        "SELECT \
            (SELECT IFNULL(COUNT(*), 0) FROM WORK) + \
            (SELECT IFNULL(SUM(Cnt), 0) FROM WORK_SUMMARY)",
        [],
        |row| row.get(0),
    )?;
    Ok(cnt)
}

/// Total committed, Msat (incl. archived)
pub fn work_get_total_committed(conn: &Connection) -> Result<u64, Box<dyn Error>> {
    let sum: u64 = conn.query_row(
        "SELECT \
            (SELECT IFNULL(SUM(Committed), 0) FROM WORK) + \
            (SELECT IFNULL(SUM(SumCommitted), 0) FROM WORK_SUMMARY)",
        [],
        |row| row.get(0),
    )?;
    Ok(sum)
}

/// Total estimated, Msat (incl. archived)
pub fn work_get_total_estimated(conn: &Connection) -> Result<u64, Box<dyn Error>> {
    let sum: u64 = conn.query_row(
        "SELECT \
            (SELECT IFNULL(SUM(Estimate), 0) FROM WORK) + \
            (SELECT IFNULL(SUM(SumEstimate), 0) FROM WORK_SUMMARY)",
        [],
        |row| row.get(0),
    )?;
    Ok(sum)
}

// Return total_committed, total_estimated, last_time for user (incl. archived)
pub fn work_get_user_totals(
    conn: &Connection,
    user_o_id: u32,
) -> Result<(u64, u64, u32), Box<dyn Error>> {
    let totals = conn.query_row(
        "SELECT \
            (SELECT IFNULL(SUM(Committed), 0) FROM WORK WHERE UNameO == ?1) + \
                (SELECT IFNULL(SUM(SumCommitted), 0) FROM WORK_SUMMARY WHERE UNameO == ?1), \
            (SELECT IFNULL(SUM(Estimate), 0) FROM WORK WHERE UNameO == ?1) + \
                (SELECT IFNULL(SUM(SumEstimate), 0) FROM WORK_SUMMARY WHERE UNameO == ?1), \
            MAX( \
                (SELECT IFNULL(MAX(CommitNextTime), 0) FROM WORK WHERE UNameO == ?1), \
                (SELECT IFNULL(MAX(MaxCommitNextTime), 0) FROM WORK_SUMMARY WHERE UNameO == ?1))",
        (user_o_id,),
        |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, u32>(2)?,
            ))
        },
    )?;
    Ok(totals)
}

pub fn work_update_nocommit(conntx: &Transaction, w: &Work) -> Result<(), Box<dyn Error>> {
    let _ = conntx.execute(
        "UPDATE WORK \
            SET \
                Committed = ?1, \
                CommitBlocks = ?2, \
                CommitFirstTime = ?3, \
                CommitNextTime = ?4, \
                Estimate = ?5 \
            WHERE Id = ?6",
        (
            w.committed,
            w.commit_blocks,
            w.commit_first_time,
            w.commit_next_time,
            w.estimate,
            w.db_id,
        ),
    )?;
    Ok(())
}

// Private
fn _work_query_custom<P>(
    conn: &Connection,
    condition_string: &str,
    params: P,
) -> Result<Vec<Work>, Box<dyn Error>>
where
    P: Params,
{
    let query_str = "SELECT \
        Id, UNameO, UNameOWrkr, UNameU, UNameUWrkr, \
        TDiff, USPool, TimeAdd, \
        Committed, CommitBlocks, CommitFirstTime, CommitNextTime, Estimate \
        FROM WORK "
        .to_string()
        + condition_string;
    let mut stmt = conn.prepare(&query_str)?;
    let work = stmt
        .query_map(params, |row| {
            Ok(Work::new(
                row.get::<_, u32>(0)?,
                "?".to_string(),
                "?".to_string(),
                "?".to_string(),
                "?".to_string(),
                row.get::<_, u32>(1)?,
                row.get::<_, u32>(2)?,
                row.get::<_, u32>(3)?,
                row.get::<_, u32>(4)?,
                row.get::<_, u32>(5)?,
                row.get::<_, u8>(6)?,
                row.get::<_, f64>(7)?,
                row.get::<_, u64>(8)?,
                row.get::<_, u16>(9)?,
                row.get::<_, u32>(10)?,
                row.get::<_, u32>(11)?,
                row.get::<_, u64>(12)?,
            ))
        })?
        // Don't drop unparseable rows silently: a missing work item would skew the payouts
        .collect::<Result<Vec<Work>, rusqlite::Error>>()?;
    // println!("work len {}", work.len());
    Ok(work)
}

// Return work items that are to be affected by a new block earning
// Note: usernames are not filled (to save on joins)
pub fn work_get_affected_by_new_block(
    conn: &Connection,
    block_time: u32,
) -> Result<Vec<Work>, Box<dyn Error>> {
    _work_query_custom(
        conn,
        "WHERE \
            CommitBlocks < ?1 AND \
            TimeAdd <= ?2 AND \
            CommitNextTime < ?3 \
            ORDER BY Id ASC",
        (BLOCKS_WINDOW, block_time, block_time),
    )
}

// Return all work items, not archived ones. Can be slow!
pub fn work_get_all(conn: &Connection, start_time: u32) -> Result<Vec<Work>, Box<dyn Error>> {
    _work_query_custom(conn, "WHERE TimeAdd >= ?1", (start_time,))
}

// Get work records whose estimate can be updated,
// that is, they are not completely accounted for yet
pub fn work_get_for_estimate_update(
    conn: &Connection,
    birth_time: u32,
) -> Result<Vec<Work>, Box<dyn Error>> {
    _work_query_custom(
        conn,
        "WHERE
            CommitBlocks < ?1 AND
            TimeAdd > ?2",
        (BLOCKS_WINDOW, birth_time),
    )
}

// Return the most recent work item (by time added), or None if there is none.
// If there is none in WORK, it is taken from the archived work (WORK_SUMMARY), with only
// db_id, uname_o_id, pool and time_add filled.
// Note: usernames are not filled (to save on joins)
pub fn work_get_recent(conn: &Connection) -> Result<Option<Work>, Box<dyn Error>> {
    let list = _work_query_custom(conn, "ORDER BY TimeAdd DESC LIMIT 1", ())?;
    match list.into_iter().next() {
        Some(w) => Ok(Some(w)),
        None => _work_summary_recent(conn, None),
    }
}

// Return the most recent work item (by time added) of a user, or None if there is none.
// If there is none in WORK, it is taken from the archived work (WORK_SUMMARY), with only
// db_id, uname_o_id, pool and time_add filled.
// Note: usernames are not filled (to save on joins)
pub fn work_get_user_recent(
    conn: &Connection,
    user_id: u32,
) -> Result<Option<Work>, Box<dyn Error>> {
    let list = _work_query_custom(
        conn,
        "WHERE UNameO == ?1 ORDER BY TimeAdd DESC LIMIT 1",
        (user_id,),
    )?;
    match list.into_iter().next() {
        Some(w) => Ok(Some(w)),
        None => _work_summary_recent(conn, Some(user_id)),
    }
}

// Private: the most recent archived work item (from WORK_SUMMARY), optionally of one user
fn _work_summary_recent(
    conn: &Connection,
    user_id: Option<u32>,
) -> Result<Option<Work>, Box<dyn Error>> {
    let query = "SELECT MaxId, UNameO, USPool, MaxTimeAdd FROM WORK_SUMMARY \
        WHERE ?1 IS NULL OR UNameO == ?1 \
        ORDER BY MaxTimeAdd DESC, MaxId DESC LIMIT 1";
    let res = conn
        .query_row(query, (user_id,), |row| {
            Ok(Work::new(
                row.get::<_, u32>(0)?,
                "?".to_string(),
                "?".to_string(),
                "?".to_string(),
                "?".to_string(),
                row.get::<_, u32>(1)?,
                0,
                0,
                0,
                0,
                row.get::<_, u8>(2)?,
                row.get::<_, f64>(3)?,
                0,
                0,
                0,
                0,
                0,
            ))
        })
        .optional()?;
    Ok(res)
}

// Private: a single aggregate value (COUNT or SUM) over the work items in a period
// [start_time, end_time), optionally only for one user. NULL (e.g. SUM of no rows) is returned as 0.
// Note: archived work items are not included; the period should be within the archiving
// retention (see db_pc_archive::ARCHIVE_RETENTION_SECS).
fn _work_aggregate_period(
    conn: &Connection,
    aggregate_expr: &str,
    user_id: Option<u32>,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    let value = match user_id {
        None => conn.query_row(
            &format!("SELECT {aggregate_expr} FROM WORK WHERE TimeAdd >= ?1 AND TimeAdd < ?2"),
            (start_time, end_time),
            |row| row.get::<_, Option<u64>>(0),
        )?,
        Some(user_id) => conn.query_row(
            &format!(
                "SELECT {aggregate_expr} FROM WORK WHERE UNameO == ?1 AND TimeAdd >= ?2 AND TimeAdd < ?3"
            ),
            (user_id, start_time, end_time),
            |row| row.get::<_, Option<u64>>(0),
        )?,
    };
    Ok(value.unwrap_or(0))
}

// Return work count for a period
pub fn work_count_period(
    conn: &Connection,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    _work_aggregate_period(conn, "COUNT(*)", None, start_time, end_time)
}

// Return work count for a period for a user
pub fn work_count_user_period(
    conn: &Connection,
    user_id: u32,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    _work_aggregate_period(conn, "COUNT(*)", Some(user_id), start_time, end_time)
}

// Return total work difficulty for a period
pub fn work_total_diff_period(
    conn: &Connection,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    _work_aggregate_period(conn, "SUM(TDiff)", None, start_time, end_time)
}

// Return total work difficulty for a period for a user
pub fn work_total_diff_user_period(
    conn: &Connection,
    user_id: u32,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    _work_aggregate_period(conn, "SUM(TDiff)", Some(user_id), start_time, end_time)
}

// Return user count for a period (distinct)
pub fn work_user_count_period(
    conn: &Connection,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    _work_aggregate_period(conn, "COUNT(DISTINCT UNameO)", None, start_time, end_time)
}

// Return device count for a period (distinct)
pub fn work_device_count_period(
    conn: &Connection,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    _work_aggregate_period(
        conn,
        "COUNT(DISTINCT UNameUWrkr)",
        None,
        start_time,
        end_time,
    )
}

// Return device count for a user for period (distinct)
pub fn work_device_count_user_period(
    conn: &Connection,
    user_id: u32,
    start_time: u32,
    end_time: u32,
) -> Result<u64, Box<dyn Error>> {
    _work_aggregate_period(
        conn,
        "COUNT(DISTINCT UNameUWrkr)",
        Some(user_id),
        start_time,
        end_time,
    )
}

// Return the top users for a period: (username, total difficulty), the biggest first, at most `limit`.
// The username is None if it is not found in USERLOOKUP.
pub fn work_users_in_period(
    conn: &Connection,
    start_time: u32,
    end_time: u32,
    limit: u32,
) -> Result<Vec<(Option<String>, u64)>, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT USERLOOKUP.String AS User, SUM(WORK.TDiff) AS Diff \
            FROM WORK \
            LEFT OUTER JOIN USERLOOKUP \
            ON WORK.UNameO == USERLOOKUP.Id \
            WHERE WORK.TimeAdd >= ?1 AND WORK.TimeAdd < ?2 \
            GROUP BY WORK.UNameO \
            ORDER BY Diff DESC \
            LIMIT ?3",
    )?;
    let res = stmt
        .query_map((start_time, end_time, limit), |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<u64>>(1)?.unwrap_or(0),
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(res)
}

// Get the blocks after a certain time, oldest first.
// Old time is typically the time of the already processed last block.
pub fn block_get_new_blocks(
    conn: &Connection,
    old_time: u32,
) -> Result<Vec<Block>, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT \
            Time, BlockHash, Earning, PoolFee, AccTotalDiff, USPool \
            FROM PC_BLOCK \
            WHERE Time > ?1 \
            ORDER BY Time ASC",
    )?;
    // Don't drop unparseable rows silently: a missing block would skew the payouts
    let vector = stmt
        .query_map((old_time,), |row| _block_from_row(row))?
        .collect::<Result<Vec<Block>, rusqlite::Error>>()?;
    Ok(vector)
}

pub fn block_get_total_earn(conn: &Connection) -> Result<u64, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT SUM(Earning) FROM PC_BLOCK")?;
    let sum = stmt.query_one((), |row| Ok(row.get::<_, u64>(0).unwrap_or(0)))?;
    Ok(sum)
}

pub fn block_get_total_earned(conn: &Connection) -> Result<u64, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT SUM(Earning) FROM PC_BLOCK")?;

    let res = stmt.query_one((), |row| Ok(row.get::<_, u64>(0).unwrap_or(0)))?;
    Ok(res)
}

// Note: Doesn't commit
pub fn block_insert(conntx: &Transaction, block: &Block, now: u32) -> Result<(), Box<dyn Error>> {
    let _ = conntx.execute(
        "INSERT INTO PC_BLOCK \
            (Time, BlockHash, Earning, PoolFee, TimeAddedFirst, TimeUpdated, AccTotalDiff, USPool) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        (
            block.time,
            &block.block_hash,
            block.earned_sats,
            block.pool_fee,
            now,
            now,
            block.acc_total_diff,
            block.pool,
        ),
    )?;
    // println!("inserted");
    Ok(())
}

pub fn block_update_diff_no_commit(
    conn: &Connection,
    block_time: u32,
    new_acc_total_diff: u64,
) -> Result<(), Box<dyn Error>> {
    let _ = conn.execute(
        "UPDATE PC_BLOCK SET AccTotalDiff = ?1 WHERE Time = ?2",
        (new_acc_total_diff, block_time),
    )?;
    Ok(())
}

// Return the average earnings for the last N blocks.
// Return a tuple: the sum of earnings and the sum of difficulties
pub fn block_get_last_avg_n(
    conn: &Connection,
    last_block_count: u32,
) -> Result<(u64, u64), Box<dyn Error>> {
    // First find the N most recent blocks
    // Clamp to 3 -- 100
    let count = std::cmp::max(std::cmp::min(last_block_count, 100), 3);
    let mut stmt = conn.prepare("SELECT Time FROM PC_BLOCK ORDER BY Time DESC LIMIT ?1")?;
    let times = stmt
        .query_map((count,), |row| row.get::<_, u32>(0))?
        .filter(|res| res.is_ok())
        .map(|res| res.unwrap())
        .collect::<Vec<u32>>();
    if times.len() == 0 {
        return Ok((0, 0));
    }
    let last_block_time = times[times.len() - 1];

    let mut stmt2 = conn.prepare(
        "SELECT SUM(Earning), SUM(AccTotalDiff) \
            FROM PC_BLOCK \
            WHERE Time >= ?1",
    )?;
    let (sum_earn, sum_diff) = stmt2.query_one((last_block_time,), |row| {
        Ok((
            row.get::<_, u64>(0).unwrap_or(0),
            row.get::<_, u64>(1).unwrap_or(0),
        ))
    })?;
    Ok((sum_earn, sum_diff))
}

pub fn miner_ss_exists(conn: &Connection, id: u32) -> Result<bool, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT UserId FROM MINER_SS WHERE UserId = ?1")?;
    let mut rows = stmt.query((id,))?;
    let exists = rows.next()?.is_some();
    Ok(exists)
}

pub fn miner_ss_insert_nocommit(
    conn: &Connection,
    ss: &MinerSnapshot,
) -> Result<(), Box<dyn Error>> {
    // History: simply insert
    let _ = conn.execute(
        "INSERT INTO MINER_SS_HIST \
        (UserId, Time, TotCommit, TotEstimate, TotPaid, Unpaid, UnpaidCons, PayReqId) \
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        (
            ss.user_id,
            ss.time,
            ss.tot_commit,
            ss.tot_estimate,
            ss.tot_paid,
            ss.unpaid,
            ss.unpaid_cons,
            ss.payreq_id,
        ),
    )?;

    // Update-or-add.
    let _ = conn.execute(
        "UPDATE MINER_SS \
        SET Time = ?1, TotCommit = ?2, TotEstimate = ?3, TotPaid = ?4, Unpaid = ?5, UnpaidCons = ?6, PayReqId = ?7, CommitLastTime = ?8
        WHERE UserId = ?9",
        (ss.time, ss.tot_commit, ss.tot_estimate, ss.tot_paid, ss.unpaid, ss.unpaid_cons, ss.payreq_id, ss.commit_last_time, ss.user_id,))?;

    let mut stmt = conn.prepare("SELECT UserId FROM MINER_SS WHERE UserId = ?1")?;
    let mut id = stmt.query((ss.user_id,))?;
    if id.next()?.is_none() {
        // Not present
        let _ = conn.execute(
            "INSERT INTO MINER_SS \
            (UserId, UserS, Time, TotCommit, TotEstimate, TotPaid, Unpaid, UnpaidCons, PayReqId, CommitLastTime) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            (
                ss.user_id,
                &ss.user_s,
                ss.time,
                ss.tot_commit,
                ss.tot_estimate,
                ss.tot_paid,
                ss.unpaid,
                ss.unpaid_cons,
                ss.payreq_id,
                ss.commit_last_time,
            ),
        )?;
    }
    Ok(())
}

pub fn miner_ss_get_all(conn: &Connection) -> Result<Vec<MinerSnapshot>, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT UserId, UserS, Time, TotCommit, TotEstimate, TotPaid, Unpaid, UnpaidCons, PayReqId, CommitLastTime \
        FROM MINER_SS \
        ORDER BY UserId ASC",
    )?;
    let res = stmt
        .query_map((), |row| {
            Ok(MinerSnapshot::new(
                row.get::<_, u32>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, u32>(2)?,
                row.get::<_, u64>(3)?,
                row.get::<_, u64>(4)?,
                row.get::<_, u64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i32>(8)?,
                row.get::<_, u32>(9)?,
            ))
        })?
        .filter(|res| res.is_ok())
        .map(|res| res.unwrap())
        .collect::<Vec<MinerSnapshot>>();
    Ok(res)
}

fn _payreq_from_raw_combined(row: &Row) -> Result<PayRequest, rusqlite::Error> {
    let pr = PayRequest::new(
        row.get::<_, i32>(0)?,
        row.get::<_, u32>(1)?,
        row.get::<_, u64>(2)?,
        row.get::<_, String>(3)?,
        row.get::<_, String>(4)?,
        row.get::<_, u32>(5)?,
    );
    Ok(pr)
}

fn _payment_from_raw_combined(row: &Row) -> Result<Payment, rusqlite::Error> {
    let paym = Payment::new(
        row.get::<_, i32>(6)?,
        row.get::<_, i32>(7)?,
        row.get::<_, u32>(8)?,
        row.get::<_, u8>(9)?,
        row.get::<_, u32>(10)?,
        row.get::<_, u8>(11)?,
        row.get::<_, String>(12)?,
        row.get::<_, u8>(13)?,
        row.get::<_, u32>(14)?,
        row.get::<_, String>(15)?,
        row.get::<_, String>(16)?,
        row.get::<_, u64>(17)?,
        row.get::<_, u32>(18)?,
        row.get::<_, u32>(19)?,
        row.get::<_, String>(20)?,
    );
    Ok(paym)
}

fn _payreq_and_opt_pay_from_raw(
    row: &Row,
) -> Result<(PayRequest, Option<Payment>), rusqlite::Error> {
    let pr = _payreq_from_raw_combined(row)?;
    // payment may be missing
    let paym = _payment_from_raw_combined(row).ok();
    Ok((pr, paym))
}

fn _payreq_and_pay_from_raw(row: &Row) -> Result<(PayRequest, Payment), rusqlite::Error> {
    let pr = _payreq_from_raw_combined(row)?;
    let paym = _payment_from_raw_combined(row)?;
    Ok((pr, paym))
}

/// Return Id
pub fn payreq_insert_nocommit(conn: &Transaction, pr: &PayRequest) -> Result<u32, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "INSERT INTO PAYREQ \
        (MinerId, ReqAmnt, PayMethod, PriId, ReqTime) \
        VALUES (?1, ?2, ?3, ?4, ?5) \
        RETURNING Id",
    )?;
    let mut rows = stmt.query((
        pr.miner_id,
        pr.req_amnt,
        &pr.pay_method,
        &pr.pri_id,
        pr.req_time,
    ))?;
    if let Ok(Some(row)) = rows.next() {
        if let Ok(id) = row.get::<_, u32>(0) {
            return Ok(id);
        }
    }
    Err(format!(
        "ERROR Could not insert pay request {} {} {}",
        pr.miner_id, pr.pri_id, pr.req_amnt
    )
    .into())
}

/*
def payreq_get_all(conn: sqlite3.Connection) -> list[PayRequest]:
    cursor = conn.cursor()
    cursor.execute("""
        SELECT Id, MinerId, ReqAmnt, PayMethod, PriId, ReqTime
        FROM PAYREQ
        ORDER BY ReqTime ASC
    """)
    rows = cursor.fetchall()
    res = []
    for r in rows:
        if len(r) >= 6:
            pr = PayRequest(r[0], r[1], r[2], r[3], r[4], r[5])
            res.append(pr)
    cursor.close()
    return res


def payreq_get_id(conn: sqlite3.Connection, id: int) -> PayRequest:
    cursor = conn.cursor()
    cursor.execute("""
        SELECT Id, MinerId, ReqAmnt, PayMethod, PriId, ReqTime
        FROM PAYREQ
        WHERE Id = ?
        LIMIT 1
    """, (id,))
    rows = cursor.fetchall()
    if len(rows) < 1:
        return None
    r = rows[0]
    if len(r) < 6:
        return None
    pr = PayRequest(r[0], r[1], r[2], r[3], r[4], r[5])
    cursor.close()
    return pr
*/

// Get all payrequests that are non-final (open): all except those for which a Payment
// with final state (2 SuccessFinal or 4 FailedFinal) exists.
pub fn payreq_get_all_non_final(
    conn: &Connection,
) -> Result<Vec<(PayRequest, Option<Payment>)>, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT \
        PAYREQ.Id, PAYREQ.MinerId, PAYREQ.ReqAmnt, PAYREQ.PayMethod, PAYREQ.PriId, PAYREQ.ReqTime, \
        PAYMENT.Id, PAYMENT.ReqId, PAYMENT.CreateTime, PAYMENT.Status, PAYMENT.StatusTime, PAYMENT.ErrorCode, PAYMENT.ErrorStr, PAYMENT.RetryCnt, PAYMENT.FailTime, PAYMENT.SeconId, PAYMENT.TertiId, PAYMENT.PaidAmnt, PAYMENT.PaidFee, PAYMENT.PayTime, PAYMENT.PayRef \
        FROM PAYREQ \
        LEFT OUTER JOIN PAYMENT ON PAYREQ.Id = PAYMENT.ReqId \
        WHERE (PAYMENT.Status IS NULL OR (PAYMENT.Status != 2 AND PAYMENT.Status != 4)) \
        ORDER BY PAYREQ.ReqTime ASC")?;
    let res = stmt
        .query_map((), |row| _payreq_and_opt_pay_from_raw(row))?
        .filter(|res| res.is_ok())
        .map(|res| res.unwrap())
        .collect::<Vec<(PayRequest, Option<Payment>)>>();
    Ok(res)
}

/*
# Return Id
def payment_insert_nocommit(cursor: sqlite3.Cursor, p: Payment):
    cursor.execute("""
        INSERT INTO PAYMENT
        (ReqId, CreateTime, Status, StatusTime, ErrorCode, ErrorStr, RetryCnt, FailTime, SeconId, TertiId, PaidAmnt, PaidFee, PayTime, PayRef)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?. ?, ?, ?, ?)
        RETURNING Id
        """,
        (p.req_id, p.crete_time, p.status, p.status_time, p.error_code, p.error_str, p.retry_cnt, p.fail_time, p.secon_id, p.terti_id, p.paid_amnt, p.paid_fee, p.pay_time, p.pay_ref))
    rows = cursor.fetchall()
    if len(rows) >= 1:
        row = rows[0]
        if len(row) >= 1:
            return row[0]
    raise Exception(f"ERROR Could not insert payment {p.req_id}")
*/

// Return Id
pub fn payment_update_or_insert_nocommit(
    conn: &Transaction,
    p: &Payment,
) -> Result<u32, Box<dyn Error>> {
    let _ = conn.execute(
        "UPDATE PAYMENT \
        SET ReqId = ?1, CreateTime = ?2, Status = ?3, StatusTime = ?4, ErrorCode = ?5, ErrorStr = ?6, RetryCnt = ?7, FailTime = ?8, SeconId = ?9, TertiId = ?10, PaidAmnt = ?11, PaidFee = ?12, PayTime = ?13, PayRef = ?14 \
        WHERE Id = ?15",
        (p.req_id, p.create_time, p.status, p.status_time, p.error_code, &p.error_str, p.retry_cnt, p.fail_time, &p.secon_id, &p.terti_id, p.paid_amnt, p.paid_fee, p.pay_time, &p.pay_ref, p.id))?;

    let mut stmt = conn.prepare("SELECT Id FROM PAYMENT WHERE Id = ?1")?;
    if let Ok(id) = stmt.query_one((p.id,), |row| row.get::<_, u32>(0)) {
        Ok(id)
    } else {
        // Not present
        let mut stmt = conn.prepare(
            "INSERT INTO PAYMENT \
            (ReqId, CreateTime, Status, StatusTime, ErrorCode, ErrorStr, RetryCnt, FailTime, SeconId, TertiId, PaidAmnt, PaidFee, PayTime, PayRef) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) \
            RETURNING Id")?;
        if let Ok(id) = stmt.query_one(
            (
                p.req_id,
                p.create_time,
                p.status,
                p.status_time,
                p.error_code,
                &p.error_str,
                p.retry_cnt,
                p.fail_time,
                &p.secon_id,
                &p.terti_id,
                p.paid_amnt,
                p.paid_fee,
                p.pay_time,
                &p.pay_ref,
            ),
            |row| row.get::<_, u32>(0),
        ) {
            Ok(id)
        } else {
            Err(format!("Could not insert into payment, {} {}", p.id, p.req_id).into())
        }
    }
}

/// Get the total paid amount to a miner,
/// successful ones and also including request-only, NotTried, InProgress and NonfinalFailure
/// (excluding FinalFailure)
/// Uses PAYREQ and PAYMENT
pub fn payment_get_total_paid_to_miner(
    conn: &Connection,
    miner_id: u32,
) -> Result<u64, Box<dyn Error>> {
    // // Debug
    // if False:
    //     cursor.execute("""
    //         SELECT PAYREQ.MinerId, PAYREQ.Id, PAYMENT.ReqId, PAYMENT.PaidAmnt, PAYMENT.Status
    //         FROM PAYREQ
    //         LEFT OUTER JOIN PAYMENT
    //         ON PAYREQ.Id = PAYMENT.ReqId
    //         WHERE PAYREQ.MinerId = ?
    //         AND (PAYMENT.Status IS NULL OR PAYMENT.Status != 4)
    //     """, (miner_id,))
    //     rows = cursor.fetchall()
    //     print(f"QQQ {rows}")

    let mut stmt = conn.prepare(
        "SELECT SUM(PAYMENT.PaidAmnt) \
        FROM PAYREQ \
        LEFT OUTER JOIN PAYMENT \
        ON PAYREQ.Id = PAYMENT.ReqId \
        WHERE PAYREQ.MinerId = ?1 \
        AND (PAYMENT.Status IS NULL OR PAYMENT.Status != 4)",
    )?;
    let sum = stmt.query_one((miner_id,), |row| Ok(row.get::<_, u64>(0).unwrap_or(0)))?;
    //println!("{}", sum);
    Ok(sum)
}

/*
# def payment_get_latest_update_time(cursor: sqlite3.Cursor) -> int:
#     cursor.execute("""
#         SELECT StatusTime
#         FROM PAYMENT
#         ORDER BY StatusTime DESC
#         LIMIT 1
#     """)
#     rows = cursor.fetchall()
#     print(f"QQQ {rows}")
#     if len(rows) >= 1:
#         if len(rows[0]) >= 1:
#             return rows[0][0]
#     return None
*/

// Get all payments updated after a certain time
// Time comparison is strict
pub fn payment_get_all_after_time(
    conn: &Connection,
    time: u32,
) -> Result<Vec<(PayRequest, Payment)>, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT \
            PAYREQ.Id, PAYREQ.MinerId, PAYREQ.ReqAmnt, PAYREQ.PayMethod, PAYREQ.PriId, PAYREQ.ReqTime, \
            PAYMENT.Id, PAYMENT.ReqId, PAYMENT.CreateTime, PAYMENT.Status, PAYMENT.StatusTime, PAYMENT.ErrorCode, PAYMENT.ErrorStr, PAYMENT.RetryCnt, PAYMENT.FailTime, PAYMENT.SeconId, PAYMENT.TertiId, PAYMENT.PaidAmnt, PAYMENT.PaidFee, PAYMENT.PayTime, PAYMENT.PayRef \
            FROM PAYMENT \
            INNER JOIN PAYREQ ON PAYMENT.ReqId = PAYREQ.Id \
            WHERE PAYMENT.StatusTime > ?1 \
            ORDER BY PAYMENT.StatusTime ASC")?;
    let res = stmt
        .query_map((time,), |row| _payreq_and_pay_from_raw(row))?
        .filter(|res| res.is_ok())
        .map(|res| res.unwrap())
        .collect::<Vec<(PayRequest, Payment)>>();
    Ok(res)
}

// Get all payments updated after a certain time, for a user (miner)
// Time comparison is strict
pub fn payment_get_all_after_time_user(
    conn: &Connection,
    time: u32,
    user_id: u32,
) -> Result<Vec<(PayRequest, Payment)>, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT \
            PAYREQ.Id, PAYREQ.MinerId, PAYREQ.ReqAmnt, PAYREQ.PayMethod, PAYREQ.PriId, PAYREQ.ReqTime, \
            PAYMENT.Id, PAYMENT.ReqId, PAYMENT.CreateTime, PAYMENT.Status, PAYMENT.StatusTime, PAYMENT.ErrorCode, PAYMENT.ErrorStr, PAYMENT.RetryCnt, PAYMENT.FailTime, PAYMENT.SeconId, PAYMENT.TertiId, PAYMENT.PaidAmnt, PAYMENT.PaidFee, PAYMENT.PayTime, PAYMENT.PayRef \
            FROM PAYMENT \
            INNER JOIN PAYREQ ON PAYMENT.ReqId = PAYREQ.Id \
            WHERE PAYMENT.StatusTime > ?1 AND PAYREQ.MinerId == ?2 \
            ORDER BY PAYMENT.StatusTime ASC")?;
    let res = stmt
        .query_map((time, user_id), |row| _payreq_and_pay_from_raw(row))?
        .filter(|res| res.is_ok())
        .map(|res| res.unwrap())
        .collect::<Vec<(PayRequest, Payment)>>();
    Ok(res)
}

// Get all-time payments sum. Only successful payments are included
pub fn payment_get_total_amount(conn: &Connection) -> Result<(u64, u64), Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT SUM(PAYMENT.PaidAmnt), SUM(PAYMENT.PaidFee) \
        FROM PAYMENT \
        WHERE PAYMENT.Status == 2",
    )?;
    let mut rows = stmt.query(())?;
    if let Some(row) = rows.next()? {
        Ok((
            row.get::<_, u64>(0).unwrap_or(0),
            row.get::<_, u64>(1).unwrap_or(0),
        ))
    } else {
        Ok((0, 0))
    }
}

// Get all-time payments sum for a user (miner): (paid amount, paid fee), Msat.
// Only successful payments are included
pub fn payment_get_total_amount_for_user(
    conn: &Connection,
    user_id: u32,
) -> Result<(u64, u64), Box<dyn Error>> {
    let res = conn.query_row(
        "SELECT SUM(PAYMENT.PaidAmnt), SUM(PAYMENT.PaidFee) \
        FROM PAYMENT \
        INNER JOIN PAYREQ ON PAYMENT.ReqId = PAYREQ.Id \
        WHERE PAYMENT.Status == 2 \
        AND PAYREQ.MinerId == ?1",
        (user_id,),
        |row| {
            Ok((
                row.get::<_, Option<u64>>(0)?.unwrap_or(0),
                row.get::<_, Option<u64>>(1)?.unwrap_or(0),
            ))
        },
    )?;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common_db::get_current_db_version_opt;
    use crate::pools::POOL_OCEAN;
    use rusqlite::Connection;

    fn create_test_db(conn: &Connection) -> Result<(), Box<dyn Error>> {
        // Create an empty database, latest version
        db_setup_latest(conn)?;
        Ok(())
    }

    fn work_column_names(conn: &Connection) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('WORK')")?;
        let names = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(names)
    }

    /// Insert a work item into a v5 DB, with the given Payed columns
    fn insert_work_v5(
        conn: &Connection,
        time_add: u32,
        payed: u64,
        payed_ref: &str,
    ) -> Result<(), Box<dyn Error>> {
        conn.execute(
            "INSERT INTO WORK (UNameO, UNameOWrkr, UNameU, UNameUWrkr, TDiff, TimeAdd, \
                Payed, PayedTime, PayedRef, Committed, CommitBlocks, CommitFirstTime, CommitNextTime, Estimate) \
                VALUES (1, 2, 3, 4, 100, ?1, ?2, 0, ?3, 5, 1, 7, 8, 9)",
            rusqlite::params![time_add, payed, payed_ref],
        )?;
        Ok(())
    }

    #[test]
    fn test_update_5_6_drops_payed_columns() -> Result<(), Box<dyn Error>> {
        let conn = Connection::open_in_memory()?;
        db_setup_from_to(&conn, Some(0), Some(5))?;
        assert!(work_column_names(&conn)?.contains(&"PayedRef".to_string()));
        insert_work_v5(&conn, 1000, 0, "")?;
        insert_work_v5(&conn, 2000, 0, "")?;

        db_setup_from_to(&conn, Some(5), Some(6))?;
        assert_eq!(get_current_db_version_opt(&conn)?, Some(6));
        let cols = work_column_names(&conn)?;
        for c in ["Payed", "PayedTime", "PayedRef"] {
            assert!(!cols.contains(&c.to_string()), "{c} still present");
        }
        // The rest of the data is intact
        // (direct query: the current queries need the latest schema)
        let mut stmt = conn.prepare(
            "SELECT UNameO, UNameOWrkr, UNameU, UNameUWrkr, TDiff, TimeAdd, \
                Committed, CommitBlocks, CommitFirstTime, CommitNextTime, Estimate \
                FROM WORK ORDER BY Id",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((0..11)
                    .map(|i| row.get::<_, i64>(i))
                    .collect::<Result<Vec<i64>, _>>()?)
            })?
            .collect::<Result<Vec<Vec<i64>>, _>>()?;
        assert_eq!(
            rows,
            vec![
                vec![1, 2, 3, 4, 100, 1000, 5, 1, 7, 8, 9],
                vec![1, 2, 3, 4, 100, 2000, 5, 1, 7, 8, 9],
            ]
        );

        // And readable by the queries, after updating to the latest
        db_setup_from_to(&conn, Some(6), None)?;
        let all = work_get_all(&conn, 0)?;
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].time_add, 1000.0);
        assert_eq!(all[0].estimate, 9);
        Ok(())
    }

    #[test]
    fn test_update_5_6_refuses_if_payed_used() -> Result<(), Box<dyn Error>> {
        let conn = Connection::open_in_memory()?;
        db_setup_from_to(&conn, Some(0), Some(5))?;
        insert_work_v5(&conn, 1000, 0, "")?;
        insert_work_v5(&conn, 2000, 0, "ref123")?;

        assert!(db_setup_from_to(&conn, Some(5), Some(6)).is_err());
        // Nothing changed
        assert_eq!(get_current_db_version_opt(&conn)?, Some(5));
        assert!(work_column_names(&conn)?.contains(&"PayedRef".to_string()));
        Ok(())
    }

    fn column_names(conn: &Connection, table: &str) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
        let names = stmt
            .query_map([table], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(names)
    }

    #[test]
    fn test_update_6_7_adds_pool_default_1() -> Result<(), Box<dyn Error>> {
        let conn = Connection::open_in_memory()?;
        db_setup_from_to(&conn, Some(0), Some(6))?;
        assert!(!column_names(&conn, "WORK")?.contains(&"USPool".to_string()));
        assert!(!column_names(&conn, "PC_BLOCK")?.contains(&"USPool".to_string()));
        // Existing rows, inserted without pool
        conn.execute(
            "INSERT INTO WORK (UNameO, UNameOWrkr, UNameU, UNameUWrkr, TDiff, TimeAdd, \
                Committed, CommitBlocks, CommitFirstTime, CommitNextTime, Estimate) \
                VALUES (1, 2, 3, 4, 100, 1000, 0, 0, 0, 0, 0)",
            [],
        )?;
        conn.execute(
            "INSERT INTO PC_BLOCK (Time, BlockHash, Earning, PoolFee, TimeAddedFirst, TimeUpdated, AccTotalDiff) \
                VALUES (1500, 'hash1', 1000, 10, 1500, 1500, 0)",
            [],
        )?;

        db_setup_from_to(&conn, Some(6), Some(7))?;
        assert_eq!(get_current_db_version_opt(&conn)?, Some(7));
        let work = work_get_all(&conn, 0)?;
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].pool, POOL_OCEAN);
        let blocks = block_get_new_blocks(&conn, 0)?;
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].pool, POOL_OCEAN);
        assert_eq!(blocks[0].block_hash, "hash1");
        Ok(())
    }

    #[test]
    fn test_block_insert_read_back() -> Result<(), Box<dyn Error>> {
        let mut conn = Connection::open_in_memory()?;
        create_test_db(&conn)?;
        let tx = conn.transaction()?;
        block_insert(
            &tx,
            &Block::new(1000, "h1".to_string(), 500, 10, 7, POOL_OCEAN),
            1001,
        )?;
        block_insert(
            &tx,
            &Block::new(2000, "h2".to_string(), 600, 20, 8, 2),
            2001,
        )?;
        tx.commit()?;

        let blocks = block_get_new_blocks(&conn, 0)?;
        assert_eq!(blocks.len(), 2);
        assert_eq!(
            (
                blocks[0].time,
                blocks[0].block_hash.as_str(),
                blocks[0].earned_sats,
                blocks[0].pool_fee,
                blocks[0].acc_total_diff,
                blocks[0].pool
            ),
            (1000, "h1", 500, 10, 7, POOL_OCEAN)
        );
        assert_eq!(
            (
                blocks[1].time,
                blocks[1].block_hash.as_str(),
                blocks[1].earned_sats,
                blocks[1].pool_fee,
                blocks[1].acc_total_diff,
                blocks[1].pool
            ),
            (2000, "h2", 600, 20, 8, 2)
        );
        assert_eq!(block_get_new_blocks(&conn, 1000)?.len(), 1);
        Ok(())
    }

    #[test]
    fn test_work_insert_read_back() -> Result<(), Box<dyn Error>> {
        let mut conn = Connection::open_in_memory()?;
        create_test_db(&conn)?;
        let tx = conn.transaction()?;
        let w = Work::new(
            0,
            "user1".to_string(),
            "wo".to_string(),
            "upstream".to_string(),
            "uw".to_string(),
            0,
            0,
            0,
            0,
            131072,
            2,
            1234.5,
            11,
            2,
            33,
            44,
            55,
        );
        let _ = insert_work_struct_nocommit(&tx, w)?;
        tx.commit()?;

        let all = work_get_all(&conn, 0)?;
        assert_eq!(all.len(), 1);
        let r = &all[0];
        assert_eq!(r.tdiff, 131072);
        assert_eq!(r.pool, 2);
        assert_eq!(r.time_add, 1234.5);
        assert_eq!(r.committed, 11);
        assert_eq!(r.commit_blocks, 2);
        assert_eq!(r.commit_first_time, 33);
        assert_eq!(r.commit_next_time, 44);
        assert_eq!(r.estimate, 55);
        Ok(())
    }

    #[test]
    fn test_setup_latest_version() -> Result<(), Box<dyn Error>> {
        let conn = Connection::open_in_memory()?;
        db_setup_latest(&conn)?;
        assert_eq!(get_current_db_version_opt(&conn)?, Some(LATEST_DB_VERSION));
        Ok(())
    }

    #[test]
    fn test_status() -> Result<(), Box<dyn Error>> {
        let mut conn = Connection::open_in_memory()?;
        create_test_db(&conn)?;

        {
            // get values
            let (
                last_workitem_retrvd,
                last_block_retrvd,
                last_block_procd,
                last_payment_procd,
                last_workitem_time_retrvd,
            ) = get_status(&conn).unwrap();
            assert_eq!(last_workitem_retrvd, -1);
            assert_eq!(last_workitem_time_retrvd, 0);
            assert_eq!(last_block_retrvd, 0);
            assert_eq!(last_block_procd, 0);
            assert_eq!(last_payment_procd, 0);
        }
        let tx = conn.transaction().unwrap();
        let _ = set_status_last_workitem_retrvd(&tx, 4, 3000).unwrap();
        {
            // get values
            let (last_workitem_retrvd, _, _, _, last_workitem_time_retrvd) =
                get_status(&tx).unwrap();
            assert_eq!(last_workitem_retrvd, 4);
            assert_eq!(last_workitem_time_retrvd, 3000);
        }

        Ok(())
    }

    /// Insert a work item, with the given user/worker names, difficulty and time
    fn insert_test_work(
        tx: &Transaction,
        uname_o: &str,
        uname_u_wrkr: &str,
        tdiff: u32,
        time_add: f64,
    ) -> Result<(), Box<dyn Error>> {
        let w = Work::new(
            0,
            uname_o.to_string(),
            "wo".to_string(),
            "upstream".to_string(),
            uname_u_wrkr.to_string(),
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
        let _ = insert_work_struct_nocommit(tx, w)?;
        Ok(())
    }

    /// Test DB with work items of 2 users:
    /// user1: 2 items (devices w1, w2), at 1000 and 2000; user2: 1 item (device w3), at 1500
    fn create_test_db_with_work(conn: &mut Connection) -> Result<(), Box<dyn Error>> {
        create_test_db(conn)?;
        let tx = conn.transaction()?;
        insert_test_work(&tx, "user1", "w1", 100, 1000.5)?;
        insert_test_work(&tx, "user2", "w3", 1000, 1500.0)?;
        insert_test_work(&tx, "user1", "w2", 200, 2000.0)?;
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn test_work_recent() -> Result<(), Box<dyn Error>> {
        let mut conn = Connection::open_in_memory()?;
        create_test_db(&conn)?;
        assert!(work_get_recent(&conn)?.is_none());

        let tx = conn.transaction()?;
        insert_test_work(&tx, "user1", "w1", 100, 1000.5)?;
        insert_test_work(&tx, "user2", "w3", 1000, 1500.0)?;
        insert_test_work(&tx, "user1", "w2", 200, 2000.0)?;
        tx.commit()?;
        let user1 = userlookup_get_id(&conn, "user1")?.unwrap();
        let user2 = userlookup_get_id(&conn, "user2")?.unwrap();

        let recent = work_get_recent(&conn)?.unwrap();
        assert_eq!(recent.time_add, 2000.0);
        assert_eq!(recent.uname_o_id, user1);
        let recent2 = work_get_user_recent(&conn, user2)?.unwrap();
        assert_eq!(recent2.time_add, 1500.0);
        assert_eq!(recent2.tdiff, 1000);
        assert!(work_get_user_recent(&conn, 999)?.is_none());
        Ok(())
    }

    #[test]
    fn test_work_aggregates_period() -> Result<(), Box<dyn Error>> {
        let mut conn = Connection::open_in_memory()?;
        create_test_db_with_work(&mut conn)?;
        let user1 = userlookup_get_id(&conn, "user1")?.unwrap();

        // all
        assert_eq!(work_count_period(&conn, 0, 3000)?, 3);
        assert_eq!(work_total_diff_period(&conn, 0, 3000)?, 1300);
        assert_eq!(work_user_count_period(&conn, 0, 3000)?, 2);
        assert_eq!(work_device_count_period(&conn, 0, 3000)?, 3);
        // period: start inclusive, end exclusive
        assert_eq!(work_count_period(&conn, 1500, 2000)?, 1);
        assert_eq!(work_total_diff_period(&conn, 1500, 2000)?, 1000);
        // empty period: SUM is 0, not an error
        assert_eq!(work_count_period(&conn, 5000, 6000)?, 0);
        assert_eq!(work_total_diff_period(&conn, 5000, 6000)?, 0);

        // user
        assert_eq!(work_count_user_period(&conn, user1, 0, 3000)?, 2);
        assert_eq!(work_total_diff_user_period(&conn, user1, 0, 3000)?, 300);
        assert_eq!(work_device_count_user_period(&conn, user1, 0, 3000)?, 2);
        assert_eq!(work_count_user_period(&conn, user1, 1500, 3000)?, 1);
        assert_eq!(work_total_diff_user_period(&conn, 999, 0, 3000)?, 0);
        Ok(())
    }

    #[test]
    fn test_work_users_in_period() -> Result<(), Box<dyn Error>> {
        let mut conn = Connection::open_in_memory()?;
        create_test_db_with_work(&mut conn)?;

        let users = work_users_in_period(&conn, 0, 3000, 7)?;
        assert_eq!(
            users,
            vec![
                (Some("user2".to_string()), 1000),
                (Some("user1".to_string()), 300)
            ]
        );
        assert_eq!(work_users_in_period(&conn, 0, 3000, 1)?.len(), 1);
        assert_eq!(work_users_in_period(&conn, 5000, 6000, 7)?.len(), 0);
        Ok(())
    }

    #[test]
    fn test_payments_for_user() -> Result<(), Box<dyn Error>> {
        let mut conn = Connection::open_in_memory()?;
        create_test_db(&conn)?;
        let tx = conn.transaction()?;
        // user 11: one successful (at 100) and one failed (at 200) payment; user 12: one successful (at 300)
        for (miner_id, status, status_time, paid) in
            [(11, 2, 100, 5000), (11, 4, 200, 0), (12, 2, 300, 7000)]
        {
            let pr = PayRequest::new(
                -1,
                miner_id,
                paid,
                "NOLN".to_string(),
                "npub1".to_string(),
                status_time,
            );
            let req_id = payreq_insert_nocommit(&tx, &pr)? as i32;
            let p = Payment::new(
                -1,
                req_id,
                status_time,
                status,
                status_time,
                0,
                "".to_string(),
                0,
                0,
                "".to_string(),
                "".to_string(),
                paid,
                if paid > 0 { 10 } else { 0 },
                status_time,
                "".to_string(),
            );
            let _ = payment_update_or_insert_nocommit(&tx, &p)?;
        }
        tx.commit()?;

        assert_eq!(payment_get_total_amount(&conn)?, (12000, 20));
        assert_eq!(payment_get_total_amount_for_user(&conn, 11)?, (5000, 10));
        assert_eq!(payment_get_total_amount_for_user(&conn, 12)?, (7000, 10));
        // no payments: 0, not an error
        assert_eq!(payment_get_total_amount_for_user(&conn, 99)?, (0, 0));

        let p11 = payment_get_all_after_time_user(&conn, 0, 11)?;
        assert_eq!(p11.len(), 2);
        assert_eq!(p11[0].1.status, 2);
        assert_eq!(p11[1].1.status, 4);
        // time comparison is strict
        assert_eq!(payment_get_all_after_time_user(&conn, 100, 11)?.len(), 1);
        assert_eq!(payment_get_all_after_time_user(&conn, 0, 99)?.len(), 0);
        assert_eq!(payment_get_all_after_time(&conn, 0)?.len(), 3);
        Ok(())
    }
}
