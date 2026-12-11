# Credits

JS8-MapAware is Copyright (C) 2026 David (W6MZT) and is licensed under the GNU
General Public License version 3 or later (see [LICENSE](LICENSE)).

## Based on JS8Map Spotter

JS8-MapAware is a native, browser-free rebuild of the features of
**JS8Map Spotter** by **MJ Jordan (KW3KW)**, Ham Made Simple, GPL-3.0:
<https://github.com/HamRadioMadeSimple/JS8MapSpotter>

The rules for reading JS8Call's messages and deciding which stations are
heard, mutual or heard via heartbeat follow Spotter's code. JS8-MapAware is
written from scratch in Rust and contains no Spotter source code, but it is
built from Spotter's design, so it keeps Spotter's licence and credits KW3KW.

## Map data

The built-in map (`assets/basemap.json`) is made from **Natural Earth** data,
which is in the public domain: <https://www.naturalearthdata.com>

## Licence data (downloaded by the user, not included)

- US amateur licences: FCC Universal Licensing System, public data.
- Canadian amateur licences: Innovation, Science and Economic Development
  Canada (ISED), published under the Open Government Licence – Canada.
- ZIP / postal code positions: **GeoNames** (<https://www.geonames.org>),
  licensed under Creative Commons Attribution 4.0.

## Related software

**JS8Call** by KN4CRD and contributors, GPL-3.0. JS8-MapAware talks to it over
its TCP API (receive only) and includes none of its code. It is not affiliated
with or endorsed by the JS8Call project.
