# Workstat

Keeps track of work shares, exposes a simple API to record accpeted work shares.
Intended to be used with ocean-gateway (datum-gateway-hooked).


## Setup

```
cp env-sample .env
```

Set `DB_DIR` in `.env` (e.g. to "./data").

Create a new DB (from v0 to the latest version):

```
cargo build
./target/debug/__workstat_setup_db 0
mv ./data/_new_workstat.db ./data/workstat.db
```

## DB versions

The versions are listed at `LATEST_DB_VERSION` in `common-rs/src/db_ws.rs`.
workstat refuses to start if the DB is not on the latest version.

Update an existing DB from the previous version to the latest (stop workstat first):

```
./target/debug/__workstat_setup_db
```

Or with explicit versions: `./target/debug/__workstat_setup_db <from> [<to>]` (`<to>` defaults to the latest version).
The current DB version is printed before and after the update.

## Startup

```
./target/debug/workstat
```

## Test

```
curl http://localhost:5004/api/ping -H "Content-Type: application/json"
curl http://localhost:5004/api/work-count -H "Content-Type: application/json"
curl -X POST http://localhost:5004/api/work-insert -H "Content-Type: application/json" -d '{"uname_o": "user1", "uname_u": "upstream1", "tdiff": 100, "sec": "secret_value", "pool": 1}'

./target/debug/workstat_list
```

