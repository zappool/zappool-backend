use dataaccess_rs::server::start_server;

use common_rs::common_db::{ensure_db_file_version, get_db_file, print_current_db_version};
use common_rs::db_pc::LATEST_DB_VERSION;
use dotenv;

/// The port the dashboard is served on (typically behind nginx)
const PORT: u16 = 5007;

#[tokio::main]
async fn main() {
    dotenv::dotenv().ok();

    // The paycalc DB, only read
    let dbfile = get_db_file("paycalc.db", false);
    println!("Using dbfile: '{dbfile}'");
    print_current_db_version(&dbfile);
    // Refuse to start with a DB that is not on the latest version
    if let Err(e) = ensure_db_file_version(&dbfile, LATEST_DB_VERSION) {
        println!("Error: paycalc DB: {e}; update it first, with __paycalc_setup_db");
        std::process::exit(-1);
    }

    let handle = start_server(PORT, dbfile).await;
    println!("Listening on {}", handle.addr);
    handle.wait().await;
}
