# 3D Tiles validation

CI (job `validate-lod`, Linux) writes `tiles3d-sample/` with
`WANGUNGIS_LOD_OUT=<dir> cargo test -p wangungis-io --test tiles3d writes_samples`
and runs `3d-tiles-validator --tilesetFile <dir>/tiles3d-sample/tileset.json --reportFile <dir>/tiles3d-report.json`.
The step fails when the report's `numErrors` is above 0 (the exit code alone is not trusted).

Pinned to `3d-tiles-validator@0.6.1`, the version of the first green run (2026-12-15): the
sample tileset gave `numErrors: 0`, `numWarnings: 0`, with `numErrors` at the top level of the report.
Bump the pin on purpose, in its own commit, and read the new report layout.
