# ADR-012: Mesin CRS dan dependensi geospasial v0.2

- Status: **Diterima** 2026-12-07. Pemilik menyetujui dependensi baru (AGENTS.md §14).
- Menggantikan rencana "lewat PROJ" di `docs/plan/arsitektur.md` dan AGENTS.md §5 untuk transformasi CRS.

## Konteks
v0.2 harus menangani CRS dengan baik saat impor, ekspor, dan di dalam aplikasi. Hari ini proyek hanya menyimpan EPSG + origin `f64` (`scene::ProjectOrigin`), dan tidak ada transformasi sama sekali. LAS dengan EPSG berbeda ditolak.

PROJ (library C) adalah standar, tetapi harus di-build atau di-bundle di CI tiga OS bersama sqlite dan `proj.db`. Pemilik memilih jalur Rust murni pada 2026-12-07.

## Keputusan
1. **`proj4rs` 0.3.1** (MIT OR Apache-2.0) sebagai mesin transformasi. Hanya crate baru `geo` yang memanggilnya.
2. **`crs-definitions` 0.6.0** (CC0-1.0) sebagai tabel EPSG → string proj4 dan WKT1.
3. **`proj4wkt` 0.2.0** (MIT OR Apache-2.0) sebagai fallback untuk `.prj` dan WKT LAS yang tidak punya `AUTHORITY["EPSG",n]` tingkat atas (umum pada `.prj` ESRI). Urutan: authority tingkat atas → `crs-definitions`; bila tidak ada → `proj4wkt`; bila gagal → dialog CRS. Dipakai mulai M3/M4, dan diverifikasi dengan `.prj` nyata sebelum dipakai.
4. CRS proyek wajib terproyeksi dengan satuan meter. Tinggi (Z) tidak ditransformasi di v0.2.
5. EPSG:28992 memakai `+towgs84` dari `crs-definitions` (Helmert 7 parameter, "Amersfoort to WGS 84 (3)"). Test emas wajib memastikan string itu membawa `+towgs84`, karena tanpanya hasil bergeser ±132 m.

## Bukti (spike 2026-12-07)
Rincian di `docs/research/crs-proj4rs.md`. Fixture referensi: `tests/fixtures/crs/`, dibuat `scripts/gen_crs_fixture.py` dengan pyproj 3.7.2 / PROJ 9.5.1, 50 titik per EPSG.

| EPSG | Galat maks vs PROJ | Round-trip maks |
|---|---|---|
| 3857, 32748–32750, 23830–23835 (string `crs-definitions`) | 0,071 mm | < 0,01 µm |
| 28992 (string `crs-definitions`) | 6,0 mm | 0,55 mm |

- Target ≤ 1 mm (UTM/TM/Mercator) dan ≤ 1 m (28992) terpenuhi. Galat 6 mm pada 28992 adalah selisih dua varian Helmert, bukan galat implementasi. Yang dibandingkan adalah Helmert PROJ, bukan grid RDNAPTRANS; ketelitian terhadap grid tidak diukur.
- Throughput: 13,4 juta titik/dtk (release, Apple M4, EPSG:4326 → 32749). Reproyeksi point cloud 100 juta titik ≈ 8 dtk.
- Semua string proj4 dari pyproj dan `crs-definitions` di-parse `proj4rs` tanpa error.

## Alternatif ditolak
- **PROJ lewat crate `proj`**: paling lengkap (grid datum, database EPSG terbaru). Ditolak karena build C di Windows CI dan packaging tiga OS. Bisa ditinjau ulang bila presisi cm pada datum non-WGS84 wajib; `proj4rs` sudah mendukung grid `+nadgrids` (NTv2/GeoTIFF) sebagai jalan tengah.
- **Tabel EPSG buatan sendiri dari `proj.db`**: lebih kecil, tetapi harus dipelihara. `crs-definitions` sudah cukup dan berlisensi CC0.
- **`geotiff` 0.1.0**: masih awal dan API-nya akan berubah. GeoTIFF dibaca dengan `tiff` (ada di `Cargo.lock` lewat `image`, tetapi belum dikompilasi sebelum modul `dem`; kini dipakai crate `io` dengan `default-features = false` dan hanya fitur `deflate` dan `lzw`, tanpa kode C) dan parser GeoKey kecil sendiri.

## Dependensi impor (diputuskan di ADR ini, dipasang di milestone masing-masing)
| Crate | Versi | Lisensi | Dipakai di |
|---|---|---|---|
| `geojson` | 1.0.0 | MIT OR Apache-2.0 | M4, impor GeoJSON (RFC 7946, selalu lon/lat WGS84) |
| `shapefile` | 0.9.0 | MIT | M4, impor Shapefile; `.prj` dibaca sendiri |
| `i_overlay` | 9.2.1 | MIT | M4, pembersihan footprint; dipakai di koordinat lokal proyek agar backend integer tidak membulatkan koordinat UTM |
| `dxf` | 0.6.2 | MIT | M7, impor DXF; bulge/arc dan `INSERT` diurai sendiri |

Semua Rust murni dan kompatibel dengan AGPL-3.0-only. Fakta versi/lisensi diambil dari riset Gemini dan crates.io pada 2026-12-07; versi `proj4rs` dan `crs-definitions` diverifikasi dari `Cargo.toml` di registry lokal.

## Konsekuensi
- Biner lebih besar karena tabel `crs-definitions` (sekitar 6.000 kode). Diukur di M1 (2026-12-07): +5,24 MB pada biner uji release. Biner `wangungis` sudah 39,9 MB, jadi tambahannya ±13%. Diterima: memangkas tabel berarti memelihara tabel sendiri (alternatif yang ditolak di atas). Ditinjau ulang bila ukuran unduhan dikeluhkan.
- `crs-definitions` tidak punya daftar yang bisa diiterasi, jadi `geo::search` memindai kode 1..=65535 sekali (7–16 ms pada panggilan pertama, release).
- `from_code` menerima `u16`. EPSG > 65535 (jarang, mis. kode ESRI) tidak didukung lewat tabel; jalurnya `proj4wkt`.
- Datum non-WGS84 tanpa `+towgs84` menghasilkan geser puluhan sampai ratusan meter. `geo` menolak CRS dengan datum yang tidak punya parameter shift, kecuali datumnya setara WGS84.
