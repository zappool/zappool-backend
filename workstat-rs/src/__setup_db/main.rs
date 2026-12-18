use common_rs::common_db::{
    get_data_dir, get_db_update_versions_from_args, print_current_db_version,
};
use common_rs::db_ws::{LATEST_DB_VERSION, db_setup_from_to};
use common_rs::db_ws_shards::{WorkShards, shard_file_name};

use rusqlite::Connection;
use std::fs;
use std::io::stdin;

fn confirm(msg: &str) {
    println!("{msg}. Press Y to continue");
    let mut buffer = String::new();
    stdin().read_line(&mut buffer).unwrap();
    if buffer.trim().to_uppercase() != "Y" {
        println!("Aborting");
        std::process::exit(1);
    }
}

/// Update the legacy, non-sharded DB (needed to get it to the latest version before splitting)
fn update_legacy(shards: &WorkShards, vfrom: u8, vto: u8) {
    let dbfile = shards.legacy_db_path();
    let dbfile = dbfile.to_str().unwrap_or_default();
    print_current_db_version(dbfile);
    confirm(&format!(
        "There are no shards. Update the legacy DB v{vfrom} -> v{vto} '{dbfile}'"
    ));
    let conn = Connection::open(dbfile).unwrap();
    if let Err(e) = db_setup_from_to(&conn, vfrom, vto) {
        println!("ERROR: DB update failed: {e}");
        std::process::exit(1);
    }
    let _ = conn.close();
    print_current_db_version(dbfile);
    println!("Legacy DB updated. Split it into shards with __workstat_split_db");
}

fn print_versions(shards: &WorkShards) {
    match shards.get_versions() {
        Err(e) => println!("Could not read shard versions: {e}"),
        Ok(versions) => {
            println!("{} shards:", versions.len());
            for (start, ver) in versions {
                println!("  {}  v{ver}", shard_file_name(start));
            }
        }
    }
}

/// Update all the workstat DB shards. All shards have the same schema version,
/// and they are updated together.
/// Usage: __workstat_setup_db [<from_version> [<to_version>]]
/// - no args: update from the previous version to the latest
/// - to_version defaults to the latest version
/// New shards are created automatically by workstat (with the latest version), there is no create mode.
/// If there are no shards yet, but there is a legacy (non-sharded) DB, that one is updated.
fn main() {
    let (vto, vfrom) = get_db_update_versions_from_args(LATEST_DB_VERSION);
    let shards = WorkShards::new(get_data_dir());

    if vfrom == 0 {
        println!("Shards are created automatically by workstat, there is nothing to create");
        std::process::exit(1);
    }

    let no_shards = shards.list_shards().map(|l| l.is_empty()).unwrap_or(false);
    if no_shards && fs::exists(shards.legacy_db_path()).unwrap_or(false) {
        update_legacy(&shards, vfrom, vto);
        return;
    }

    print_versions(&shards);
    confirm(&format!(
        "Update all DB shards v{vfrom} -> v{vto} in '{}'",
        shards.dir().display()
    ));

    match shards.upgrade_all(vfrom, vto) {
        Err(e) => {
            println!("ERROR: DB update failed: {e}");
            print_versions(&shards);
            std::process::exit(1);
        }
        Ok(cnt) => println!("{cnt} DB shards updated."),
    }
    print_versions(&shards);
}
