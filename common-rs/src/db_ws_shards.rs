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

use crate::common_db::ensure_db_version;
use crate::db_ws::{
    LATEST_DB_VERSION, WORK_SELECT_FROM, db_setup_from_to, db_setup_latest, get_all_work_limit,
    get_db_version, get_last_work_id, get_last_work_time, get_work_after_id, get_work_count,
    insert_work_fullname_at, insert_work_raw, set_last_work_id, work_from_row,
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

/// The set of work DB shards in a directory. Used for reading; see ShardWriter for writing.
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

    /// The period starts of the existing shards, in increasing order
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

    fn open_ro(&self, start: u64) -> Result<Connection, Box<dyn Error>> {
        Ok(Connection::open_with_flags(
            self.shard_path(start),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?)
    }

    /// Get the work items after a cursor, across shards, in increasing Id order.
    /// - start_id: Start after this ID, exclusive
    /// - start_time: Start at this time, inclusive
    /// - limit: limit the number of entries returned (0=unlimited)
    pub fn get_work_after_id(
        &self,
        start_id: i32,
        start_time: u32,
        limit: u32,
    ) -> Result<Vec<Work>, Box<dyn Error>> {
        let first = shard_start(start_time as f64);
        let starts: Vec<u64> = self
            .list_shards()?
            .into_iter()
            .filter(|s| *s >= first)
            .collect();

        // Read the newest shard first, then the older ones. The writer finishes a shard before
        // starting the next one, so if an item is seen in a newer shard, all items of the older
        // shards have already been written, and are seen when reading them afterwards.
        // (Reading oldest first could miss an item added to the older shard in between.)
        let mut per_shard = Vec::with_capacity(starts.len());
        for start in starts.iter().rev() {
            let conn = self.open_ro(*start)?;
            per_shard.push(get_work_after_id(&conn, start_id, start_time, 0)?);
        }
        let mut res: Vec<Work> = per_shard.into_iter().rev().flatten().collect();
        // Limit applied at the end; returning fewer only advances the reader's cursor less
        if limit > 0 {
            res.truncate(limit as usize);
        }
        Ok(res)
    }

    /// The total number of work items in all shards
    pub fn get_work_count(&self) -> Result<u64, Box<dyn Error>> {
        let mut cnt = 0u64;
        for start in self.list_shards()? {
            let conn = self.open_ro(start)?;
            cnt += get_work_count(&conn)? as u64;
        }
        Ok(cnt)
    }

    /// The most recent work items, newest first (limit 0: all)
    pub fn get_all_work_limit(&self, limit: u32) -> Result<Vec<Work>, Box<dyn Error>> {
        let mut res = Vec::new();
        for start in self.list_shards()?.into_iter().rev() {
            let remaining = if limit == 0 {
                0
            } else {
                let remaining = limit.saturating_sub(res.len() as u32);
                if remaining == 0 {
                    break;
                }
                remaining
            };
            let conn = self.open_ro(start)?;
            res.extend(get_all_work_limit(&conn, remaining)?);
        }
        Ok(res)
    }

    /// The schema versions of all shards, in increasing shard order
    pub fn get_versions(&self) -> Result<Vec<(u64, u8)>, Box<dyn Error>> {
        let mut res = Vec::new();
        for start in self.list_shards()? {
            let conn = self.open_ro(start)?;
            res.push((start, get_db_version(&conn)?));
        }
        Ok(res)
    }

    /// Check that all shards have the expected schema version
    pub fn ensure_all_versions(&self, expected_ver: u8) -> Result<(), Box<dyn Error>> {
        for start in self.list_shards()? {
            let conn = self.open_ro(start)?;
            ensure_db_version(&conn, expected_ver)
                .map_err(|e| format!("Shard {}: {e}", shard_file_name(start)))?;
        }
        Ok(())
    }

    /// Upgrade all shards from version vfrom to vto. All shards must be on vfrom
    /// (checked before modifying any). Each shard is upgraded separately; on an error in one,
    /// the ones before it are already upgraded, and the rest are untouched.
    /// Returns the number of shards upgraded.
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
        for (start, ver) in &versions {
            if *ver != vfrom {
                return Err(format!(
                    "Shard {} is on v{ver}, expected v{vfrom}; no shard was modified",
                    shard_file_name(*start)
                )
                .into());
            }
        }
        for (start, _) in &versions {
            let conn = Connection::open(self.shard_path(*start))?;
            db_setup_from_to(&conn, vfrom, vto)
                .map_err(|e| format!("Shard {}: {e}", shard_file_name(*start)))?;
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
/// when the period changes. There should be only one writer for a directory.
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
    /// Open the shards in a directory for writing. All shards must be on the latest version.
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

/// Split a legacy (non-sharded) work DB into shards, keeping the work Ids.
/// There must be no shards yet. The legacy DB is not modified.
/// Items are assigned to shards in Id order, by TimeAdd, but never to an earlier shard than
/// the previous item (in case TimeAdd is not monotonic), so Ids stay increasing across shards.
/// Returns the created shards, with their item counts.
pub fn split_legacy_db(
    legacy_path: &Path,
    shards: &WorkShards,
) -> Result<Vec<(u64, u64)>, Box<dyn Error>> {
    if !shards.list_shards()?.is_empty() {
        return Err("There are existing shards already, refusing to split".into());
    }
    let legacy = Connection::open_with_flags(legacy_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    ensure_db_version(&legacy, LATEST_DB_VERSION)
        .map_err(|e| format!("Legacy DB: {e}; update it first"))?;
    let legacy_last_id = get_last_work_id(&legacy)?;

    // Shards are written under temporary names, and renamed only at the end
    let mut created: Vec<(u64, u64)> = Vec::new();
    let mut current: Option<(u64, Connection)> = None;
    let mut last_id: i64 = 0;

    let finish_shard = |conn: Connection| -> Result<(), Box<dyn Error>> {
        conn.execute_batch("COMMIT")?;
        conn.close().map_err(|(_, e)| e)?;
        Ok(())
    };

    let query_str = format!("{WORK_SELECT_FROM} ORDER BY WORK.Id ASC");
    let mut stmt = legacy.prepare(&query_str)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let w = work_from_row(row)?;
        let mut start = shard_start(w.time_add);
        if let Some((cur_start, _)) = &current {
            start = start.max(*cur_start);
        }
        let is_current = matches!(&current, Some((s, _)) if *s == start);
        if !is_current {
            if let Some((_, conn)) = current.take() {
                finish_shard(conn)?;
            }
            let tmp_path = shards.shard_tmp_path(start);
            if fs::exists(&tmp_path)? {
                fs::remove_file(&tmp_path)?;
            }
            let conn = Connection::open(&tmp_path)?;
            db_setup_latest(&conn)?;
            set_last_work_id(&conn, last_id)?;
            conn.execute_batch("BEGIN")?;
            current = Some((start, conn));
            created.push((start, 0));
        }
        if let (Some((_, conn)), Some(last)) = (&current, created.last_mut()) {
            last_id = w.db_id as i64;
            insert_work_raw(conn, w)?;
            last.1 += 1;
        }
    }
    if let Some((_, conn)) = current.take() {
        // Keep the Id sequence of the legacy DB (it can be past the last existing Id)
        set_last_work_id(&conn, legacy_last_id)?;
        finish_shard(conn)?;
    }

    for (start, _) in &created {
        fs::rename(shards.shard_tmp_path(*start), shards.shard_path(*start))?;
    }
    Ok(created)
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
            vec![(1_778_000_000, 2), (1_779_000_000, 2)]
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
            vec![(1_778_000_000, 2), (1_779_000_000, 3)]
        );
    }

    #[test]
    fn test_split_legacy_db() {
        let dir = TempDir::new().unwrap();
        let s = WorkShards::new(dir.path());
        let legacy_path = s.legacy_db_path();
        {
            let conn = Connection::open(&legacy_path).unwrap();
            db_setup_latest(&conn).unwrap();
            let times = [
                T0 + 1.0,
                T0 + 2.0,
                T0 + P + 1.0,
                T0 + P - 10.0, // goes back in time: stays in the later shard
                T0 + 3.0 * P,
            ];
            for (i, t) in times.iter().enumerate() {
                let uname = format!("user{}.w{}", i % 2, i);
                insert_work_fullname_at(&conn, &uname, "us.x", 100 + i as u32, 1, *t).unwrap();
            }
            // Ids used past the last item (e.g. deleted rows)
            set_last_work_id(&conn, 10).unwrap();
        }

        let created = split_legacy_db(&legacy_path, &s).unwrap();
        assert_eq!(
            created,
            vec![(1_778_000_000, 2), (1_779_000_000, 2), (1_781_000_000, 1)]
        );
        assert_eq!(s.list_shards().unwrap().len(), 3);
        s.ensure_all_versions(LATEST_DB_VERSION).unwrap();

        // Same items, same Ids, same content, as in the legacy DB
        let legacy = Connection::open(&legacy_path).unwrap();
        let expected = get_work_after_id(&legacy, -1, 0, 0).unwrap();
        let actual = s.get_work_after_id(-1, 0, 0).unwrap();
        assert_eq!(actual, expected);
        // The item with the earlier time is found by a cursor after its time
        assert_eq!(
            ids(&s.get_work_after_id(3, (T0 + P - 10.0) as u32, 0).unwrap()),
            vec![4, 5]
        );

        // Refuses to split again
        assert!(split_legacy_db(&legacy_path, &s).is_err());

        // The writer continues after the legacy Id sequence
        let mut w = ShardWriter::open(s.clone()).unwrap();
        assert_eq!(w.last_id(), 10);
        assert_eq!(
            w.insert_work_fullname_at("u", "us", 1, 1, T0 + 3.0 * P + 1.0)
                .unwrap(),
            11
        );
    }
}
