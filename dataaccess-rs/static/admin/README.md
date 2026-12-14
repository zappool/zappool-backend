# Admin dashboard

A status page for pool admins, built on DashSnap (`dashsnap.iife.js`, copied from the DashSnap build in `dist/`).
It reads the DataAccess API in the browser and shows each measurement as OK, WARNING or ERROR.
It loads the values once when opened. Refresh reloads them, and AutoRefresh turns on a refresh every 30 seconds (Pause turns it off again).

| Measurement | Source | OK | WARNING | ERROR |
|---|---|---|---|---|
| Latest work share age | `/api/workstatus`, `recent_age` (s) | 0–60 s | 61–300 s | over 300 s |
| Hashrate, 24 hours | `/api/workstatus`, `hashrate_1day` (TH/s) | 10 TH/s or more | 1–10 TH/s | under 1 TH/s |
| Latest block age | `/api/blockstatus`, `recent_age` (s, shown in hours) | 0–12 h | 12–24 h | over 24 h, or no block in 7 days |
| Latest payment status | `/api/payments`, `recent[0].status` | `OK` | — | any other status, or no payment in 3 days |

The measurements are in `config.json`.

## Serving

DataAccess serves the page at `/admin/` (`/admin` redirects there); see `src/admin.rs`.
`index.html`, `config.json` and `dashsnap.iife.js` are built into the binary, so rebuild after changing them.

The sources in `config.json` are relative (`/api/...`), so the page reads the API of the server it is served from.
