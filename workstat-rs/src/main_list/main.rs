use common_rs::common_db::get_data_dir;
use common_rs::db_ws_shards::{WorkShards, shard_file_name};

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let shards = WorkShards::new(get_data_dir());

    let versions = shards.get_versions()?;
    println!("{} shards:", versions.len());
    for (start, ver) in versions {
        println!("  {}  v{ver}", shard_file_name(start));
    }

    let count = shards.get_work_count()?;
    println!("Total work count: {count}");

    let work_list = shards.get_all_work_limit(100)?;
    println!("({}):", work_list.len());
    for w in work_list {
        println!(
            "{} {} {} {} {} {} {} {} {} {}",
            w.db_id,
            w.uname_o,
            w.uname_o_wrkr,
            w.uname_u,
            w.uname_u_wrkr,
            w.tdiff,
            w.pool,
            w.time_add,
            w.time_calc,
            w.calc_payout
        );
    }

    Ok(())
}
