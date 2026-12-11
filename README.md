# JS8-MapAware

A lightweight map of every station [JS8Call](https://js8call.com) hears, with
no web browser needed. Receive only: it never makes the radio transmit.

A native Rust rebuild of the features of
[JS8Map Spotter](https://github.com/HamRadioMadeSimple/JS8MapSpotter) by KW3KW.
See [NOTICE.md](NOTICE.md).

## Status

**Phase 1 (done):** connects to JS8Call, keeps 7 days of stations, and works
out heard / mutual / heard via heartbeat with SNR both ways. For now it prints
the station list in the terminal; the map comes in Phase 2.

## JS8Call settings

File > Settings > Reporting: tick *Enable TCP Server API* and *Accept TCP
Requests*, port 2442, and allow enough *TCP Max Connections* for every program
that connects (JS8-MapAware takes one).

## Run

```sh
cargo run --release -- [--host 127.0.0.1] [--port 2442] [--window MINUTES] [--db FILE] [--dump FILE]
```

- `--window` — how far back to show stations (default 120 minutes).
- `--db` — data file (default `~/.local/share/JS8-MapAware/mapaware.db`).
- `--dump` — save every line JS8Call sends, for checking message formats.

## Test without a radio

```sh
cargo run --bin fake_js8call -- --port 2443 --fast
cargo run -- --port 2443 --db /tmp/test.db
```

`fake_js8call` plays made-up stations (heartbeats, CQs, SNR reports) and
prints any request it doesn't expect.

`cargo test` runs the unit tests.

## JS8Call API notes (learned on the air)

- JS8Call answers only the **first** of several requests that arrive in one
  burst. JS8-MapAware sends them 0.3 s apart.
- JS8Call Subspace Edition adds a `HISTORY` list to each band activity entry:
  earlier decodes at that offset, sometimes from other stations. They carry
  SNR reports that prove who hears us.
- Most stations never send a grid. On 2026-12-11 only 1 of 30 stations in
  JS8Call's call list had one, so placing the rest needs the FCC / Canadian
  licence lookup (planned).
