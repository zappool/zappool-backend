//! Print the dashboard statistics, as served by the dataaccess API

use dataaccess_rs::status::{get_block_stat, get_blocks_recent, get_users_stat, get_workitem_stat};

use common_rs::common_db::get_db_file;
use dotenv;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH};

fn print_json<T: Serialize>(title: &str, value: &T) {
    println!("{title}");
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

fn main() -> Result<(), Box<dyn Error>> {
    dotenv::dotenv().ok();

    let dbfile = get_db_file("paycalc.db", false);
    let conn = Connection::open_with_flags(&dbfile, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;

    print_json("workitem", &get_workitem_stat(&conn, None, now)?);
    print_json("block", &get_block_stat(&conn, now)?);
    print_json("blocks recent", &get_blocks_recent(&conn, now)?);
    print_json("users", &get_users_stat(&conn, 0, now)?);
    Ok(())
}
