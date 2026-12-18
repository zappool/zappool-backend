use common_rs::common_db::{get_data_dir, get_db_file};
use common_rs::db_ws::LATEST_DB_VERSION as WORKSTAT_DB_VERSION;
use common_rs::db_ws_shards::WorkShards;
use paycalc_rs::paycalc_earn::loop_iterations;
use paycalc_rs::paycalc_payreq::loop_iterations as payreq_loop_iterations;
use payer::payer::loop_iterations as payer_loop_iterations;

use dotenv;
use rusqlite::{Connection, OpenFlags};
use std::error::Error;
use std::thread;
use tokio::runtime::Runtime;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // Load environment variables from .env file
    dotenv::dotenv().ok();

    // // Read DB_DIR from environment variables
    // let db_dir = env::var("DB_DIR").unwrap_or_else(|_| "./data".to_string());
    // println!("DB_DIR: {}", db_dir);

    // The workstat DB shards, all must be on the expected version
    let workstat_shards = WorkShards::new(get_data_dir());
    workstat_shards.ensure_all_versions(WORKSTAT_DB_VERSION)?;

    let dbfile_oceanmgr = get_db_file("ocean.db", false);
    let conn_oceanmgr_ro =
        Connection::open_with_flags(dbfile_oceanmgr, OpenFlags::SQLITE_OPEN_READ_ONLY)?;

    let dbfile = get_db_file("paycalc.db", false);
    let mut conn = Connection::open(&dbfile)?;

    // Start Payreq loop in background thread
    thread::spawn(|| match payreq_loop_iterations() {
        Err(e) => println!("Error: {e}"),
        Ok(_) => {}
    });

    // Start payment loop in background thread with async runtime
    thread::spawn(|| {
        let rt = Runtime::new().expect("Failed to create Tokio runtime");
        rt.block_on(async {
            match payer_loop_iterations().await {
                Err(e) => println!("Error: {e}"),
                Ok(_) => {}
            }
        });
    });

    match loop_iterations(&mut conn, &workstat_shards, &conn_oceanmgr_ro) {
        Err(e) => println!("Error: {e}"),
        Ok(_) => {}
    }

    Ok(())
}
