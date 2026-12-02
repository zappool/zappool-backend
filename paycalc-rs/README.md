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

