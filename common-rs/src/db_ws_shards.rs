//! Time-based shards of the workstat (work item) DB.
//!
//! Instead of one ever-growing DB, work items are stored in a separate DB file for every
//! `SHARD_PERIOD_SECS` period: `workstat_<period_start>.db`, where period_start is the item's
//! TimeAdd rounded down to a multiple of the period (e.g. `workstat_1778000000.db`).
//!
//! - All shards have the same schema (same version); a schema upgrade upgrades all of them.
//! - Each shard is self-contained (has its own user tables).
//! - WORK Ids are global: each new shard continues after the last Id of the previous one,
//!   so a reader can use a single (Id, time) cursor across shards.
//! - Only the newest shard is written; once a newer one exists, older shards are not modified.
//! - The writer never goes back in time (TimeAdd is clamped to the last one), so Ids and
//!   TimeAdd are both increasing across shards.
//! - A new shard is created under a temporary name and renamed when ready, so readers never
//!   see a half-initialized shard.
//!
//! The legacy, non-sharded DB (`workstat.db`), if present, is kept as it is, and is treated as
//! an exception: it is the oldest DB of the set, holding all items before the first shard.
//! It is never written (only read), the first shard continues after its last Id.
//! It has the same schema as the shards; only a schema upgrade would modify it
//! (together with all the shards).

use crate::common_db::ensure_db_version;
use crate::db_ws::{
    LATEST_DB_VERSION, db_setup_from_to, db_setup_latest, get_all_work_limit, get_db_version,
    get_last_work_id, get_last_work_time, get_work_after_id, get_work_count,
    insert_work_fullname_at, set_last_work_id,
};
use crate::dto_ws::Work;

use rusqlite::{Connection, OpenFlags};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The time period covered by one shard, in seconds (~11.6 days).
/// Don't change it: existing shards are located by it.
pub const SHARD_PERIOD_SECS: u64 = 1_000_000;

const SHARD_PREFIX: &str = "workstat_";
const SHARD_SUFFIX: &str = ".db";
/// Prefix of a shard file under construction
const SHARD_TMP_PREFIX: &str = "_new_";
/// The name of the legacy, non-sharded DB
pub const LEGACY_DB_FILE: &str = "workstat.db";

/// A DB of the set: the legacy DB, or a shard (with its period start)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkDb {
    Legacy,
    Shard(u64),
}

impl WorkDb {
    pub fn file_name(&self) -> String {
        match self {
            WorkDb::Legacy => LEGACY_DB_FILE.to_string(),
            WorkDb::Shard(start) => shard_file_name(*start),
        }
    }
}

/// The start of the shard period containing the given time
pub fn shard_start(time: f64) -> u64 {
    let t = if time > 0.0 { time.floor() as u64 } else { 0 };
    t - t % SHARD_PERIOD_SECS
}

/// The file name of the shard with the given period start
pub fn shard_file_name(start: u64) -> String {
    format!("{SHARD_PREFIX}{start}{SHARD_SUFFIX}")
}

/// Parse a shard file name, returns the period start
fn parse_shard_file_name(name: &str) -> Option<u64> {
    let digits = name
        .strip_prefix(SHARD_PREFIX)?
        .strip_suffix(SHARD_SUFFIX)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let start = digits.parse::<u64>().ok()?;
    if start % SHARD_PERIOD_SECS != 0 {
        return None;
    }
    Some(start)
}

fn now_secs_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// The set of work DBs in a directory: the shards, plus the legacy DB if present.
/// Used for reading; see ShardWriter for writing.
#[derive(Clone, Debug)]
pub struct WorkShards {
    dir: PathBuf,
}

impl WorkShards {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn shard_path(&self, start: u64) -> PathBuf {
        self.dir.join(shard_file_name(start))
    }

    fn shard_tmp_path(&self, start: u64) -> PathBuf {
        self.dir
            .join(SHARD_TMP_PREFIX.to_string() + &shard_file_name(start))
    }

    /// The legacy (non-sharded) DB file in the directory
    pub fn legacy_db_path(&self) -> PathBuf {
        self.dir.join(LEGACY_DB_FILE)
    }

    pub fn legacy_exists(&self) -> Result<bool, Box<dyn Error>> {
        Ok(fs::exists(self.legacy_db_path())?)
    }

    pub fn db_path(&self, db: WorkDb) -> PathBuf {
        match db {
            WorkDb::Legacy => self.legacy_db_path(),
            WorkDb::Shard(start) => self.shard_path(start),
        }
    }

    /// The period starts of the existing shards, in increasing order (without the legacy DB)
    pub fn list_shards(&self) -> Result<Vec<u64>, Box<dyn Error>> {
        let mut starts = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            if let Some(start) = entry.file_name().to_str().and_then(parse_shard_file_name) {
                starts.push(start);
            }
        }
        starts.sort_unstable();
        Ok(starts)
    }

    /// All the DBs, oldest first: the legacy DB (if present), then the shards
    pub fn list_dbs(&self) -> Result<Vec<WorkDb>, Box<dyn Error>> {
        let mut dbs = Vec::new();
        if self.legacy_exists()? {
            dbs.push(WorkDb::Legacy);
        }
        dbs.extend(self.list_shards()?.into_iter().map(WorkDb::Shard));
        Ok(dbs)
    }

    /// The DBs that may contain items at or after the given time, oldest first.
    /// The legacy DB holds items up to the creation of the first shard, so it is included
    /// if there are no shards, or if the time is not after the first shard's period.
    fn list_dbs_from_time(&self, start_time: u32) -> Result<Vec<WorkDb>, Box<dyn Error>> {
        let first = shard_start(start_time as f64);
        let shards = self.list_shards()?;
        let mut dbs = Vec::new();
        if self.legacy_exists()? && shards.first().is_none_or(|s| first <= *s) {
            dbs.push(WorkDb::Legacy);
        }
        dbs.extend(
            shards
                .into_iter()
                .filter(|s| *s >= first)
                .map(WorkDb::Shard),
        );
        Ok(dbs)
    }

    /// Open a DB read-only. The legacy DB is only ever opened read-only.
    fn open_ro(&self, db: WorkDb) -> Result<Connection, Box<dyn Error>> {
        Ok(Connection::open_with_flags(
            self.db_path(db),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?)
    }

    /// Get the work items after a cursor, across the DBs, in increasing Id order.
    /// - start_id: Start after this ID, exclusive
    /// - start_time: Start at this time, inclusive
    /// - limit: limit the number of entries returned (0=unlimited)
    pub fn get_work_after_id(
        &self,
        start_id: i32,
        start_time: u32,
        limit: u32,
    ) -> Result<Vec<Work>, Box<dyn Error>> {
        let dbs = self.list_dbs_from_time(start_time)?;

        // Read the newest DB first, then the older ones. The writer finishes a shard before
        // starting the next one, so if an item is seen in a newer shard, all items of the older
        // ones have already been written, and are seen when reading them afterwards.
        // (Reading oldest first could miss an item added to the older shard in between.)
        let mut per_db = Vec::with_capacity(dbs.len());
        for db in dbs.iter().rev() {
            let conn = self.open_ro(*db)?;
            per_db.push(get_work_after_id(&conn, start_id, start_time, 0)?);
        }
        let mut res: Vec<Work> = per_db.into_iter().rev().flatten().collect();
        // Limit applied at the end; returning fewer only advances the reader's cursor less
        if limit > 0 {
            res.truncate(limit as usize);
        }
        Ok(res)
    }

    /// The total number of work items in all DBs
    pub fn get_work_count(&self) -> Result<u64, Box<dyn Error>> {
        let mut cnt = 0u64;
        for db in self.list_dbs()? {
            let conn = self.open_ro(db)?;
            cnt += get_work_count(&conn)? as u64;
        }
        Ok(cnt)
    }

    /// The most recent work items, newest first (limit 0: all)
    pub fn get_all_work_limit(&self, limit: u32) -> Result<Vec<Work>, Box<dyn Error>> {
        let mut res = Vec::new();
        for db in self.list_dbs()?.into_iter().rev() {
            let remaining = if limit == 0 {
                0
            } else {
                let remaining = limit.saturating_sub(res.len() as u32);
                if remaining == 0 {
                    break;
                }
                remaining
            };
            let conn = self.open_ro(db)?;
            res.extend(get_all_work_limit(&conn, remaining)?);
        }
        Ok(res)
    }

    /// The schema versions of all DBs (legacy included), oldest first
    pub fn get_versions(&self) -> Result<Vec<(WorkDb, u8)>, Box<dyn Error>> {
        let mut res = Vec::new();
        for db in self.list_dbs()? {
            let conn = self.open_ro(db)?;
            res.push((db, get_db_version(&conn)?));
        }
        Ok(res)
    }

    /// Check that all DBs (legacy included) have the expected schema version
    pub fn ensure_all_versions(&self, expected_ver: u8) -> Result<(), Box<dyn Error>> {
        for db in self.list_dbs()? {
            let conn = self.open_ro(db)?;
            ensure_db_version(&conn, expected_ver)
                .map_err(|e| format!("DB {}: {e}", db.file_name()))?;
        }
        Ok(())
    }

    /// Upgrade all DBs (the legacy DB included) from version vfrom to vto, as they all have the
    /// same schema. All DBs must be on vfrom (checked before modifying any). Each DB is upgraded
    /// separately; on an error in one, the ones before it are already upgraded, and the rest
    /// are untouched. Returns the number of DBs upgraded.
    pub fn upgrade_all(&self, vfrom: u8, vto: u8) -> Result<usize, Box<dyn Error>> {
        if vfrom == 0 {
            return Err("Shards are created automatically, there is nothing to create".into());
        }
        if vfrom >= vto || vto > LATEST_DB_VERSION {
            return Err(format!(
                "Invalid DB update versions, v{vfrom} -> v{vto} (latest v{LATEST_DB_VERSION})"
            )
            .into());
        }
        let versions = self.get_versions()?;
        for (db, ver) in &versions {
            if *ver != vfrom {
                return Err(format!(
                    "DB {} is on v{ver}, expected v{vfrom}; no DB was modified",
                    db.file_name()
                )
                .into());
            }
        }
        for (db, _) in &versions {
            let conn = Connection::open(self.db_path(*db))?;
            db_setup_from_to(&conn, vfrom, vto)
                .map_err(|e| format!("DB {}: {e}", db.file_name()))?;
        }
        Ok(versions.len())
    }

    /// Create a new, empty shard (latest schema), with its Ids continuing after last_id.
    /// Created under a temporary name, then renamed. Errors if the shard exists already.
    fn create_shard(&self, start: u64, last_id: i64) -> Result<(), Box<dyn Error>> {
        let path = self.shard_path(start);
        if fs::exists(&path)? {
            return Err(format!("Shard exists already, {}", path.display()).into());
        }
        let tmp_path = self.shard_tmp_path(start);
        if fs::exists(&tmp_path)? {
            fs::remove_file(&tmp_path)?;
        }
        {
            let conn = Connection::open(&tmp_path)?;
            db_setup_latest(&conn)?;
            set_last_work_id(&conn, last_id)?;
            conn.close().map_err(|(_, e)| e)?;
        }
        fs::rename(&tmp_path, &path)?;
        Ok(())
    }
}

/// Writes work items into the shards: always into the newest shard, creating a new shard
/// when the period changes. Never writes the legacy DB. There should be only one writer for
/// a directory.
pub struct ShardWriter {
    shards: WorkShards,
    /// The current (newest) shard: period start and connection
    current: Option<(u64, Connection)>,
    /// The last used WORK Id
    last_id: i64,
    /// The last TimeAdd written; new items are never earlier than this
    last_time: f64,
}

impl ShardWriter {
    /// Open the shards in a directory for writing. All DBs must be on the latest version.
    /// If there are no shards yet, but there is a legacy DB, the first shard continues after it.
    pub fn open(shards: WorkShards) -> Result<Self, Box<dyn Error>> {
        shards.ensure_all_versions(LATEST_DB_VERSION)?;
        let mut writer = Self {
            shards,
            current: None,
            last_id: 0,
            last_time: 0.0,
        };
        if let Some(start) = writer.shards.list_shards()?.last().copied() {
            let conn = Connection::open(writer.shards.shard_path(start))?;
            writer.last_id = get_last_work_id(&conn)?;
            writer.last_time = get_last_work_time(&conn)?.unwrap_or(start as f64);
            writer.current = Some((start, conn));
        } else if writer.shards.legacy_exists()? {
            // Read-only, the legacy DB is not modified
            let conn = writer.shards.open_ro(WorkDb::Legacy)?;
            writer.last_id = get_last_work_id(&conn)?;
            writer.last_time = get_last_work_time(&conn)?.unwrap_or(0.0);
        }
        Ok(writer)
    }

    pub fn shards(&self) -> &WorkShards {
        &self.shards
    }

    /// The last used WORK Id
    pub fn last_id(&self) -> i64 {
        self.last_id
    }

    /// Insert a work item, with the current time. Returns the WORK Id.
    pub fn insert_work_fullname(
        &mut self,
        uname_o: &str,
        uname_u: &str,
        tdiff: u32,
        pool: u8,
    ) -> Result<i64, Box<dyn Error>> {
        self.insert_work_fullname_at(uname_o, uname_u, tdiff, pool, now_secs_f64())
    }

    /// Insert a work item, with the given time (clamped to be not earlier than the last one).
    /// Returns the WORK Id.
    pub fn insert_work_fullname_at(
        &mut self,
        uname_o: &str,
        uname_u: &str,
        tdiff: u32,
        pool: u8,
        time: f64,
    ) -> Result<i64, Box<dyn Error>> {
        let time_add = time.max(self.last_time);
        let conn = self.conn_for_time(time_add)?;
        let id = insert_work_fullname_at(conn, uname_o, uname_u, tdiff, pool, time_add)?;
        self.last_id = id;
        self.last_time = time_add;
        Ok(id)
    }

    /// The connection of the shard for the given time, creating a new shard if needed.
    /// time must not be earlier than last_time.
    fn conn_for_time(&mut self, time: f64) -> Result<&Connection, Box<dyn Error>> {
        let start = shard_start(time);
        let is_current = matches!(&self.current, Some((s, _)) if *s == start);
        if !is_current {
            // Close the previous shard first; it is not modified any more
            if let Some((_, prev)) = self.current.take() {
                let _ = prev.close();
            }
            self.shards.create_shard(start, self.last_id)?;
            println!("Created new work DB shard {}", shard_file_name(start));
            let conn = Connection::open(self.shards.shard_path(start))?;
            self.current = Some((start, conn));
        }
        match &self.current {
            Some((_, conn)) => Ok(conn),
            None => Err("No current shard".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::insert_work_fullname_at;
    use tempfile::TempDir;

    const P: f64 = SHARD_PERIOD_SECS as f64;
    const T0: f64 = 1_778_000_000.0;

    fn new_writer() -> (TempDir, ShardWriter) {
        let dir = TempDir::new().unwrap();
        let w = ShardWriter::open(WorkShards::new(dir.path())).unwrap();
        (dir, w)
    }

    fn ids(v: &[Work]) -> Vec<u32> {
        v.iter().map(|w| w.db_id).collect()
    }

    #[test]
    fn test_shard_start_and_names() {
        assert_eq!(shard_start(T0), 1_778_000_000);
        assert_eq!(shard_start(T0 + P - 0.5), 1_778_000_000);
        assert_eq!(shard_start(T0 + P), 1_779_000_000);
        assert_eq!(shard_start(-5.0), 0);
        assert_eq!(shard_file_name(1_778_000_000), "workstat_1778000000.db");
        assert_eq!(
            parse_shard_file_name("workstat_1778000000.db"),
            Some(1_778_000_000)
        );
        assert_eq!(parse_shard_file_name("workstat_1778000001.db"), None);
        assert_eq!(parse_shard_file_name("_new_workstat_1778000000.db"), None);
        assert_eq!(parse_shard_file_name("workstat_1778000000.db.bak"), None);
        assert_eq!(parse_shard_file_name("workstat.db"), None);
        assert_eq!(parse_shard_file_name("workstat_.db"), None);
        assert_eq!(parse_shard_file_name("workstat_+1000000.db"), None);
    }

    #[test]
    fn test_empty_dir() {
        let (_dir, w) = new_writer();
        let s = w.shards();
        assert!(s.list_shards().unwrap().is_empty());
        assert_eq!(s.get_work_count().unwrap(), 0);
        assert!(s.get_work_after_id(-1, 0, 0).unwrap().is_empty());
        assert!(s.get_all_work_limit(10).unwrap().is_empty());
    }

    #[test]
    fn test_write_across_shards_ids_continue() {
        let (dir, mut w) = new_writer();
        assert_eq!(
            w.insert_work_fullname_at("u1.a", "us.x", 100, 1, T0 + 10.0)
                .unwrap(),
            1
        );
        assert_eq!(
            w.insert_work_fullname_at("u2.b", "us.y", 200, 1, T0 + 20.0)
                .unwrap(),
            2
        );
        // Next period
        assert_eq!(
            w.insert_work_fullname_at("u1.a", "us.x", 300, 1, T0 + P + 1.0)
                .unwrap(),
            3
        );
        // Skip a period
        assert_eq!(
            w.insert_work_fullname_at("u3", "us", 400, 1, T0 + 3.0 * P)
                .unwrap(),
            4
        );

        let s = WorkShards::new(dir.path());
        assert_eq!(
            s.list_shards().unwrap(),
            vec![1_778_000_000, 1_779_000_000, 1_781_000_000]
        );
        assert_eq!(s.get_work_count().unwrap(), 4);
        assert_eq!(s.get_versions().unwrap().len(), 3);
        s.ensure_all_versions(LATEST_DB_VERSION).unwrap();

        let all = s.get_work_after_id(-1, 0, 0).unwrap();
        assert_eq!(ids(&all), vec![1, 2, 3, 4]);
        assert_eq!(all[0].uname_o, "u1");
        assert_eq!(all[0].uname_o_wrkr, "a");
        assert_eq!(all[2].uname_o, "u1");
        assert_eq!(all[2].tdiff, 300);

        // Cursor within the first shard
        assert_eq!(
            ids(&s.get_work_after_id(1, T0 as u32, 0).unwrap()),
            vec![2, 3, 4]
        );
        // Cursor time in a later shard: earlier shards are not considered
        assert_eq!(
            ids(&s.get_work_after_id(-1, (T0 + P) as u32, 0).unwrap()),
            vec![3, 4]
        );
        // Limit
        assert_eq!(ids(&s.get_work_after_id(1, 0, 2).unwrap()), vec![2, 3]);
        // Newest first
        assert_eq!(ids(&s.get_all_work_limit(3).unwrap()), vec![4, 3, 2]);
        assert_eq!(ids(&s.get_all_work_limit(0).unwrap()), vec![4, 3, 2, 1]);
    }

    #[test]
    fn test_writer_reopen_continues() {
        let (dir, mut w) = new_writer();
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 10.0)
            .unwrap();
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 20.0)
            .unwrap();
        drop(w);

        let mut w = ShardWriter::open(WorkShards::new(dir.path())).unwrap();
        assert_eq!(w.last_id(), 2);
        // Same shard
        assert_eq!(
            w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 30.0)
                .unwrap(),
            3
        );
        drop(w);

        // Reopen, then the next item goes to a new shard
        let mut w = ShardWriter::open(WorkShards::new(dir.path())).unwrap();
        assert_eq!(
            w.insert_work_fullname_at("u1", "us", 1, 1, T0 + P).unwrap(),
            4
        );
        assert_eq!(w.shards().list_shards().unwrap().len(), 2);
    }

    #[test]
    fn test_new_shard_without_items_keeps_seq() {
        // A shard seeded but with no items yet (e.g. writer stopped right after creating it)
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        s.create_shard(1_778_000_000, 41).unwrap();
        let mut w = ShardWriter::open(s.clone()).unwrap();
        assert_eq!(w.last_id(), 41);
        assert_eq!(
            w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 5.0)
                .unwrap(),
            42
        );
        // Not an earlier time than the shard start
        assert_eq!(
            w.insert_work_fullname_at("u1", "us", 1, 1, T0 - 100.0)
                .unwrap(),
            43
        );
        assert_eq!(s.list_shards().unwrap(), vec![1_778_000_000]);
    }

    #[test]
    fn test_clock_going_back_is_clamped() {
        let (dir, mut w) = new_writer();
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + P + 5.0)
            .unwrap();
        // Earlier time, would be the previous shard: stays in the current one, with clamped time
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 5.0)
            .unwrap();
        let s = WorkShards::new(dir.path());
        assert_eq!(s.list_shards().unwrap(), vec![1_779_000_000]);
        let all = s.get_work_after_id(-1, 0, 0).unwrap();
        assert_eq!(ids(&all), vec![1, 2]);
        assert_eq!(all[1].time_add, T0 + P + 5.0);
    }

    #[test]
    fn test_reader_sees_item_written_to_older_shard_late() {
        // The order matters: reading the newer shard first. Simulate by checking that an
        // item in the older shard is returned together with the newer ones.
        let (dir, mut w) = new_writer();
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 1.0)
            .unwrap();
        let s = WorkShards::new(dir.path());
        assert_eq!(ids(&s.get_work_after_id(-1, 0, 0).unwrap()), vec![1]);
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 2.0)
            .unwrap();
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + P + 1.0)
            .unwrap();
        assert_eq!(
            ids(&s.get_work_after_id(1, T0 as u32, 0).unwrap()),
            vec![2, 3]
        );
    }

    #[test]
    fn test_writer_ignores_tmp_files() {
        let (dir, mut w) = new_writer();
        // A stale temp file of a shard under construction
        fs::write(dir.path().join("_new_workstat_1778000000.db"), b"garbage").unwrap();
        w.insert_work_fullname_at("u1", "us", 1, 1, T0 + 1.0)
            .unwrap();
        assert_eq!(w.shards().list_shards().unwrap(), vec![1_778_000_000]);
        assert!(!fs::exists(dir.path().join("_new_workstat_1778000000.db")).unwrap());
    }

    #[test]
    fn test_upgrade_all() {
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        for start in [1_778_000_000u64, 1_779_000_000] {
            let conn = Connection::open(s.shard_path(start)).unwrap();
            db_setup_from_to(&conn, 0, 2).unwrap();
        }
        // Writer refuses old shards
        assert!(ShardWriter::open(s.clone()).is_err());
        // Wrong from version: nothing modified
        assert!(s.upgrade_all(1, 3).is_err());
        assert_eq!(
            s.get_versions().unwrap(),
            vec![
                (WorkDb::Shard(1_778_000_000), 2),
                (WorkDb::Shard(1_779_000_000), 2)
            ]
        );
        assert!(s.upgrade_all(0, 3).is_err());

        assert_eq!(s.upgrade_all(2, 3).unwrap(), 2);
        s.ensure_all_versions(3).unwrap();
        assert!(ShardWriter::open(s.clone()).is_ok());
    }

    #[test]
    fn test_upgrade_all_refuses_mixed_versions() {
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        let conn = Connection::open(s.shard_path(1_778_000_000)).unwrap();
        db_setup_from_to(&conn, 0, 2).unwrap();
        let conn = Connection::open(s.shard_path(1_779_000_000)).unwrap();
        db_setup_latest(&conn).unwrap();
        assert!(s.upgrade_all(2, 3).is_err());
        assert_eq!(
            s.get_versions().unwrap(),
            vec![
                (WorkDb::Shard(1_778_000_000), 2),
                (WorkDb::Shard(1_779_000_000), 3)
            ]
        );
    }

    fn file_hash(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap()
    }

    /// Create a legacy DB with items at the given times, returns the DB content
    fn create_legacy(s: &WorkShards, times: &[f64], last_id: i64) -> Vec<u8> {
        let conn = Connection::open(s.legacy_db_path()).unwrap();
        db_setup_latest(&conn).unwrap();
        for (i, t) in times.iter().enumerate() {
            let uname = format!("user{}.w{}", i % 2, i);
            insert_work_fullname_at(&conn, &uname, "us.x", 100 + i as u32, 1, *t).unwrap();
        }
        set_last_work_id(&conn, last_id).unwrap();
        conn.close().unwrap();
        file_hash(&s.legacy_db_path())
    }

    #[test]
    fn test_legacy_only() {
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        create_legacy(&s, &[T0 - 2.0 * P, T0 + 1.0, T0 + 2.0], 3);
        assert_eq!(s.list_dbs().unwrap(), vec![WorkDb::Legacy]);
        assert_eq!(s.get_work_count().unwrap(), 3);
        assert_eq!(ids(&s.get_work_after_id(-1, 0, 0).unwrap()), vec![1, 2, 3]);
        assert_eq!(
            ids(&s.get_work_after_id(1, T0 as u32, 0).unwrap()),
            vec![2, 3]
        );
        // No shards: legacy is read for any time
        assert_eq!(
            ids(&s.get_work_after_id(-1, (T0 + 5.0 * P) as u32, 0).unwrap()),
            Vec::<u32>::new()
        );
        assert_eq!(ids(&s.get_all_work_limit(2).unwrap()), vec![3, 2]);
    }

    #[test]
    fn test_legacy_then_shards() {
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        // Ids used past the last item (e.g. deleted rows)
        let legacy_content = create_legacy(&s, &[T0 - 2.0 * P, T0 + 1.0, T0 + 2.0], 10);

        let mut w = ShardWriter::open(s.clone()).unwrap();
        assert_eq!(w.last_id(), 10);
        // Before the legacy's last time: clamped, into the same period as the legacy's last item
        assert_eq!(w.insert_work_fullname_at("n1", "us", 1, 1, T0).unwrap(), 11);
        assert_eq!(
            w.insert_work_fullname_at("n2", "us", 1, 1, T0 + 3.0)
                .unwrap(),
            12
        );
        assert_eq!(
            w.insert_work_fullname_at("n3", "us", 1, 1, T0 + P + 1.0)
                .unwrap(),
            13
        );
        drop(w);

        assert_eq!(
            s.list_dbs().unwrap(),
            vec![
                WorkDb::Legacy,
                WorkDb::Shard(1_778_000_000),
                WorkDb::Shard(1_779_000_000)
            ]
        );
        assert_eq!(s.get_work_count().unwrap(), 6);
        assert_eq!(
            ids(&s.get_work_after_id(-1, 0, 0).unwrap()),
            vec![1, 2, 3, 11, 12, 13]
        );
        // Cursor in the first shard's period: legacy still considered
        assert_eq!(
            ids(&s.get_work_after_id(2, (T0 + 1.0) as u32, 0).unwrap()),
            vec![3, 11, 12, 13]
        );
        // Cursor after the first shard's period: legacy not read
        assert_eq!(
            ids(&s.get_work_after_id(12, (T0 + P) as u32, 0).unwrap()),
            vec![13]
        );
        assert_eq!(ids(&s.get_all_work_limit(4).unwrap()), vec![13, 12, 11, 3]);
        s.ensure_all_versions(LATEST_DB_VERSION).unwrap();
        assert_eq!(s.get_versions().unwrap().len(), 3);

        // Reopen: continues from the newest shard
        let mut w = ShardWriter::open(s.clone()).unwrap();
        assert_eq!(
            w.insert_work_fullname_at("n4", "us", 1, 1, T0 + P + 2.0)
                .unwrap(),
            14
        );

        // The legacy DB is unchanged
        assert_eq!(file_hash(&s.legacy_db_path()), legacy_content);
    }

    #[test]
    fn test_legacy_version_checked_and_upgraded() {
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        {
            let conn = Connection::open(s.legacy_db_path()).unwrap();
            db_setup_from_to(&conn, 0, 2).unwrap();
            let conn = Connection::open(s.shard_path(1_778_000_000)).unwrap();
            db_setup_from_to(&conn, 0, 2).unwrap();
        }
        // Writer and readers' check refuse an old legacy DB
        assert!(ShardWriter::open(s.clone()).is_err());
        assert!(s.ensure_all_versions(LATEST_DB_VERSION).is_err());
        // The upgrade includes the legacy DB
        assert_eq!(s.upgrade_all(2, 3).unwrap(), 2);
        assert_eq!(
            s.get_versions().unwrap(),
            vec![(WorkDb::Legacy, 3), (WorkDb::Shard(1_778_000_000), 3)]
        );
        assert!(ShardWriter::open(s.clone()).is_ok());
    }

    #[test]
    fn test_upgrade_refuses_if_legacy_on_other_version() {
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        {
            let conn = Connection::open(s.legacy_db_path()).unwrap();
            db_setup_latest(&conn).unwrap();
            let conn = Connection::open(s.shard_path(1_778_000_000)).unwrap();
            db_setup_from_to(&conn, 0, 2).unwrap();
        }
        assert!(s.upgrade_all(2, 3).is_err());
        assert_eq!(
            s.get_versions().unwrap(),
            vec![(WorkDb::Legacy, 3), (WorkDb::Shard(1_778_000_000), 2)]
        );
    }
}
