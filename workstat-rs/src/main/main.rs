use workstat_rs::server::start_server;

use common_rs::common_db::{ensure_db_file_version, get_db_file};
use common_rs::db_ws::LATEST_DB_VERSION;
use dotenv;
use std::env;

#[tokio::main]
async fn main() {
    dotenv::dotenv().ok();

    let dbfile = get_db_file("workstat.db", false);
    println!("Using dbfile: '{dbfile}'");

    // Refuse to start with a DB that is not on the latest version
    if let Err(e) = ensure_db_file_version(&dbfile, LATEST_DB_VERSION) {
        println!("Error: {e}");
        println!("Update the DB first, with __workstat_setup_db");
        std::process::exit(-1);
    }
    println!("DB version OK (v{LATEST_DB_VERSION})");

    let api_secret = env::var("WORKSTAT_SECRET").unwrap_or_default();
    if api_secret.len() < 2 {
        println!("Error: WORKSTAT_SECRET is unset or too weak");
        std::process::exit(-1);
    }
    println!("Using Api secret, {}", api_secret.len());

    let handle = start_server(5004, dbfile, api_secret).await;
    println!("Listening on {}", handle.addr);
    // // Keep the process, never exit
    // loop {
    //     tokio::time::sleep(std::time::Duration::from_secs(30)).await
    // }
    handle.wait().await;
}
