# Paycalc

Calculate payments, from work items and committed per-block rewards.
Execute payments.

## Setup

Build:

```
cargo build
```

Set up environemnt, DB:

```
sudo apt-get install cargo
cp env-sample .env
```

Set `DB_DIR` in `.env` (e.g. to "./data").

```
./target/debug/__paycalc_setup_db
mv ./data/_new_paycalc.db ./data/paycalc.db
```

Save Nostr secret for zapping:

```
cargo build --bin payer_nsec_tool
./target/debug/payer_nsec_tool --set [--weakpw]
./target/debug/payer_nsec_tool
```

## Work archiving

To keep the paycalc DB size limited, old work items are moved out of it into per-period archive DBs
(see `common-rs/src/db_pc_archive.rs`):

- Work items are grouped into periods of 1,000,000 seconds (~11.6 days), by their time.
- A period is archived once it ended at least 30 days ago, and all its work items are closed
  (they got commitments from all 8 blocks). A period with open items waits.
- Its items are copied into `paycalc_work_<period_start>.db` in `DB_DIR` (self-contained, with the user names),
  then removed from the paycalc DB. Their per-user, per-pool totals are kept in the `WORK_SUMMARY` table,
  so all-time totals (committed, estimated, per-miner totals) are unchanged. The archived periods are listed in `WORK_ARCHIVE`.
- The archive DBs are not modified and not read afterwards (kept for audit or recalculation).
- Archiving runs in the paycalc loop: checked every 10 minutes, one period at a time
  (a backlog is processed one period per iteration).
- The dashboard (dataaccess) statistics look back at most 7 days, they only use the work items in the paycalc DB.

The paycalc DB file does not shrink by itself (freed space is reused);
after the first archiving of a large backlog, it can be compacted once (with paycalc and dataaccess stopped):

```
sqlite3 ./data/paycalc.db "VACUUM;"
```

## Startup

```
./target/debug/paycalc
```

## Test

```
./target/debug/paycalc_list_work
./target/debug/paycalc_dashboard
cargo test -p paycalc-rs
```

