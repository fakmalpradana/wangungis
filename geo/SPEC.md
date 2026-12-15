# SPEC — `geo` (wangungis-geo)

## Tujuan
Satu-satunya tempat di aplikasi yang melakukan transformasi CRS (ADR-012). Modul lain tidak boleh memanggil `proj4rs`, `crs-definitions`, atau `proj4wkt` langsung. Mesinnya Rust murni: `proj4rs` untuk transformasi, `crs-definitions` untuk tabel EPSG, `proj4wkt` untuk WKT tanpa authority.

## API publik
- `Crs`: `from_epsg(u32)`, `from_wkt(&str)`, `epsg_wkt(u32) -> Option<&'static str>` (teks WKT1 dari tabel, untuk `.prj`; `None` bila kode tak ada), `wgs84()`, `epsg()`, `name()`, `proj4()`, `is_geographic()`, `is_projected_metric()`.
  - `from_epsg` memakai tabel `crs-definitions`, yang menerima `u16`. Kode di atas 65535 menghasilkan `UnknownEpsg`.
  - `from_wkt` memindai kurung WKT dan hanya membaca authority EPSG milik node terluar (WKT1 `AUTHORITY["EPSG","n"]`, WKT2 `ID["EPSG",n]`). Authority di DATUM, SPHEROID, UNIT, PRIMEM, atau GEOGCS di dalam PROJCS diabaikan. Bila ada, hasilnya `from_epsg(n)`. Bila tidak ada (umum pada `.prj` ESRI), WKT diubah oleh `proj4wkt` dan `epsg()` bernilai `None`. Bila kode ada tetapi tidak ada di tabel, jalur `proj4wkt` dipakai juga.
  - `name()`: nama node terluar WKT (mis. "WGS 84 / UTM zone 49S"), atau `EPSG:n` bila tidak ada.
  - `is_projected_metric()`: terproyeksi dan 1 satuan = 1 m. CRS berfeet, geografis, dan geosentrik bernilai `false`.
- `Transformer::new(&Crs, &Crs)` dan `transform(&self, &mut [[f64; 2]])`:
  - Urutan sumbu selalu (x|lon, y|lat). Nilai geografis selalu **derajat**, masuk dan keluar (radian hanya di dalam).
  - Z tidak ditransformasi (aturan v0.2).
  - Input atau output non-finite menghasilkan `Err(NonFinite)`. Lintang geografis di luar ±90° atau bujur di luar ±360° menghasilkan `Err(OutOfRange)`. Pada semua galat slice tetap seperti semula (transformasi dikerjakan di salinan, baru ditulis balik).
  - Satu panggilan mengalokasikan salinan sepanjang slice. Untuk point cloud, panggil per potongan (mis. 1 juta titik).
- `utm_epsg_for(lon, lat)`: 326zz (utara) atau 327zz (selatan). Lintang −80..84 dan bujur −180..180, selain itu `OutOfRange`. Lintang tepat 0 dihitung utara; bujur 180 masuk zona 60. Tanpa pengecualian Norwegia/Svalbard.
- `search(query, limit)`: untuk dialog pemilih CRS. `query` berupa awalan kode ("327", "EPSG:327") atau potongan nama tanpa memandang huruf besar-kecil ("utm zone 49"). Urutan kode naik, deterministik. Hasil bisa memuat kode yang kemudian ditolak `from_epsg` (mis. `NoDatumShift`).
- `CrsError { UnknownEpsg, Unparseable, NoDatumShift, NonFinite, OutOfRange, Proj }`, implementasi `Display` dan `Error`.

## Invariant
- Hanya `geo` yang memanggil mesin CRS.
- Keamanan datum (`NoDatumShift`). Elipsoid dibaca dari `+R`, `+a`, `+b`, `+rf`, `+f`, `+es`, `+e`, `+ellps`, dan `+datum`; semi-axis eksplisit mengalahkan `+ellps`. CRS diterima hanya bila salah satu benar:
  - Elipsoidnya setara WGS84/GRS80: `a` = 6378137 m (toleransi 1 mm) dan `b` sama dengan WGS84, GRS80, atau `a` itu sendiri. Bola hanya diterima bila jari-jarinya 6378137 m (Web Mercator, EPSG:3857). Bola lain, mis. `+R=6371000`, ditolak.
  - Ada `+towgs84` (3 atau 7 angka) yang tidak semuanya nol. Kemunculan terakhir menang. `+towgs84` kosong, tidak finite, tidak bisa di-parse, atau jumlahnya bukan 3 atau 7 menghasilkan `Unparseable`. Semua nol dianggap tidak ada shift, karena `proj4wkt` menambahkan nol bila WKT tidak punya TOWGS84.
  - Ada `+datum=` yang di `proj4rs` 0.3.1 membawa parameter `towgs84` bawaan: ggrs87, potsdam, carthage, hermannskogel, ire65, nzgd49, osgb36, ch1903, osni52, rassadiran, s_jtsk, beduaram, gunung_segara, rnb72 (`datums.rs:60-173`). WGS84 dan NAD83 setara WGS84. NAD27 (berbasis grid) ditolak. `+towgs84` eksplisit mengalahkan `+datum` (urutan `proj4rs`).
  - `+nadgrids=@null` bukan shift (CRS tetap harus setara WGS84). `+nadgrids` lain ditolak karena kita tidak membawa grid (ceiling: dukungan grid lewat fitur `nadgrids` `proj4rs` kelak).
- Sumbu dan geosentrik. `Crs` hanya menerima `+axis=enu` (bawaan). `+axis` lain, mis. `wsu` pada beberapa CRS Afrika Selatan (EPSG:2046 dan sekitarnya) atau `neu`, ditolak dengan `Unparseable("unsupported axis order ...")`. CRS geosentrik (EPSG:4978) juga ditolak. EPSG:4326 dan 11 EPSG fixture tidak memakai `+axis`.
- Pemindai WKT memakai tumpukan kurung: `[` hanya ditutup `]`, `(` hanya ditutup `)`; tidak cocok berarti tidak valid. Tanda kutip ganda `""` di dalam nama adalah kutip yang di-escape. Kode authority harus bersih: bila dikutip, penutup `"` tepat setelah angka; bila tidak, hanya spasi, koma, atau akhir teks boleh mengikuti. `"32749foo"` dan `32749.5` bukan kode.
- EPSG:28992 membawa `+towgs84` (test emas), karena tanpanya hasil bergeser ±132 m.
- `from_wkt` tidak panic pada teks apa pun (property test dengan teks acak dan teks mirip WKT).
- Transformasi yang gagal tidak mengubah input.
- Round-trip 4326 → UTM 49S → 4326 dalam 1e-9° dan UTM 49S → DGN95/TM-3 zona 49.2 (EPSG:23834) → UTM 49S dalam 1 mm (property test, 256 kasus).

## Ketelitian
Dibandingkan dengan PROJ 9.5.1 (`tests/fixtures/crs`, 50 titik per EPSG), diukur dengan `cargo test -p wangungis-geo --test reference -- --nocapture`:
- Semua EPSG kecuali 28992 (3857, 32748–32750, 23830–23835): galat ≤ 1 mm (terukur ≤ 0,071 mm).
- EPSG:28992: target ≤ 1 m; penjaga regresi ≤ 0,05 m (terukur 6,0 mm).
- Round-trip ≤ 1 mm (28992 terukur 0,52 mm, lainnya < 0,01 µm).
- Untuk 28992 yang dibandingkan adalah Helmert 7 parameter PROJ, bukan grid RDNAPTRANS. Ketelitian terhadap grid tidak diukur.
- Z dianggap 0 saat pergeseran datum (Helmert), sehingga tinggi elipsoid sebenarnya tidak memengaruhi X/Y.

## Pencarian dan ukuran
`crs-definitions` tidak menyediakan daftar yang bisa diiterasi, hanya `from_code(u16)`. `search` memindai kode 1..=65535 sekali (`OnceLock`) pada panggilan pertama: sekitar 7–16 ms (rilis, M-series), panggilan berikutnya puluhan µs. Tabel menambah biner sekitar 5,2 MB (lihat laporan M1; ambang ADR-012 adalah 5 MB).

## Non-goals
- Tinggi (Z) dan datum vertikal.
- Grid datum seperti RDNAPTRANS. Hanya `+towgs84` yang dipakai untuk 28992.
- Mengganti CRS proyek yang sudah ada (itu keputusan tingkat aplikasi, bukan `geo`).
- EPSG di atas 65535 lewat tabel. Jalurnya WKT lewat `proj4wkt`.
- Pengecualian zona UTM Norwegia/Svalbard.
- Memvalidasi bahwa file grid `+nadgrids` ada.
