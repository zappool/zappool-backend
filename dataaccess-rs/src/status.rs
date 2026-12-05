//! Dashboard statistics, computed from the paycalc DB (read-only).
//! Each function takes the current time (`now`, Unix seconds), so results are reproducible in tests.

use common_rs::common::shorten_id_m_n;
use common_rs::db_pc as db;

use rusqlite::Connection;
use serde::Serialize;
use std::error::Error;

// Constant for hashrate conversion
// difficulty = hashrate / (2^256 / max_target / intended_time_per_block)
//            = hashrate / (2^256 / (2^208*65535) / 600)
//            = hashrate / (2^48 / 65535 / 600)
//            = hashrate / 7158388.055
// hashrate = difficulty * 7158388.055
// This has to be adjusted for time/frequency
// hashrate = difficulty * 4295032833 / share_frequency
// (see https://bitcoin.stackexchange.com/questions/5556/relationship-between-hash-rate-and-difficulty)
const HASHRATE_CONVERSION_FACTOR: f64 = 4295032833.0;
const TERAHASH_TO_HASH: f64 = 1_000_000_000_000.0;

const DAY_SECS: u32 = 86400;
/// Period of the user statistics (top users, user and device counts)
const USERS_PERIOD_SECS: u32 = 7 * DAY_SECS;
/// Max number of top users returned
const TOP_USERS_COUNT: u32 = 7;
/// Period of recent payments
const PAYMENTS_PERIOD_SECS: u32 = 3 * DAY_SECS;
/// Period of the block statistics, in days
const BLOCKS_PERIOD_DAYS: u32 = 7;
/// Number of blocks contributing to each work item
const BLOCKS_PER_WORK_ITEM: f64 = 8.0;

/// Convert total work difficulty for a period to the corresponding hashrate.
/// Return in TeraHash (TH/s)
pub fn total_diff_to_hashrate(total_diff: f64, period_sec: u32) -> f64 {
    if period_sec == 0 {
        return 0.0;
    }
    total_diff * HASHRATE_CONVERSION_FACTOR / (period_sec as f64) / TERAHASH_TO_HASH
}

/// Round to the given number of decimals, ties to even (as Python's round())
fn round_decimals(value: f64, decimals: i32) -> f64 {
    let factor = 10f64.powi(decimals);
    (value * factor).round_ties_even() / factor
}

/// Msat to sat, rounded ties to even (as Python's round())
fn msat_to_sat(msat: u64) -> u64 {
    (msat as f64 / 1000.0).round_ties_even() as u64
}

/// Look up the user id of a username. Returns None if no username is given, or it is not found.
/// Note: the stats for an unknown user are the general (all users) stats.
fn lookup_user_id(
    conn: &Connection,
    user_str: Option<&str>,
) -> Result<Option<u32>, Box<dyn Error>> {
    match user_str {
        None => Ok(None),
        Some(user_str) => db::userlookup_get_id(conn, user_str),
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct WorkStatus {
    pub count_5min: u64,
    pub count_1hr: u64,
    pub count_3hr: u64,
    pub count_1day: u64,
    pub count_7day: u64,
    /// TH/s
    pub hashrate_5min: f64,
    pub hashrate_1hr: f64,
    pub hashrate_3hr: f64,
    pub hashrate_1day: f64,
    pub hashrate_7day: f64,
    /// Number of users in the last 7 days (always for all users)
    pub user_count_7d: u64,
    /// Number of devices (workers) in the last 7 days
    pub user_device_7d: u64,
    /// Time of the most recent work item
    pub recent_time: u32,
    pub recent_age: i64,
    pub recent_id: u32,
    pub now: u32,
}

/// Get work-related stats, general or user-specific
pub fn get_workitem_stat(
    conn: &Connection,
    user_str: Option<&str>,
    now: u32,
) -> Result<WorkStatus, Box<dyn Error>> {
    let user_id = lookup_user_id(conn, user_str)?;

    let recent_work = match user_id {
        None => db::work_get_recent(conn)?,
        Some(user_id) => db::work_get_user_recent(conn, user_id)?,
    };
    let (recent_time, recent_id, recent_age) = match recent_work {
        None => (0, 0, 0),
        Some(w) => {
            let recent_time = w.time_add.floor() as u32;
            (recent_time, w.db_id, now as i64 - recent_time as i64)
        }
    };

    // Count and hashrate for a period ending now
    let period_stat = |len: u32| -> Result<(u64, f64), Box<dyn Error>> {
        let start = now.saturating_sub(len);
        let (count, total_diff) = match user_id {
            None => (
                db::work_count_period(conn, start, now)?,
                db::work_total_diff_period(conn, start, now)?,
            ),
            Some(user_id) => (
                db::work_count_user_period(conn, user_id, start, now)?,
                db::work_total_diff_user_period(conn, user_id, start, now)?,
            ),
        };
        Ok((count, total_diff_to_hashrate(total_diff as f64, len)))
    };
    let (count_5min, hashrate_5min) = period_stat(300)?;
    let (count_1hr, hashrate_1hr) = period_stat(3600)?;
    let (count_3hr, hashrate_3hr) = period_stat(10800)?;
    let (count_1day, hashrate_1day) = period_stat(DAY_SECS)?;
    let (count_7day, hashrate_7day) = period_stat(7 * DAY_SECS)?;

    let users_start = now.saturating_sub(USERS_PERIOD_SECS);
    let user_count_7d = db::work_user_count_period(conn, users_start, now)?;
    let user_device_7d = match user_id {
        None => db::work_device_count_period(conn, users_start, now)?,
        Some(user_id) => db::work_device_count_user_period(conn, user_id, users_start, now)?,
    };

    Ok(WorkStatus {
        count_5min,
        count_1hr,
        count_3hr,
        count_1day,
        count_7day,
        hashrate_5min,
        hashrate_1hr,
        hashrate_3hr,
        hashrate_1day,
        hashrate_7day,
        user_count_7d,
        user_device_7d,
        recent_time,
        recent_age,
        recent_id,
        now,
    })
}

/// Get the top users of the last 7 days: (username, hashrate in TH/s), the biggest first.
/// Usernames are shortened for privacy, unless debug_fullnames > 1.
pub fn get_users_stat(
    conn: &Connection,
    debug_fullnames: i64,
    now: u32,
) -> Result<Vec<(Option<String>, f64)>, Box<dyn Error>> {
    let start = now.saturating_sub(USERS_PERIOD_SECS);
    let users = db::work_users_in_period(conn, start, now, TOP_USERS_COUNT)?;
    let res = users
        .into_iter()
        .map(|(user, total_diff)| {
            // Hide user names, for privacy
            let user = if debug_fullnames <= 1 {
                user.map(|u| shorten_id_m_n(&u, 7, 2))
            } else {
                user
            };
            (
                user,
                total_diff_to_hashrate(total_diff as f64, USERS_PERIOD_SECS),
            )
        })
        .collect();
    Ok(res)
}

#[derive(Debug, PartialEq, Serialize)]
pub struct PaymentInfo {
    pub time: u32,
    pub age_hr: f64,
    /// Requested amount, sat
    pub amount: u64,
    pub method: String,
    pub user_id: u32,
    /// Recipient id, shortened
    pub pri_id: String,
    pub status: String,
    pub error: String,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct PaymentsStatus {
    /// All-time total paid, sat (only successful payments)
    pub total_paid: u64,
    /// All-time total fees, sat (only successful payments)
    pub total_paid_fee: u64,
    /// Payments of the last 3 days, newest first
    pub recent: Vec<PaymentInfo>,
}

/// Payment status as string, see the PAYMENT table
fn payment_status_string(status: u8) -> &'static str {
    match status {
        0 => "NOT_TRIED",
        1 => "IN_PROGRESS",
        2 => "OK",
        3 => "FAILED_RETRY",
        4 => "FAILED",
        _ => "UNKNOWN",
    }
}

/// Get payment stats: all-time totals and recent payments, general or user-specific
pub fn get_payments_stat(
    conn: &Connection,
    user_str: Option<&str>,
    now: u32,
) -> Result<PaymentsStatus, Box<dyn Error>> {
    let start = now.saturating_sub(PAYMENTS_PERIOD_SECS);
    let user_id = lookup_user_id(conn, user_str)?;

    let (payments, (total_paid, total_paid_fee)) = match user_id {
        None => (
            db::payment_get_all_after_time(conn, start)?,
            db::payment_get_total_amount(conn)?,
        ),
        Some(user_id) => (
            db::payment_get_all_after_time_user(conn, start, user_id)?,
            db::payment_get_total_amount_for_user(conn, user_id)?,
        ),
    };

    // The DB returns the payments oldest first; list them newest first
    let recent = payments
        .into_iter()
        .rev()
        .map(|(pr, p)| PaymentInfo {
            time: p.status_time,
            age_hr: (now as f64 - p.status_time as f64) / 3600.0,
            amount: msat_to_sat(pr.req_amnt),
            method: pr.pay_method,
            user_id: pr.miner_id,
            pri_id: shorten_id_m_n(&pr.pri_id, 7, 2),
            status: payment_status_string(p.status).to_string(),
            error: p.error_str,
        })
        .collect();

    Ok(PaymentsStatus {
        total_paid: msat_to_sat(total_paid),
        total_paid_fee: msat_to_sat(total_paid_fee),
        recent,
    })
}

#[derive(Debug, PartialEq, Serialize)]
pub struct BlockStatus {
    /// Time of the most recent block (in the last 7 days), 0 if none
    pub recent_time: u32,
    pub recent_age: i64,
    pub recent_earned: u64,
    pub recent_diff: u64,
    pub recent_hash: String,
    pub count_7d: usize,
    /// Sats earned in the last 7 days
    pub earned_7d: u64,
    pub total_diff_7d: f64,
    /// Sats earned per TH/s per day, in the last 7 days
    pub hash_value_7d: f64,
    pub now: u32,
    /// All-time sats earned
    pub earned_total: u64,
}

/// Get block stats: recent block, last 7 days, all-time earned
pub fn get_block_stat(conn: &Connection, now: u32) -> Result<BlockStatus, Box<dyn Error>> {
    let earned_total = db::block_get_total_earn(conn)?;

    let period = BLOCKS_PERIOD_DAYS * DAY_SECS;
    let start = now.saturating_sub(period);
    let recent_blocks = db::block_get_new_blocks(conn, start)?;

    let (recent_time, recent_earned, recent_diff, recent_hash) = match recent_blocks.last() {
        None => (0, 0, 0, "?".to_string()),
        Some(b) => (
            b.time,
            b.earned_sats,
            b.acc_total_diff,
            b.block_hash.clone(),
        ),
    };
    let recent_age = now as i64 - recent_time as i64;

    let count_7d = recent_blocks.len();
    let earned_7d: u64 = recent_blocks.iter().map(|b| b.earned_sats).sum();
    let total_diff_sum: u64 = recent_blocks.iter().map(|b| b.acc_total_diff).sum();
    // Divide, because 8 blocks contribute to each work item
    let total_diff_7d = total_diff_sum as f64 / BLOCKS_PER_WORK_ITEM;
    let hashrate_7d = total_diff_to_hashrate(total_diff_7d, period);
    let hash_value = if hashrate_7d != 0.0 {
        earned_7d as f64 / hashrate_7d / BLOCKS_PERIOD_DAYS as f64
    } else {
        0.0
    };

    Ok(BlockStatus {
        recent_time,
        recent_age,
        recent_earned,
        recent_diff,
        recent_hash,
        count_7d,
        earned_7d,
        total_diff_7d,
        hash_value_7d: round_decimals(hash_value, 3),
        now,
        earned_total,
    })
}

#[derive(Debug, PartialEq, Serialize)]
pub struct BlockInfo {
    pub time: u32,
    pub block_hash: String,
    pub earned_sats: u64,
    pub pool_fee: u32,
    pub difficulty: u64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct BlocksRecent {
    pub count: usize,
    /// Blocks of the last 7 days, oldest first
    pub b: Vec<BlockInfo>,
}

/// Get the blocks of the last 7 days
pub fn get_blocks_recent(conn: &Connection, now: u32) -> Result<BlocksRecent, Box<dyn Error>> {
    let start = now.saturating_sub(BLOCKS_PERIOD_DAYS * DAY_SECS);
    let blocks: Vec<BlockInfo> = db::block_get_new_blocks(conn, start)?
        .into_iter()
        .map(|b| BlockInfo {
            time: b.time,
            block_hash: b.block_hash,
            earned_sats: b.earned_sats,
            pool_fee: b.pool_fee,
            difficulty: b.acc_total_diff,
        })
        .collect();
    Ok(BlocksRecent {
        count: blocks.len(),
        b: blocks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_total_diff_to_hashrate() {
        assert_eq!(total_diff_to_hashrate(1000.0, 0), 0.0);
        // The total difficulty corresponding to 1 TH/s for 600 secs
        let diff_1th_600s = TERAHASH_TO_HASH / HASHRATE_CONVERSION_FACTOR * 600.0;
        assert!((total_diff_to_hashrate(diff_1th_600s, 600) - 1.0).abs() < 1e-12);
        assert!((total_diff_to_hashrate(diff_1th_600s, 300) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn test_msat_to_sat_rounds_ties_to_even() {
        assert_eq!(msat_to_sat(0), 0);
        assert_eq!(msat_to_sat(1499), 1);
        assert_eq!(msat_to_sat(1500), 2);
        assert_eq!(msat_to_sat(2500), 2);
        assert_eq!(msat_to_sat(2501), 3);
    }

    #[test]
    fn test_round_decimals() {
        assert_eq!(round_decimals(31.851725163102493, 3), 31.852);
        assert_eq!(round_decimals(0.0, 3), 0.0);
    }

    #[test]
    fn test_payment_status_string() {
        assert_eq!(payment_status_string(2), "OK");
        assert_eq!(payment_status_string(4), "FAILED");
        assert_eq!(payment_status_string(9), "UNKNOWN");
    }
}
