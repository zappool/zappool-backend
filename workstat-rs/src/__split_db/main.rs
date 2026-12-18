use common_rs::common_db::get_data_dir;
use common_rs::db_ws_shards::{WorkShards, shard_file_name, split_legacy_db};

use std::fs;
use std::io::stdin;

/// One-time migration: split the legacy, non-sharded workstat.db into time-based shards,
/// keeping the work item Ids. The legacy DB is not modified; archive it afterwards.
/// Stop workstat first.
/// Usage: __workstat_split_db
fn main() {
    let shards = WorkShards::new(get_data_dir());
    let legacy_path = shards.legacy_db_path();
    if !fs::exists(&legacy_path).unwrap_or(false) {
        println!(
            "Legacy DB does not exist, nothing to do ({})",
            legacy_path.display()
        );
        std::process::exit(1);
    }

    println!(
        "Split legacy DB '{}' into shards in '{}'. Press Y to continue",
        legacy_path.display(),
        shards.dir().display()
    );
    let mut buffer = String::new();
    stdin().read_line(&mut buffer).unwrap();
    if buffer.trim().to_uppercase() != "Y" {
        println!("Aborting");
        std::process::exit(1);
    }

    match split_legacy_db(&legacy_path, &shards) {
        Err(e) => {
            println!("ERROR: split failed: {e}");
            std::process::exit(1);
        }
        Ok(created) => {
            let total: u64 = created.iter().map(|(_, c)| c).sum();
            println!("Created {} shards, {total} work items:", created.len());
            for (start, cnt) in created {
                println!("  {}  {cnt}", shard_file_name(start));
            }
            println!(
                "Done. The legacy DB is not used any more, archive it: {}",
                legacy_path.display()
            );
        }
    }
}
