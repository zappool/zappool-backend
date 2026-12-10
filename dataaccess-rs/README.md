# DataAccess

Serves the ZapPool dashboard: the dashboard page, and an API with statistics on work shares, users, payments and blocks.
Reads the paycalc DB (read-only).
Rust version of the former Python `dataaccess` service, with the same API and page.

## Setup

```
cp env-sample .env
```

Set `DB_DIR` in `.env` (e.g. to "./data"); the paycalc DB (`paycalc.db`) is read from there.

```
cargo build
```

## Startup

```
./target/debug/dataaccess
```

It listens on port 5007, typically behind nginx (see `config/nginx-sample.config`).
As a service: `config/zappool-dataaccess-rs.service`.

## API

All endpoints are `GET`, and return JSON. On error: status 500, `{"error": "..."}`.

- `/api/workstatus[?user=<username>]`: work share counts and hashrates (TH/s) for the last 5 min, 1 hr, 3 hr, 1 day, 7 days; most recent work item; user and device counts (7 days)
- `/api/users[?debug_fullnames=<n>]`: top users of the last 7 days, as `[username, hashrate]` pairs; usernames are shortened, unless `debug_fullnames` > 1
- `/api/payments[?user=<username>]`: all-time total paid and fees (sat), and the payments of the last 3 days, newest first
- `/api/blockstatus`: most recent block, blocks and earnings of the last 7 days, hash value (sats/TH/day), all-time earnings
- `/api/blocksrecent`: the blocks of the last 7 days

With `user`, the stats are for that user (miner); an unknown username gets the general stats.

The dashboard page is served at `/` and `/user/<username>`; its files are in `static/`, built into the binary.

The admin status page is served at `/admin/`; its files are in `static/admin/` (see `static/admin/README.md`), also built into the binary.

## Test

```
./target/debug/dataaccess_print
cargo test -p dataaccess-rs
```
