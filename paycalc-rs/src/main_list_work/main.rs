use common_rs::common_db::{get_data_dir, get_db_file};
use common_rs::db_pc::get_status;
use common_rs::db_ws_shards::WorkShards;

use rusqlite::{Connection, OpenFlags};
use std::error::Error;

/// Returns last_workitem_retrvd
fn get_and_print_status_status(conn: &Connection) -> i32 {
    let (
        last_workitem_retrvd,
        last_block_retrvd,
        last_block_procd,
        _last_payment_procd,
        last_workitem_time_retrvd,
    ) = get_status(conn).unwrap();
    println!(
        "Workitems: last retrieved/processed: {last_workitem_retrvd} / {last_workitem_time_retrvd}"
    );
    println!("Blocks: last retrieved/processed: {last_block_retrvd} / {last_block_procd}");
    last_workitem_retrvd
}

fn print_workitem_status(shards: &WorkShards, last_workitem_retrvd: i32) {
    let workitemcnt = shards.get_work_count().unwrap();
    println!("Workitem count: {workitemcnt}");

    let newworkitems = shards
        .get_work_after_id(last_workitem_retrvd, 0, 0)
        .unwrap();
    println!(
        "Workitems after ID {} are: ({} pcs):",
        last_workitem_retrvd,
        newworkitems.len()
    );
    for wi in newworkitems {
        println!(
            "  {} {} {}{}",
            wi.db_id, wi.tdiff, wi.uname_o, wi.uname_o_wrkr
        );
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let workstat_shards = WorkShards::new(get_data_dir());

    let dbfile = get_db_file("paycalc.db", false);
    let conn_ro = Connection::open_with_flags(dbfile, OpenFlags::SQLITE_OPEN_READ_ONLY)?;

    let last_workitem_retrvd = get_and_print_status_status(&conn_ro);

    print_workitem_status(&workstat_shards, last_workitem_retrvd);

    Ok(())
}
