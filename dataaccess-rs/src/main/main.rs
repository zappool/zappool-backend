use dataaccess_rs::server::start_server;

use common_rs::common_db::{get_db_file, print_current_db_version};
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

    let handle = start_server(PORT, dbfile).await;
    println!("Listening on {}", handle.addr);
    handle.wait().await;
}
