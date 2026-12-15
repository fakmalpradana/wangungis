# CityGML schema check

`validate_citygml.py DIR` validates every `*.gml` in DIR against one wrapper schema that imports
CityGML 2.0 core, building and generics (they import GML 3.1.1 and the rest) with the Python package
`xmlschema`. It downloads the schemas from `https://schemas.opengis.net` (3 tries) and exits
non-zero on any error. Python's HTTP client follows the redirects that `xmllint` could not.

    pip install xmlschema==3.4.5
    WANGUNGIS_LOD_OUT=out cargo test -p wangungis-io --test cityjson writes_samples
    python scripts/validate_citygml.py out

CI runs it in the Linux `validate-lod` job only. It checks the schema (element order, types,
ids), not geometry: val3dity 2.7 does not read CityGML. The CityJSON file of the same sample
is the one val3dity checks, and `io/tests/citygml.rs` proves both files hold the same
coordinates.
