use common_rs::common_db::{
    get_db_file, get_db_update_versions_from_args, print_current_db_version,
};
use common_rs::db_ws::{LATEST_DB_VERSION, db_setup_from_to};

use rusqlite::Connection;
use std::io::stdin;

/// Create or update the workstat DB.
/// Usage: __workstat_setup_db [<from_version> [<to_version>]]
/// - no args: update from the previous version to the latest
/// - to_version defaults to the latest version
/// - from_version 0: create a new DB (as _new_workstat.db)
fn main() {
    let (vto, vfrom) = get_db_update_versions_from_args(LATEST_DB_VERSION);
    let create_mode = vfrom == 0;
    let dbfile = get_db_file("workstat.db", create_mode);

    print_current_db_version(&dbfile);

    println!("Create/Update DB v{vfrom} -> v{vto} '{dbfile}'. Press Y to continue");
    let mut buffer = String::new();
    stdin().read_line(&mut buffer).unwrap();
    if buffer.trim().to_uppercase() != "Y" {
        println!("Aborting");
        std::process::exit(1);
    }

    let conn = Connection::open(&dbfile).unwrap();
    if let Err(e) = db_setup_from_to(&conn, vfrom, vto) {
        println!("ERROR: DB create/update failed: {e}");
        std::process::exit(1);
    }
    let _ = conn.close();

    print_current_db_version(&dbfile);
    if create_mode {
        println!("New DB created, don't forget to rename! {dbfile}");
    } else {
        println!("DB updated. {dbfile}");
    }
}
