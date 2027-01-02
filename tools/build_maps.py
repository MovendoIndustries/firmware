#!/usr/bin/env python3
"""Deterministic offline OSM → Movendo v1 package/catalog builder (stdlib only).

For PBF input install osmium-tool; only the selected bounding box is materialized.
The source extract must be distributed under ODbL alongside published packages.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
import zlib

ATTRIBUTION = "© OpenStreetMap contributors"
LICENSE = "ODbL-1.0"


def encoded(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def project(lon, lat, z):
    lat = math.radians(max(-85.05112878, min(85.05112878, lat)))
    n = 2 ** z
    return ((lon + 180) / 360 * n, (1 - math.asinh(math.tan(lat)) / math.pi) / 2 * n)


def read_osm(path):
    nodes, ways, routes = {}, {}, set()
    # Clear the root too: clearing each node leaves millions of empty elements
    # attached to the root when processing a whole province.
    context = ET.iterparse(path, events=("start", "end"))
    _, root = next(context)
    for event, elem in context:
        if event != "end" or elem.tag not in ("node", "way", "relation"):
            continue
        tags = {t.attrib["k"]: t.attrib["v"] for t in elem.findall("tag")}
        ident = elem.attrib["id"]
        if elem.tag == "node":
            nodes[ident] = (float(elem.attrib["lon"]), float(elem.attrib["lat"]), tags)
        elif elem.tag == "way":
            ways[ident] = ([n.attrib["ref"] for n in elem.findall("nd")], tags)
        elif tags.get("route") == "bicycle":
            routes.update(m.attrib["ref"] for m in elem.findall("member") if m.attrib["type"] == "way")
        elem.clear()
        root.clear()
    return nodes, ways, routes


# Minimum street and name zooms.
ROADS = {
    "motorway": (12, 14), "trunk": (12, 14), "primary": (12, 14),
    "secondary": (12, 14), "tertiary": (13, 14), "cycleway": (14, 15),
    "residential": (14, 15), "living_street": (14, 15), "unclassified": (14, 15),
    "service": (16, 17), "track": (16, 17), "pedestrian": (14, 15),
    "footway": (16, 17), "path": (16, 17), "steps": (17, 17),
}


def street(tags):
    highway = tags["highway"]
    road = highway.removesuffix("_link")
    if road not in ROADS or tags.get("area") == "yes":
        return None
    if road in ("path", "footway") and tags.get("bicycle") == "designated":
        road = "cycleway"
    direction = tags.get("oneway:bicycle", tags.get("oneway"))
    if tags.get("cycleway", "").startswith("opposite") and "oneway:bicycle" not in tags:
        direction = "no"
    if direction is None and tags.get("junction") == "roundabout":
        direction = "yes"
    return dict(road=road, name=(tags.get("name") or tags.get("ref", ""))[:64],
                direction={"yes": 1, "true": 1, "1": 1, "-1": -1}.get(direction, 0))


def at_zoom(f, z):
    kind = f["kind"]
    if kind == "place":
        lo, hi = {"city": (12, 13), "town": (12, 13), "village": (12, 14),
                  "suburb": (13, 14), "neighbourhood": (14, 14)}[f["place"]]
        return f if lo <= z <= hi else None
    if "road" in f:
        start, named = ROADS[f["road"]]
        if z < start:
            return None
        f = f.copy()
        if z < named or not f["name"]:
            del f["name"]
        if z < 16 or not f["direction"]:
            del f["direction"]
    return f


def features(path, legacy):
    nodes, ways, routes = read_osm(path)
    result = []
    for ident, (refs, tags) in ways.items():
        # Skip incomplete ways instead of connecting gaps with invented roads.
        if len(refs) < 2 or any(n not in nodes for n in refs):
            continue
        pts = [[nodes[n][0], nodes[n][1]] for n in refs]
        kinds = []
        highway = tags.get("highway")
        if tags.get("natural") == "water" or tags.get("waterway") == "riverbank":
            kinds.append("water")
        elif tags.get("waterway") in ("river", "canal", "stream"):
            kinds.append("waterline")
        if tags.get("leisure") in ("park", "garden") or tags.get("landuse") in ("forest", "grass", "meadow", "recreation_ground"):
            kinds.append("park")
        if legacy and highway and highway not in ("motorway", "motorway_link", "construction", "proposed"):
            kinds.append("cycleway" if highway == "cycleway" or tags.get("bicycle") == "designated" else "road")
            if tags.get("surface") in ("unpaved", "gravel", "dirt", "sand", "ground", "compacted", "fine_gravel", "cobblestone"):
                kinds.append("unpaved")
        if not legacy and highway and (details := street(tags)):
            kind = "cycleway" if details["road"] == "cycleway" else "road"
            result.append(dict(kind=kind, points=pts, **details))
            if tags.get("surface") in ("unpaved", "gravel", "dirt", "sand", "ground", "compacted", "fine_gravel", "cobblestone"):
                result.append(dict(kind="unpaved", points=pts, **details))
        if ident in routes:
            kinds.append("route")
        for kind in kinds:
            result.append({"kind": kind, "points": pts})
    for lon, lat, tags in nodes.values():
        if not legacy and tags.get("place") in ("city", "town", "village", "suburb", "neighbourhood") and tags.get("name"):
            result.append(dict(kind="place", place=tags["place"], name=tags["name"][:64], points=[[lon, lat]]))
        if tags.get("amenity") == "bicycle_repair_station" or (
                tags.get("shop") == "bicycle" and tags.get("service:bicycle:repair") == "yes"):
            result.append({"kind": "repair", "points": [[lon, lat]]})
        label = tags.get("rcn_ref") or tags.get("lcn_ref")
        if label:
            result.append({"kind": "junction", "points": [[lon, lat]], "label": label[:8]})
    return result


def build(source, output, region_id, version, bounds, zooms, source_url, legacy, overview):
    print("Reading cycling geometry", file=sys.stderr)
    all_features = features(source, legacy)
    index, blobs, offset = [], [], 0
    for z in zooms:
        print(f"Building zoom {z}: {len(all_features)} features", file=sys.stderr)
        west, south, east, north = overview if overview and z < 15 else bounds
        x0, y0 = project(west, north, z)
        x1, y1 = project(east, south, z)
        tiles = {(x, y): [] for x in range(math.floor(x0), math.ceil(x1)) for y in range(math.floor(y0), math.ceil(y1))}
        if len(index) + len(tiles) > 100000:
            raise ValueError("region exceeds v1 tile limit; split it into smaller regions")
        margin = .008 if legacy else 12 / 256
        for original in all_features:
            f = at_zoom(original, z)
            if not f:
                continue
            if z < 15 and f["kind"] in ("repair", "junction", "unpaved"):
                continue
            points = [project(*p, z) for p in f["points"]]
            if not legacy and z <= 15 and len(points) > 2:
                # Radial simplification in projected pixels, preserving endpoints.
                kept = [points[0]]
                for point in points[1:-1]:
                    if math.dist(kept[-1], point) * 256 >= 1.25:
                        kept.append(point)
                if len(kept) == 1 and math.dist(kept[0], points[-1]) * 256 < 1:
                    continue
                points = kept + [points[-1]]
            fx0, fy0 = map(min, zip(*points))
            fx1, fy1 = map(max, zip(*points))
            if not legacy and z <= 15 and f["kind"] in ("park", "water"):
                if (fx1 - fx0) * (fy1 - fy0) * 256**2 < {12: 40, 13: 20, 14: 8}.get(z, 3):
                    continue
            # Tile extent filtering preserves complete polygon/line geometry and
            # lets the renderer clip edges. A symbol margin prevents seam gaps.
            for x in range(max(math.floor(x0), math.floor(fx0 - margin)), min(math.ceil(x1), math.floor(fx1 + margin) + 1)):
                for y in range(max(math.floor(y0), math.floor(fy0 - margin)), min(math.ceil(y1), math.floor(fy1 + margin) + 1)):
                    # Keep shared geometry references while bucketing. Materialize
                    # tile-local coordinates for only one tile at a time.
                    tiles[x, y].append((f, points))
        for (x, y), candidates in sorted(tiles.items()):
            fs = [{**f, "points": [[round((px - x) * 256, 2), round((py - y) * 256, 2)] for px, py in points]}
                  for f, points in candidates]
            tile = {"features": [f for f in fs if f["kind"] != "place"]}
            places = [f for f in fs if f["kind"] == "place"]
            if places:
                tile["places"] = places
            raw = encoded(tile)
            blob = zlib.compress(raw, level=9)
            if len(raw) > 1024 * 1024 or len(blob) > 256 * 1024:
                raise ValueError(f"tile {z}/{x}/{y} exceeds v1 limits ({len(raw)} raw, {len(blob)} compressed); use smaller regions/higher minimum zoom")
            index.append(dict(z=z, x=x, y=y, offset=offset, length=len(blob), raw_length=len(raw), sha256=hashlib.sha256(blob).hexdigest()))
            blobs.append(blob)
            offset += len(blob)
            if offset > 512 * 1024 * 1024:
                raise ValueError("package exceeds v1 limit; split the region")
    manifest = encoded(dict(schema=1, region_id=region_id, version=version, bounds=bounds,
                            attribution=ATTRIBUTION, license=LICENSE, source_url=source_url, tiles=index))
    if len(manifest) > 4 * 1024 * 1024:
        raise ValueError("manifest exceeds v1 limit")
    data = b"MVMAP001" + struct.pack("<I", len(manifest)) + manifest + b"".join(blobs)
    if len(data) > 512 * 1024 * 1024:
        raise ValueError("package exceeds v1 limit")
    output.write_bytes(data)
    return dict(version=version, size=len(data), sha256=hashlib.sha256(data).hexdigest(), url=output.name)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("source", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--region-id", required=True)
    p.add_argument("--name", required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--bounds", required=True, help="west,south,east,north")
    p.add_argument("--zooms")
    p.add_argument("--legacy", action="store_true", help="reproduce original v1 fixtures")
    p.add_argument("--filtered", action="store_true", help="reuse a prefiltered PBF verbatim")
    p.add_argument("--overview-bounds", help="expanded source coverage for zooms below 15")
    p.add_argument("--source-url", required=True)
    a = p.parse_args()
    for value in (a.region_id, a.version):
        if not re.fullmatch(r"[A-Za-z0-9_.-]{1,80}", value) or value in (".", ".."):
            p.error("invalid region ID or version")
    bounds = list(map(float, a.bounds.split(",")))
    if len(bounds) != 4 or not (-180 <= bounds[0] < bounds[2] <= 180 and -85.05112878 <= bounds[1] < bounds[3] <= 85.05112878):
        p.error("invalid bounds")
    overview = list(map(float, a.overview_bounds.split(","))) if a.overview_bounds else None
    if overview is not None and not (len(overview) == 4 and -180 <= overview[0] <= bounds[0]
            and -85.05112878 <= overview[1] <= bounds[1] and bounds[2] <= overview[2] <= 180
            and bounds[3] <= overview[3] <= 85.05112878):
        p.error("overview must contain detailed bounds")
    if not a.zooms:
        a.zooms = "14,15,16" if a.legacy else "12,13,14,15,16,17"
    zooms = sorted(set(map(int, a.zooms.split(","))))
    if not zooms or min(zooms) < 0 or max(zooms) > 22:
        p.error("invalid zooms")
    a.output.mkdir(parents=True, exist_ok=True)
    output = a.output / f"{a.region_id}-{a.version}.mvmap"
    if a.source.suffix == ".pbf":
        # osmium smart extract includes complete ways and route relations.
        with tempfile.TemporaryDirectory(dir=a.output) as temp:
            cropped = Path(temp) / "region.osm.pbf"
            filtered = Path(temp) / "cycling.osm.pbf"
            xml = Path(temp) / "region.osm"
            if a.filtered:
                filtered = a.source
            else:
                subprocess.run(["osmium", "extract", "-b", a.overview_bounds or a.bounds, "-s", "smart", str(a.source), "-o", str(cropped)], check=True)
                # Exclude buildings/addresses and their otherwise-unused millions of
                # nodes before XML/Python. Referenced geometry is retained by osmium.
                subprocess.run(["osmium", "tags-filter", str(cropped),
                                "w/highway", "w/waterway", "w/natural=water", "w/leisure=park,garden",
                                "w/landuse=forest,grass,meadow,recreation_ground", "r/route=bicycle",
                                "n/amenity=bicycle_repair_station", "n/shop=bicycle", "n/rcn_ref", "n/lcn_ref",
                                "n/place=city,town,village,suburb,neighbourhood", "-o", str(filtered)], check=True)
            subprocess.run(["osmium", "cat", str(filtered), "-o", str(xml)], check=True)
            package = build(xml, output, a.region_id, a.version, bounds, zooms, a.source_url, a.legacy, overview)
            database = output.with_suffix(".source.osm.pbf")
            shutil.copyfile(filtered, database)
    else:
        package = build(a.source, output, a.region_id, a.version, bounds, zooms, a.source_url, a.legacy, overview)
        database = output.with_suffix(".source.osm")
        shutil.copyfile(a.source, database)
    package["database_url"] = database.name
    catalog_path = a.output / "catalog.json"
    catalog = json.loads(catalog_path.read_text()) if catalog_path.exists() else dict(
        schema=1, attribution=ATTRIBUTION, license=LICENSE, source_url=a.source_url,
        regions=[dict(id=i, name=n, parent_id=parent, bounds=bounds, package=None) for i, n, parent in
                 [("europe", "Europe", None), ("nl", "Netherlands", "europe"), ("nl-utrecht", "Utrecht", "nl")]])
    catalog["regions"] = [r for r in catalog["regions"] if r["id"] != a.region_id]
    catalog["regions"].append(dict(id=a.region_id, name=a.name, parent_id="nl-utrecht", bounds=bounds, package=package))
    for parent in ("nl-utrecht", "nl", "europe"):
        children = [r["bounds"] for r in catalog["regions"] if r["parent_id"] == parent]
        folder = next(r for r in catalog["regions"] if r["id"] == parent)
        folder["bounds"] = [min(b[0] for b in children), min(b[1] for b in children),
                            max(b[2] for b in children), max(b[3] for b in children)]
    catalog_path.write_bytes(encoded(catalog) + b"\n")
    (a.output / "NOTICE.txt").write_text(f"{ATTRIBUTION}\nhttps://www.openstreetmap.org/copyright\n{LICENSE}\nSource: {a.source_url}\nDistribute the corresponding derived database under ODbL.\n")
    print(json.dumps(package))


if __name__ == "__main__":
    main()
