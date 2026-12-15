# Riset: CRS Rust murni (proj4rs) untuk v0.2

Tanggal: 2026-12-07. Keputusan yang dihasilkan: ADR-012.

## Cara mengukur
- Referensi: pyproj 3.7.2 / PROJ 9.5.1, `Transformer.from_crs(4326, epsg, always_xy=True)`. Script `scripts/gen_crs_fixture.py` (seed tetap) menulis `tests/fixtures/crs/wgs84_to_projected.csv` (50 titik per EPSG di dalam area of use, margin 10%) dan `proj4.csv`.
- Spike sekali pakai (tidak di repo): `proj4rs` 0.3.1 mengubah lon/lat (radian) ke CRS tujuan, dibandingkan dengan fixture, lalu dibalik untuk round-trip.

## Hasil
| EPSG | String proj4 | Galat maks vs PROJ (m) | Round-trip maks (m) |
|---|---|---|---|
| 3857 | pyproj / crs-definitions | 0,000066 | 3e-9 |
| 32748, 32749, 32750 | pyproj / crs-definitions | 0,000067–0,000071 | 3e-9 |
| 23830–23835 (DGN95 / Indonesia TM-3) | pyproj / crs-definitions | 0,000063–0,000069 | 1e-9 |
| 28992 | pyproj (tanpa `+towgs84`) | 131,92 | 4e-9 |
| 28992 | Helmert PROJ, tanda rotasi tidak dibalik | 60,45 | 0,00055 |
| 28992 | Helmert PROJ, tanda rotasi dibalik (position vector) | 0,000063 | 0,00055 |
| 28992 | crs-definitions ("Amersfoort to WGS 84 (3)") | 0,0060 | 0,00055 |

- Galat ±0,07 mm kemungkinan besar dari pembulatan fixture ke 4 desimal; tidak diisolasi.
- PROJ di mesin ini tidak memakai grid RDNAPTRANS (jaringan mati, grid tidak terpasang). Ketelitian 28992 terhadap grid tidak diukur.
- `+towgs84` memakai konvensi position vector; Helmert PROJ untuk 28992 memakai coordinate frame. Menyalin parameter PROJ tanpa membalik tanda rotasi menghasilkan galat 60 m.
- Throughput (release, M4, 4326 → 32749): 13,4 juta titik/dtk lewat slice, 16,1 juta titik/dtk per titik.
- Semua string ter-parse `proj4rs`, termasuk `+nadgrids=@null +wktext` (3857) dan akhiran `+type=crs`.

## Temuan riset crate (Gemini, sumber crates.io/docs.rs/GitHub)
- `proj4rs` 0.3.1 (2026-11-16), MIT OR Apache-2.0, proyeksi: tmerc/etmerc/utm, merc, sterea, lcc, laea, aea, stere, somerc, krovak, dan lainnya. `+towgs84` 3/7 parameter dan grid `+nadgrids` (NTv2, GeoTIFF). Tanpa parser WKT.
- `crs-definitions` 0.6.0 (2026-09-16), CC0-1.0, `from_code(u16)` → proj4 + WKT1, dibuat dari `DanielJDufour/crs-csv`. Versi database EPSG tidak tercantum (belum diverifikasi).
- `proj4wkt` 0.2.0, MIT OR Apache-2.0: WKT1/WKT2 → proj4. Tidak menambahkan datum shift yang tidak tertulis di WKT.
- `geojson` 1.0.0: RFC 7946 ketat (member `crs` lama dihapus).
- `shapefile` 0.9.0: tidak membaca `.prj`.
- `i_overlay` 9.2.1: backend float bawaan `i32`; pakai koordinat lokal atau backend `i64`.
- `dxf` 0.6.2: LWPOLYLINE/POLYLINE ada; bulge dan `INSERT` diurai pemanggil.
- `geotiff` 0.1.0: masih awal. Alternatif: `tiff` 0.11 + baca tag 34735/34736/34737/33550/33922/34264 sendiri.

## Risiko
- `.prj` tanpa `+towgs84` untuk datum non-WGS84 → geser puluhan–ratusan meter. Mitigasi: tolak atau minta konfirmasi CRS.
- Isi tabel `crs-definitions` untuk kode selain 11 EPSG di atas belum dicek terhadap EPSG terbaru.
