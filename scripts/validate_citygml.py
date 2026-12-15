"""Validate CityGML 2.0 files against the OGC schemas with `xmlschema`.

Usage: python scripts/validate_citygml.py DIR
Every *.gml in DIR must be valid against CityGML 2.0 core, building and generics (one wrapper schema)
(they import GML 3.1.1 and the rest). The schemas are downloaded from
schemas.opengis.net, up to 3 tries. Exit code 1 on any error or if DIR has no .gml.
"""

import pathlib
import sys
import time

import xmlschema

BASE = "https://schemas.opengis.net/citygml"
# One schema importing core (CityModel), building and generics, so every element
# the exporter writes is declared. Core first, before the others import it.
WRAPPER = f"""<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:import namespace="http://www.opengis.net/citygml/2.0" schemaLocation="{BASE}/2.0/cityGMLBase.xsd"/>
  <xs:import namespace="http://www.opengis.net/citygml/building/2.0" schemaLocation="{BASE}/building/2.0/building.xsd"/>
  <xs:import namespace="http://www.opengis.net/citygml/generics/2.0" schemaLocation="{BASE}/generics/2.0/generics.xsd"/>
</xs:schema>"""


def load_schema():
    for attempt in range(1, 4):
        try:
            # lax: the OGC GML 3.1.1 schemas contain restrictions that strict XSD 1.0
            # checking rejects (e.g. AbstractCoordinateSystemBaseType); the schema is
            # still built and instance documents are validated in full.
            return xmlschema.XMLSchema(WRAPPER, validation="lax")
        except (TypeError, AttributeError, NameError):
            raise  # a bug in this script, not a network problem
        except xmlschema.XMLSchemaParseError:
            raise  # a schema defect is not fixed by retrying
        except Exception as e:  # network or schema fetch failure: try again
            print(f"schema load failed (try {attempt}/3): {e}", file=sys.stderr)
            if attempt < 3:
                time.sleep(10)
    sys.exit("could not load the CityGML schemas")


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    files = sorted(pathlib.Path(sys.argv[1]).glob("*.gml"))
    if not files:
        sys.exit(f"no *.gml in {sys.argv[1]}")
    schema = load_schema()
    failures = 0
    for path in files:
        errors = list(schema.iter_errors(str(path)))
        if errors:
            failures += 1
            print(f"FAIL {path.name}: {len(errors)} error(s)")
            for e in errors[:10]:
                print(f"  {e.path}: {e.reason}")
        else:
            print(f"PASS {path.name}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
