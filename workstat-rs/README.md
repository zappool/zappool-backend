# Workstat

Keeps track of work shares, exposes a simple API to record accpeted work shares.
Intended to be used with ocean-gateway (datum-gateway-hooked).


## Setup

```
cp env-sample .env
```

Set `DB_DIR` in `.env` (e.g. to "./data").

No DB setup is needed: the DB shards are created automatically (see below).

## DB shards

Work items are stored in time-based shards: a separate SQLite DB for every 1,000,000 seconds (~11.6 days),
named `workstat_<period_start>.db` (e.g. `workstat_1778000000.db`), in `DB_DIR`.
See `common-rs/src/db_ws_shards.rs`.

- workstat writes only the newest shard, and creates the next one automatically when the period changes.
  Older shards are not modified.
- Work item Ids are global, each new shard continues after the last Id of the previous one.
- Readers (paycalc) read the shards affected by their period, usually one, sometimes two.
- All shards have the same schema (version), see below.
- Old shards can be archived, once paycalc has retrieved their items.

### Migrating from the legacy, non-sharded DB

One-time, to split an existing `workstat.db` into shards, keeping the Ids (stop workstat and paycalc first):

```
# if the legacy DB is not on the latest version yet (only possible while there are no shards):
./target/debug/__workstat_setup_db
./target/debug/__workstat_split_db
mv ./data/workstat.db ./data/workstat.legacy.db
```

The legacy DB is not modified by the split, archive it afterwards.
workstat refuses to start if there are no shards but there is a legacy `workstat.db`.

## DB versions

The versions are listed at `LATEST_DB_VERSION` in `common-rs/src/db_ws.rs`.
All shards are always on the same version: an update updates all of them, and new shards are created with the latest version.
workstat (and paycalc) refuse to start if any shard is not on the latest version.

Update all shards from the previous version to the latest (stop workstat and paycalc first):

```
./target/debug/__workstat_setup_db
```

Or with explicit versions: `./target/debug/__workstat_setup_db <from> [<to>]` (`<to>` defaults to the latest version).
All shards must be on `<from>`, this is checked before modifying any.
The shard versions are printed before and after the update.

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

