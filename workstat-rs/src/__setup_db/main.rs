use common_rs::common_db::{get_data_dir, get_db_update_versions_from_args};
use common_rs::db_ws::LATEST_DB_VERSION;
use common_rs::db_ws_shards::WorkShards;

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

fn print_versions(shards: &WorkShards) {
    match shards.get_versions() {
        Err(e) => println!("Could not read DB versions: {e}"),
        Ok(versions) => {
            println!("{} DBs:", versions.len());
            for (db, ver) in versions {
                println!("  {}  v{ver}", db.file_name());
            }
        }
    }
}

/// Update all the workstat DBs: the shards, and the legacy DB if present.
/// They all have the same schema version, and they are updated together.
/// Usage: __workstat_setup_db [<from_version> [<to_version>]]
/// - no args: update from the previous version to the latest
/// - to_version defaults to the latest version
/// New shards are created automatically by workstat (with the latest version), there is no create mode.
fn main() {
    let (vto, vfrom) = get_db_update_versions_from_args(LATEST_DB_VERSION);
    let shards = WorkShards::new(get_data_dir());

    if vfrom == 0 {
        println!("Shards are created automatically by workstat, there is nothing to create");
        std::process::exit(1);
    }

    print_versions(&shards);
    confirm(&format!(
        "Update all DBs v{vfrom} -> v{vto} in '{}'",
        shards.dir().display()
    ));

    match shards.upgrade_all(vfrom, vto) {
        Err(e) => {
            println!("ERROR: DB update failed: {e}");
            print_versions(&shards);
            std::process::exit(1);
        }
        Ok(cnt) => println!("{cnt} DBs updated."),
    }
    print_versions(&shards);
}
