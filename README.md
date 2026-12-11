# JS8-MapAware

A lightweight map of every station [JS8Call](https://js8call.com) hears, with
no web browser needed. Receive only: it never makes the radio transmit.

A native Rust rebuild of the features of
[JS8Map Spotter](https://github.com/HamRadioMadeSimple/JS8MapSpotter) by KW3KW.
See [NOTICE.md](NOTICE.md).

## Status

- **Phase 1 (done):** connects to JS8Call, keeps 7 days of stations, and works
  out heard / mutual / heard via heartbeat with SNR both ways.
- **Phase 2 (done, first version):** the map window. Built-in offline world map
  (Natural Earth), station dots coloured like Spotter's (blue = I hear,
  orange = mutual, gold ring = heard via heartbeat), callsign labels that grow
  with zoom, lines from you to mutual stations, and a popup per station with
  SNR both ways, distance and bearing, frequency, times and recent messages.
  Stations with no grid are listed under the map.
- **Station locations (done):** each station is placed by, in order:
  1. **the grid JS8Call gives** (its GRID field: heartbeats, CQs, GRID
     messages), then a grid the station sent in a message;
  2. **the callsign cache** — every grid heard is remembered for good
     (`grid_cache` table); an entry only changes when that station is heard
     with a different grid;
  3. **its licence address** — FCC (US, by ZIP code) or ISED (Canada, by
     postal area). Drawn as a hollow ring, since it is only approximate.
- Next: added map tiles (MBTiles).

## Licence data

Click **Download licence data** in the bottom bar (or run
`js8-mapaware --update-licences`). It downloads about 200 MB — the FCC and
ISED amateur licence files and the GeoNames ZIP / postal code lists — builds
`~/.local/share/JS8-MapAware/licences.db` (about 50 MB, only active
licences) and deletes the downloads. It never updates by itself: click
**Update** when you want newer data (the FCC file is renewed every Sunday).

## Using the map

Drag to move, scroll to zoom (double-click zooms in), click a station for its
details. Colours follow the system light/dark setting unless you pick one.

| Key | Action |
|---|---|
| `F` | Fit all stations |
| `R` | Ask JS8Call for fresh station lists |
| `/` | Jump to the Find box (Enter centres on the station) |
| `L` | Labels on / off |
| `D` | Dark / light map |
| `1` `2` `3` `4` | All / I hear / Mutual / Heard via heartbeat |
| `+` / `-` | Zoom in / out |
| `Esc` | Close the popup, clear Find |

Settings (view, filter, time window, theme) are saved in
`~/.config/JS8-MapAware/settings.json`.

## JS8Call settings

File > Settings > Reporting: tick *Enable TCP Server API* and *Accept TCP
Requests*, port 2442, and allow enough *TCP Max Connections* for every program
that connects (JS8-MapAware takes one).

## Run

```sh
cargo run --release -- [--host 127.0.0.1] [--port 2442] [--console] [--db FILE] [--dump FILE]
```

- `--console` — print the station list in the terminal instead of the map.
- `--update-licences` — download the FCC / ISED data now and exit.
- `--licences-from DIR` — build it from `l_amat.zip`, `amateur_delim.zip`,
  `US.zip` and `CA.zip` already in DIR.
- `--window` — with `--console`: how far back to show stations (default 120 minutes).
- `--db` — data file (default `~/.local/share/JS8-MapAware/mapaware.db`).
- `--dump` — save every line JS8Call sends, for checking message formats.

## Test without a radio

```sh
cargo run --bin fake_js8call -- --port 2443 --fast
cargo run -- --port 2443 --db /tmp/test.db
```

`fake_js8call` plays made-up stations (heartbeats, CQs, SNR reports) and
prints any request it doesn't expect.

`cargo test` runs the unit tests. Note it does not rebuild the program
itself: run `cargo build` before trying a change.

## Built-in map

`assets/basemap.json` is made from Natural Earth (public domain) by
`tools/make_basemap.py`; its header says which four files to download.

## JS8Call API notes (learned on the air)

- JS8Call answers only the **first** of several requests that arrive in one
  burst. JS8-MapAware sends them 0.3 s apart.
- JS8Call Subspace Edition adds a `HISTORY` list to each band activity entry:
  earlier decodes at that offset, sometimes from other stations. They carry
  SNR reports that prove who hears us.
- Most stations never send a grid. On 2026-12-11 only 1 of 30 stations in
  JS8Call's call list had one, so placing the rest needs the FCC / Canadian
  licence lookup (planned).
