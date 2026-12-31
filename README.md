# JS8-MapAware

A lightweight map of every station [JS8Call](https://js8call.com) hears, with
no web browser needed. Receive only: it never makes the radio transmit.

A native Rust rebuild of the features of
[JS8Map Spotter](https://github.com/HamRadioMadeSimple/JS8MapSpotter) by KW3KW.
See [NOTICE.md](NOTICE.md).

![JS8-MapAware main window (made-up test callsigns)](docs/screenshot.png)

- Blue = you hear them, orange = they hear you too, gold ring = heard via heartbeat
- Diamonds for stations that sent a CommStat StatRep; numbered badges for MCForms
  (click to read the decoded form)
- Pink outline and dashed line for stations working each other
- Color tabs for the JS8Call groups (@MAGNET, @AMRRON…) each station sends to
- A searchable message log of everything heard
- Built-in offline world map, or detailed map tiles: download them inside the
  app (USGS National Map, or a tile server of your choice) or use your own
  (MBTiles or z/x/y folders)
- Places stations that never send a grid at their FCC / ISED licence address

## Install

### Ready-made download (easiest)

Get the file for your system from the
[Releases page](https://github.com/Dkane00/JS8-MapAware/releases/latest).
No Rust or compiling needed.

- **Linux** (64-bit PC, Ubuntu 22.04 / Mint 21 / Pop!_OS 22.04 or newer):
  download `js8-mapaware-…-linux-x86_64.tar.gz`, then in a terminal:

  ```sh
  tar xzf js8-mapaware-*-linux-x86_64.tar.gz
  cd js8-mapaware-*-linux-x86_64
  tools/install-linux.sh --desktop
  ```

  This puts JS8-MapAware in the menu and an icon on the desktop. To remove:
  `tools/install-linux.sh --uninstall` (your settings and data are kept).
- **Windows 10 / 11**: download
  `js8-mapaware-…-windows-x86_64.zip`, unzip it and double-click
  `js8-mapaware.exe`. Windows may warn about an unknown publisher the first
  time: click **More info**, then **Run anyway**.

The user manual (PDF) is in both downloads.

### Updating

From version 0.1.6, JS8-MapAware checks for a new version once a day when it starts.
Click **Update Now** and it downloads it, replaces itself and restarts. Your
settings and data are kept. **Settings ▸ Update** checks any time, and can turn
the check at startup off.

Version 0.1.5 and older can't update themselves: download the newer file once
and install it as above. A copy you built from source doesn't replace itself
either; it only tells you a new version is out.

### Build from source

Building it yourself takes one-time setup and a few minutes of compiling.

#### Linux (Debian, Ubuntu, Linux Mint, Pop!_OS…)

1. Install the build tools and git:

   ```sh
   sudo apt install build-essential git curl
   ```

2. Install Rust (answer **1** for the default install), then open a new terminal:

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

3. Download and build JS8-MapAware (the build takes a few minutes the first time):

   ```sh
   git clone https://github.com/Dkane00/JS8-MapAware.git
   cd JS8-MapAware
   cargo build --release
   ```

4. Install it for your user (no sudo needed):

   ```sh
   tools/install-linux.sh --desktop
   ```

   This copies the program to `~/.local/bin/js8-mapaware`, adds
   **JS8-MapAware** to the menu (Ham Radio / Internet) and, with `--desktop`,
   puts an icon on the desktop.

**To update:** in the `JS8-MapAware` folder run `git pull`, `cargo build --release`
and `tools/install-linux.sh` again.
**To remove:** `tools/install-linux.sh --uninstall` (your settings and data are kept).

#### Windows 10 / 11

1. Install **Rust** from <https://rustup.rs> (run `rustup-init.exe`). When it
   asks, let it install the **Visual Studio C++ Build Tools**; it needs them.
2. Install **Git** from <https://git-scm.com/download/win>.
3. Open **Command Prompt** and run:

   ```bat
   git clone https://github.com/Dkane00/JS8-MapAware.git
   cd JS8-MapAware
   cargo build --release
   ```

4. The program is `target\release\js8-mapaware.exe`. Double-click it to start,
   or right-click it and choose **Send to > Desktop (create shortcut)**.

Settings and data are kept in `AppData\Roaming\JS8-MapAware` in your user folder.

**To update:** `git pull` and `cargo build --release` again in the same folder.

### Then set up JS8Call

File > Settings > Reporting: tick *Enable TCP Server API* and *Accept TCP
Requests*, port 2442, and allow enough *TCP Max Connections* for every program
that connects (JS8-MapAware takes one).

Start JS8Call, then JS8-MapAware. The dot at the top left turns green when it
is connected.

## User manual

[docs/JS8-MapAware-User-Manual.pdf](docs/JS8-MapAware-User-Manual.pdf) (23 pages,
with screenshots).

## Using the map

Drag to move, scroll to zoom (double-click zooms in), click a station for its
details. Colors follow the system light/dark setting unless you pick one.

| Key | Action |
|---|---|
| `F` | Fit all stations |
| `U` | Show the United States (the **US** button) |
| `R` | Ask JS8Call for fresh station lists |
| `/` | Jump to the Find box (Enter centres on the station) |
| `L` | Callsign labels on / off |
| `M` | Message log open / closed |
| `D` | Dark / light map |
| `1` `2` `3` `4` | All / I hear / Mutual / Heard via heartbeat |
| `+` / `-` | Zoom in / out |
| `Esc` | Close the popup, clear Find |

The message log, the forms, the station info and the Settings windows are
separate desktop windows: drag them by the title bar anywhere, also off the
map window or onto another screen. They stay above the map window, and until
MapAware is closed they open again where you left them (the station info opens
next to the station). The keys above work in them too.

The **Settings** menu opens a small window for each group:

- **Connection and User** — where to find JS8Call, and your callsign and
  grid. *JS8Call IP address* and *JS8Call port* default to JS8Call's own
  127.0.0.1 and 2442; change them if JS8Call runs on another computer or you
  changed its TCP Server port, then press *Save and Connect* (*Use Defaults*
  goes back). `--host` / `--port` on the command line override them for that
  run. The callsign and grid come from JS8Call by default; untick *Use the
  callsign and grid from JS8Call* to type your own.
- **Map & Colors** — built-in map or map tiles, the tile folder, tile
  brightness in the dark theme, and Auto / Dark / Light colors.
- **Download Map Tiles** — download tiles for an area to use offline (see
  below).
- **Callsign Lookup** — download, update or delete the FCC / ISED data.
- **Groups** — the JS8Call groups watched, their colors (see below).
- **Update** — check for a new version, and whether to check at startup.
- **Grid Database** — how much is stored, clear the heard stations or the
  remembered grids (all of them, or only those not heard for 3 months,
  6 months, 1 year, 1 year 6 months or 2 years), and open the data folder.

A station drawn as a **diamond** instead of a dot sent a CommStat StatRep inside
the time filter (same colors as the dots; hollow when placed from a licence
address).
The station info says when, and who forwarded it if it came second-hand — it
still lists an older StatRep (up to 7 days) after the diamond goes away.
MapAware doesn't show the report itself — read it in CommStat.

A small colored badge with a number, such as **104**, means the station sent
that MCForm (JS8Spotter / SitRepNet micro form) inside the time filter. The color is the form's
series, like Spotter: teal 1xx station / net, orange 3xx situation, purple
5xx area assessment, blue 7xx group forms, gray others. With labels off it is
a small colored corner on the dot.
**Click the badge to read the form** — MapAware decodes it against the form
file and shows each question with its answer, the typed fields, the comment
and when it was filled in (on the sender's own clock — MCForms don't carry
UTC). The station info lists the station's forms with an
**Open form** link. 34 forms are built in; to add or update one, put its
`.txt` file in `~/.local/share/JS8-MapAware/forms` (read when MapAware
starts — the form window's **Open forms folder** button opens it).

Teal dashed lines join two other stations working each other (heard in the
time window), and both callsigns get a pink outline — dimmer once the QSO is
15 minutes old, and line and outline go away after 30 minutes; the station info says who
they are working (click the call to jump there). These come from every
decoded frame JS8Call reports, not only messages to you.

The **Labels** menu has a tick box for each kind of label: callsigns, StatRep
diamonds, MCForm badges, the pink QSO outline, place names and the legend. The **Lines**
menu chooses the lines from you to mutual stations and the QSO lines.

**Groups.** MapAware watches the JS8Call groups (such as @MAGNET or
@AMRRON) set in JS8Call's Callsign Groups — read from JS8Call's settings the
first time it starts, from every JS8Call copy on the computer. A station counts
as a member of a group once it is heard sending to it in the time window, and
its callsign gets a colored tab on the left for each group (up to three). The
**Groups** button in the top bar shows one group's members only (the button
then reads "@MAGNET only"; pick "All stations" to go back), and turns the tabs
on or off. **Settings ▸ Groups** changes the colors, adds or removes groups, and
can add the groups set in JS8Call again.

The **Log** button (or `M`) opens the **Message Log**: every message heard in
the last 7 days, newest first, with time, frequency, SNR, sender, who it was
to, its type and the text. The type buttons along the top filter it
(StatRep, MCForm, QSO, Group, Query, Auto = what JS8Call sends by itself, and
Other), with a count on each. **Find** searches callsigns and words; the time
choice and "This band only" narrow it further. Click a callsign to show that
station on the map; click **Open** on an MCForm to read it. StatReps show only
that one was sent — read them in CommStat. The same message heard twice
(directed and band activity) is listed once. The station info's
**Message log** button opens the log for that station.

Hover over your callsign to see JS8Call's frequency: only stations on that
band are shown.

Window settings (view, filter, time window, theme, tile folder) are saved in
`~/.config/JS8-MapAware/settings.json`; your callsign and grid are kept in
the database.

## Licence data

Open **Settings → Callsign Lookup** and click **Download** (or run
`js8-mapaware --update-licences`). It downloads about 200 MB — the FCC and
ISED amateur licence files and the GeoNames ZIP / postal code lists — builds
`~/.local/share/JS8-MapAware/licences.db` (about 50 MB, only active
licences) and deletes the downloads. It never updates by itself: click
**Update now** when you want newer data (the FCC file is renewed every Sunday).

## Command-line options

```sh
js8-mapaware [--host 127.0.0.1] [--port 2442] [--console] [--db FILE] [--dump FILE]
```

- `--console` — print the station list in the terminal instead of the map
  (Linux; a Windows release build has no terminal window to print to).
- `--version` — print the version and exit.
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

`fake_js8call` plays made-up stations (heartbeats, CQs, SNR reports, StatReps,
MCForms, QSOs) and prints any request it doesn't expect. `--demo` gives each
station one fixed role, for screenshots.

`cargo test` runs the unit tests. Note it does not rebuild the program
itself: run `cargo build` before trying a change.

## Built-in map

`assets/basemap.json` is made from Natural Earth (public domain) by
`tools/make_basemap.py`; its header says which four files to download.

## Version history

- **0.1.6** (2026-12-30) — JS8-MapAware updates itself: it checks for a new
  version once a day at startup, and *Settings ▸ Update* checks any time.
  A pop-out window no longer crashes the program on a screen that reports no
  size. User manual updated.
- **0.1.5** (2026-12-24) — the message log, forms, station info and Settings
  windows are separate desktop windows: they can be moved off the map window
  or onto another screen. User manual updated.
- **0.1.4** (2026-12-22) — an MCForm's fill-in time is shown as the
  sender's own clock time ("sender's clock"), not UTC: the `#MDHm` code is
  the sender's local time. User manual updated.
- **0.1.3** (2026-12-22) — JS8Call's IP address and port can be set in the
  app: *Settings ▸ Connection and User* (was *User Info*), default 127.0.0.1
  port 2442. Menu items lose their "…"; the Groups menu's *Edit groups* is now
  *Groups List*. User manual updated.
- **0.1.2** (2026-12-21) — StatRep diamonds and MCForm badges only count
  reports inside the time filter.
- **0.1.1** (2026-12-19) — download map tiles inside the app
  (*Settings ▸ Download Map Tiles*): USGS National Map (Topo, Imagery or
  Shaded relief) or a tile server of your choice, for the map view or a box
  you draw. User manual updated.
- **0.1.0** (2026-12-18) — first release, with ready-made Linux and Windows
  downloads.

## Development status

- **Phase 1 (done):** connects to JS8Call, keeps 7 days of stations, and works
  out heard / mutual / heard via heartbeat with SNR both ways.
- **Phase 2 (done, first version):** the map window. Built-in offline world map
  (Natural Earth), station dots colored like Spotter's (blue = I hear,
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
- **Phase 3, map tiles (done):** choose any tile folder from the **Map**
  menu (top right). A folder of `.mbtiles` files (like SitRepMapper's) loads
  them all, tried in name order, so an overview file and detail files work
  together; a folder without them is read as `z/x/y.png` / `.jpg` tiles.
  Missing zoom levels are filled by scaling up the nearest lower-zoom tile.
  The folder is remembered; switch back to the built-in map any time.
- **Map tile downloader (done 2026-12-18):** *Settings ▸ Download Map Tiles*
  saves tiles into an `.mbtiles` file (TMS rows, like SitRepMapper's).
  Default source: the **USGS National Map** (Topo, Imagery or Shaded relief;
  public domain, US only, zoom 0–16). Or any tile server address with `{z}`,
  `{x}`, `{y}` (or `{-y}`) — only one whose terms allow downloading. Area =
  the map view or a box dragged on the map; tile count and size shown first
  (confirm over 100,000, limit 1,000,000). Four downloads at a time, retries
  when the server is busy, tiles already in the file skipped (so Stop and
  download again carries on). The map switches to the folder when done.
- Phase 4 (started): StatRep diamonds, MCForms (badge + decoded form window), QSO lines between other stations, message log, group colors and group filter. Phase 4 done.

### To do

- [x] **Download map tiles inside JS8-MapAware** (done 2026-12-18).

## JS8Call API notes (learned on the air)

- JS8Call answers only the **first** of several requests that arrive in one
  burst. JS8-MapAware sends them 0.3 s apart.
- JS8Call Subspace Edition adds a `HISTORY` list to each band activity entry:
  earlier decodes at that offset, sometimes from other stations. They carry
  SNR reports that prove who hears us.
- Most stations never send a grid. On 2026-12-11 only 1 of 30 stations in
  JS8Call's call list had one, so placing the rest needs the FCC / Canadian
  licence lookup (planned).
