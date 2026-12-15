# 3D Tiles validation

CI (job `validate-lod`, Linux) writes `tiles3d-sample/` with
`WANGUNGIS_LOD_OUT=<dir> cargo test -p wangungis-io --test tiles3d writes_samples`
and runs `3d-tiles-validator --tilesetFile <dir>/tiles3d-sample/tileset.json --reportFile <dir>/tiles3d-report.json`.
The step fails when the report's `numErrors` is above 0 (the exit code alone is not trusted).

TODO: the validator is installed unpinned (`npm install -g 3d-tiles-validator`). After the first
green run, read the version from the `npm ls -g --depth 0` line in the log and pin it.
The report layout (`numErrors` at top level) is also unverified until that run.
