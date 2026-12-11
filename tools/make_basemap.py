#!/usr/bin/env python3
"""Build assets/basemap.json, JS8-MapAware's built-in offline world map,
from Natural Earth GeoJSON files (public domain, naturalearthdata.com).

Download these four files from
https://github.com/nvkelso/natural-earth-vector/tree/master/geojson
into one folder, then run:

    python3 tools/make_basemap.py FOLDER

    ne_50m_admin_0_countries.geojson
    ne_50m_admin_1_states_provinces_lines.geojson
    ne_50m_lakes.geojson
    ne_10m_populated_places_simple.geojson

Output (coordinates as flat [lon, lat, lon, lat, ...] lists, 3 decimals):
    land     list of polygons, each [outer ring, hole, hole, ...]
    lakes    same
    states   list of lines (state / province borders)
    countries  label points: n name, x lon, y lat, z first zoom to show
    places     n name, x, y, z first zoom to show, p population, c capital 1/0
"""
import json
import os
import sys


def ring(coords):
    flat = []
    for lon, lat, *_ in coords:
        flat += [round(lon, 3), round(lat, 3)]
    # drop repeated points left by rounding
    out = flat[:2]
    for i in range(2, len(flat), 2):
        if flat[i:i + 2] != out[-2:]:
            out += flat[i:i + 2]
    return out


def polygons(geom):
    if geom["type"] == "Polygon":
        return [geom["coordinates"]]
    if geom["type"] == "MultiPolygon":
        return geom["coordinates"]
    return []


def lines(geom):
    if geom["type"] == "LineString":
        return [geom["coordinates"]]
    if geom["type"] == "MultiLineString":
        return geom["coordinates"]
    return []


def load(folder, name):
    with open(os.path.join(folder, name), encoding="utf-8") as f:
        return json.load(f)["features"]


def main(folder):
    out = {"land": [], "lakes": [], "states": [], "countries": [], "places": []}

    for f in load(folder, "ne_50m_admin_0_countries.geojson"):
        for poly in polygons(f["geometry"]):
            rings = [ring(r) for r in poly]
            rings = [r for r in rings if len(r) >= 6]
            if rings:
                out["land"].append(rings)
        p = f["properties"]
        out["countries"].append({
            "n": p["NAME"], "x": round(p["LABEL_X"], 3), "y": round(p["LABEL_Y"], 3),
            "z": p.get("MIN_LABEL") or 3,
        })

    for f in load(folder, "ne_50m_lakes.geojson"):
        for poly in polygons(f["geometry"]):
            rings = [r for r in (ring(r) for r in poly) if len(r) >= 6]
            if rings:
                out["lakes"].append(rings)

    for f in load(folder, "ne_50m_admin_1_states_provinces_lines.geojson"):
        for ln in lines(f["geometry"]):
            r = ring(ln)
            if len(r) >= 4:
                out["states"].append(r)

    for f in load(folder, "ne_10m_populated_places_simple.geojson"):
        p = f["properties"]
        lon, lat = f["geometry"]["coordinates"][:2]
        out["places"].append({
            "n": p["name"], "x": round(lon, 3), "y": round(lat, 3),
            "z": p.get("min_zoom") or 10, "p": max(0, p.get("pop_max") or 0),
            "c": 1 if p.get("adm0cap") else 0,
        })
    out["places"].sort(key=lambda q: -q["p"])

    here = os.path.dirname(os.path.abspath(__file__))
    dest = os.path.join(here, "..", "assets", "basemap.json")
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    with open(dest, "w", encoding="utf-8") as f:
        json.dump(out, f, separators=(",", ":"), ensure_ascii=False)
    print(dest, os.path.getsize(dest), "bytes:",
          {k: len(v) for k, v in out.items()})


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
