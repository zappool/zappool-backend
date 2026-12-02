use dotenv;
use rusqlite::Connection;
use rusqlite::OpenFlags;
use std::env;
use std::error::Error;
use std::fs;

// Return the data dir: the first arg or "."
pub fn get_data_dir() -> String {
    // Load environment variables from .env file
    dotenv::dotenv().ok();

    // Read DB_DIR from environment variables
    match env::var("DB_DIR") {
        Err(_) => {
            let local_dir = env::current_dir().unwrap();
            println!(
                "Using local directory as data dir, ({})",
                local_dir.to_str().unwrap_or_default()
            );
            local_dir.to_str().unwrap_or_default().to_string()
        }
        Ok(data_dir) => {
            println!("Using data dir from env: '{data_dir}'");
            data_dir
        }
    }
}

// Check and return full path of a DB file
pub fn get_db_file(db_file_name: &str, create_mode: bool) -> String {
    let data_dir = get_data_dir();
    let db_file_name = if create_mode {
        "_new_".to_string() + db_file_name
    } else {
        db_file_name.to_string()
    };
    let dbfile = data_dir + "/" + &db_file_name;
    if !create_mode {
        if !fs::exists(&dbfile).unwrap_or(false) {
            println!("DB file does not exist! {dbfile}");
            std::process::exit(-1);
        }
    }
    println!("Using data file: '{dbfile}'");
    dbfile
}

/// Get the DB update versions from the command line args: [<from> [<to>]].
/// Default for <to> is default_to (the latest version), for <from> it is the version before <to>.
/// Returns (to, from).
pub fn get_db_update_versions_from_args(default_to: u8) -> (u8, u8) {
    let mut vto = default_to;
    let mut vfrom = vto - 1;

    let args: Vec<String> = env::args().collect();
    if args.len() >= 2 {
        if let Ok(x) = args[1].parse::<u8>() {
            vfrom = x;
        }
    }
    if args.len() >= 3 {
        if let Ok(x) = args[2].parse::<u8>() {
            vto = x;
        }
    }

    println!("DB update versions: v{vfrom} --> v{vto}");
    return (vto, vfrom);
}

fn get_current_db_version(conn: &Connection) -> Result<u8, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT Version FROM VERSION LIMIT 1")?;
    let version = stmt.query_one([], |row| row.get::<_, u8>(0))?;
    Ok(version)
}

pub fn set_current_db_version(conn: &Connection, newver: u8) -> Result<(), Box<dyn Error>> {
    let _ = conn.execute("UPDATE VERSION SET Version = ?1", [newver])?;
    Ok(())
}

/// Check if a table with the given name exists in the DB
pub fn table_exists(conn: &Connection, table_name: &str) -> Result<bool, Box<dyn Error>> {
    let cnt = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table_name],
        |row| row.get::<_, i64>(0),
    )?;
    Ok(cnt > 0)
}

/// Get the current DB version, or None if there is no VERSION table
/// (an empty DB, or a DB from before versioning was introduced)
pub fn get_current_db_version_opt(conn: &Connection) -> Result<Option<u8>, Box<dyn Error>> {
    if !table_exists(conn, "VERSION")? {
        return Ok(None);
    }
    Ok(Some(get_current_db_version(conn)?))
}

/// Print the current DB version; prints a line also if the version cannot be determined
pub fn print_current_db_version(dbfile: &str) {
    if !fs::exists(dbfile).unwrap_or(false) {
        println!("Current DB version: none, DB file does not exist  ({dbfile})");
        return;
    }
    match Connection::open_with_flags(dbfile, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Err(e) => println!("Current DB version: unknown, could not open DB: {e}  ({dbfile})"),
        Ok(conn) => match get_current_db_version_opt(&conn) {
            Ok(Some(ver)) => println!("Current DB version: v{ver}  ({dbfile})"),
            Ok(None) => println!("Current DB version: none, no VERSION table  ({dbfile})"),
            Err(e) => println!("Current DB version: unknown, could not read it: {e}  ({dbfile})"),
        },
    }
}

pub fn ensure_db_version(conn: &Connection, expected_ver: u8) -> Result<(), Box<dyn Error>> {
    match get_current_db_version_opt(conn)? {
        None => Err(format!(
            "Invalid DB version, expecting v{expected_ver}, but there is no VERSION table"
        )
        .into()),
        Some(cur_ver) if cur_ver != expected_ver => {
            Err(format!("Invalid DB version, expecting v{expected_ver} actual v{cur_ver}").into())
        }
        Some(_) => Ok(()),
    }
}

/// Check that the DB file has the expected version (opens it read-only)
pub fn ensure_db_file_version(dbfile: &str, expected_ver: u8) -> Result<(), Box<dyn Error>> {
    let conn = Connection::open_with_flags(dbfile, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    ensure_db_version(&conn, expected_ver)
}
