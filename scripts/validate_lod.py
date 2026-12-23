"""Validate CityJSON fixtures with cjval (schema) and val3dity (geometry).

tests/fixtures/lod/valid/*.city.json   must pass both validators.
tests/fixtures/lod/invalid/<code>-*.city.json must pass cjval and fail val3dity
with error <code> (e.g. 307-*.city.json expects POLYGON_WRONG_ORIENTATION).

Both tools exit 0 whatever the verdict, so this reads their JSON reports.
--generated DIR: every *.city.json in DIR (the app's own exports, written by
`WANGUNGIS_LOD_OUT=DIR cargo test -p wangungis-io --test cityjson --test lod3_set`)
must pass both too. Without a fixtures_dir, only the generated files are checked.
Usage: python scripts/validate_lod.py [fixtures_dir] [--generated DIR]
"""

import argparse
import json
import pathlib
import subprocess
import sys
import tempfile


def cjval_clean(path):
    """Schema valid and no warnings (duplicate/unused vertices, extra root properties)."""
    out = subprocess.run(["cjval", "--report", str(path)], capture_output=True, text=True, check=True)
    report = json.loads(out.stdout)
    return report["valid"] and not report["has_warnings"]


def val3dity_report(path, options=()):
    with tempfile.TemporaryDirectory() as tmp:
        report = pathlib.Path(tmp) / "report.json"
        subprocess.run(["val3dity", *options, "--report", str(report), str(path)], capture_output=True, check=True)
        return json.loads(report.read_text())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("fixtures", nargs="?", default=None)
    ap.add_argument("--generated", default=None)
    args = ap.parse_args()
    if args.fixtures is None and args.generated is None:
        args.fixtures = "tests/fixtures/lod"

    valid, invalid, generated = [], [], []
    if args.fixtures is not None:
        root = pathlib.Path(args.fixtures)
        valid = sorted((root / "valid").glob("*.city.json"))
        invalid = sorted((root / "invalid").glob("*.city.json"))
        if not valid or not invalid:
            sys.exit(f"need fixtures in both {root}/valid and {root}/invalid")
    if args.generated is not None:
        generated = sorted(pathlib.Path(args.generated).glob("*.city.json"))
        if not generated:
            sys.exit(f"no *.city.json in {args.generated}")

    failures = 0
    for path in valid + invalid + generated:
        schema = cjval_clean(path)
        # An installation sits flush against its building; on a turned wall the 1 mm grid
        # makes the two overlap by less than a millimetre (val3dity 601 at its default 0).
        # Every other file keeps the default.
        flush = path in generated and '"BuildingInstallation"' in path.read_text(encoding="utf-8")
        r = val3dity_report(path, ["--overlap_tol", "0.001"] if flush else [])
        checked = sum(p["total"] for p in r["primitives_overview"])
        # Geometry was actually validated: no file-level errors, at least one primitive.
        ok = schema and checked > 0 and not r["dataset_errors"]
        if path in valid or path in generated:
            expected = "valid"
            ok = ok and r["validity"]
        else:
            code = int(path.name.split("-", 1)[0])
            expected = f"error {code}"
            ok = ok and not r["validity"] and code in r["all_errors"]
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} {path.name}: cjval={schema} val3dity={r['validity']} "
              f"errors={r['all_errors']} primitives={checked} (expected {expected})")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
