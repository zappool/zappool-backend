use workstat_rs::server::start_server;

use common_rs::common_db::get_data_dir;
use common_rs::db_ws::LATEST_DB_VERSION;
use common_rs::db_ws_shards::{ShardWriter, WorkShards, shard_file_name};
use dotenv;
use std::env;

#[tokio::main]
async fn main() {
    dotenv::dotenv().ok();

    let shards = WorkShards::new(get_data_dir());
    println!("Using work DB shards in: '{}'", shards.dir().display());

    let shard_list = match shards.list_shards() {
        Ok(l) => l,
        Err(e) => {
            println!("Error: cannot list the DB dir: {e}");
            std::process::exit(-1);
        }
    };
    let legacy = shards.legacy_exists().unwrap_or(false);

    // Refuses to start if any DB (legacy included) is not on the latest version
    let writer = match ShardWriter::open(shards) {
        Ok(w) => w,
        Err(e) => {
            println!("Error: {e}");
            println!("Update the DBs first, with __workstat_setup_db");
            std::process::exit(-1);
        }
    };
    println!(
        "DB versions OK (v{LATEST_DB_VERSION}), legacy DB: {}, {} shards, latest: {}, last id {}",
        if legacy { "yes" } else { "no" },
        shard_list.len(),
        shard_list
            .last()
            .map(|s| shard_file_name(*s))
            .unwrap_or("-".to_string()),
        writer.last_id()
    );

    let api_secret = env::var("WORKSTAT_SECRET").unwrap_or_default();
    if api_secret.len() < 2 {
        println!("Error: WORKSTAT_SECRET is unset or too weak");
        std::process::exit(-1);
    }
    println!("Using Api secret, {}", api_secret.len());

    let handle = start_server(5004, writer, api_secret).await;
    println!("Listening on {}", handle.addr);
    handle.wait().await;
}
