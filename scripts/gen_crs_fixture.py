#!/usr/bin/env python3
"""Generate CRS reference fixtures with pyproj (run: python3 -I scripts/gen_crs_fixture.py)."""
import csv
import os
import random

from pyproj import CRS, Transformer
import pyproj

EPSGS = [3857, 32748, 32749, 32750, 23830, 23831, 23832, 23833, 23834, 23835, 28992]
N = 50
SEED = 20261207

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
out = os.path.join(root, "tests", "fixtures", "crs")
os.makedirs(out, exist_ok=True)

rng = random.Random(SEED)
rows, protos, notes = [], [], []
for epsg in EPSGS:
    crs = CRS.from_epsg(epsg)
    b = crs.area_of_use.bounds  # west, south, east, north
    w, s, e, n = b
    mx, my = (e - w) * 0.1, (n - s) * 0.1
    w, e, s, n = w + mx, e - mx, s + my, n - my
    if epsg == 3857:
        s, n = -80.0, 80.0
        w, e = -170.0, 170.0
    tr = Transformer.from_crs(4326, epsg, always_xy=True)
    for _ in range(N):
        lon = rng.uniform(w, e)
        lat = rng.uniform(s, n)
        x, y = tr.transform(lon, lat)
        rows.append((epsg, f"{lon:.10f}", f"{lat:.10f}", f"{x:.4f}", f"{y:.4f}"))
    protos.append((epsg, crs.to_proj4()))
    notes.append((epsg, tr.description, tr.definition))

with open(os.path.join(out, "wgs84_to_projected.csv"), "w", newline="") as f:
    wr = csv.writer(f, lineterminator="\n")
    wr.writerow(["epsg", "lon", "lat", "x", "y"])
    wr.writerows(rows)
with open(os.path.join(out, "proj4.csv"), "w", newline="") as f:
    wr = csv.writer(f, lineterminator="\n")
    wr.writerow(["epsg", "proj4"])
    wr.writerows(protos)

print("pyproj", pyproj.__version__, "PROJ", pyproj.proj_version_str)
for epsg, d, df in notes:
    print(epsg, "|", d, "|", df)
