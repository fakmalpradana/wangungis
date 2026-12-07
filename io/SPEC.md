# SPEC — `io` (wangungis-io)

## Tujuan
Menulis proyek ke format mesh yang dibaca aplikasi lain, dan membaca footprint bangunan dari GeoJSON dan Shapefile (modul `footprint`).

## API publik
- `export(&Project, format) -> Result<Vec<u8>, ExportError>`. `format`, tanpa membedakan huruf besar: `obj`, `stl`, `glb`, `gltf`, `3mf` (`FORMATS`).
- `ExportError { UnknownFormat, MultiTile, NothingToExport, Mesh, Hew }`.

## Perilaku
- **Koordinat:** meter lokal proyek, Z ke atas. Origin proyek tidak ditambahkan, supaya perangkat yang memakai `f32` tetap presisi. OBJ mencatat EPSG dan origin di komentar.
- **OBJ** ditulis di sini, karena Hew tidak punya. Satu objek per solid, segitiga, melewati semua tile.
- **STL, GLB, 3MF** memakai `mesh-export` Hew, yang bekerja per `Document`. Proyek dengan lebih dari satu tile ditolak (`MultiTile`).
- Hanya yang terlihat yang diekspor. Di OBJ, sketch tidak ikut. Di format Hew, perlakuannya mengikuti Hew (`solids_only = false`).

## Impor footprint (`footprint`)
Dua tahap. Tahap baca memberi footprint apa adanya dalam CRS berkas. Tahap tempatkan memindahkannya ke meter lokal proyek dan membersihkannya. Tidak ada CRS yang ditebak: bila berkas tidak menyebutkannya, pemanggil yang memilih.

API (semua diekspor dari `wangungis_io`):
- `read_geojson(&[u8]) -> Result<Source, FootprintError>` dan `read_shapefile(&Path) -> Result<Source, FootprintError>`.
- `Source { crs: Option<Crs>, crs_error: Option<String>, footprints, skipped: Vec<(usize, SkipReason)>, field_names }`.
- `Footprint { outer, holes, fields: Vec<(String, Field)>, feature }`. `feature` adalah indeks feature (GeoJSON) atau record (Shapefile). Satu feature multi-bagian menghasilkan beberapa footprint dengan indeks dan atribut yang sama.
- `Field { Text, Number, Bool }`. Atribut null atau tidak ada tidak disimpan.
- `to_local(&Source, &Crs, &ProjectOrigin) -> (Vec<Footprint>, Vec<(usize, SkipReason)>)`. Hasil kedua hanya yang gagal di tahap ini; yang gagal di tahap baca ada di `Source::skipped`.
- `HeightRule { Attr { name, default }, Fixed(h) }` dan `Footprint::height(&rule) -> (tinggi, dipakai_default)`. `Attr` mencari nama persis dulu, lalu tanpa membedakan huruf. Angka terhingga di atas 0, atau teks yang terbaca sebagai angka (`.` atau `,` sebagai desimal), jadi tinggi. Selain itu `default`.
- `FootprintError { Unreadable, Parse }`: berkas tidak terbaca, atau bukan GeoJSON/Shapefile yang sah. Pesan dalam teks Inggris biasa; UI membungkusnya dengan kalimat dari katalog i18n (`footprint.read_unreadable`, `footprint.read_parse`).
- `SkipReason { NotPolygon, Empty, Degenerate, OutOfProject, Transform }`.

GeoJSON:
- Menerima FeatureCollection, Feature, atau geometri polos. Polygon menjadi satu footprint. MultiPolygon menjadi satu footprint per bagian. GeometryCollection diambil poligonnya saja. Lainnya `NotPolygon`. Tanpa geometri atau tanpa ring `Empty`. Koordinat Z diabaikan.
- `properties` menjadi atribut. Objek atau larik bersarang menjadi `Text` berisi JSON-nya. Urutan `field_names` alfabetis (pustaka `geojson` memakai peta terurut).
- CRS: tanpa member `crs`, WGS 84 bujur/lintang (RFC 7946). Member `crs` gaya 2008 yang masih ditulis QGIS/GDAL dihormati bila bertipe `name`: `urn:ogc:def:crs:OGC:1.3:CRS84`, `EPSG:n`, `urn:ogc:def:crs:EPSG::n` (juga dengan versi). EPSG:4326 tetap bujur/lintang (kebiasaan GDAL, bukan urutan sumbu resmi EPSG). Pengenalan nama ketat (tanpa membedakan huruf besar-kecil): CRS84 hanya `crs84`, `urn:ogc:def:crs:ogc:1.3:crs84`, `urn:ogc:def:crs:ogc::crs84`; `epsg:` diikuti angka saja; URN EPSG tepat satu slot versi yang boleh kosong (`urn:ogc:def:crs:epsg:<versi?>:<angka>`). `crs` null, bertipe `link`, nama yang tidak cocok, atau kode yang tidak ada di tabel memberi `crs: None` dan `crs_error`; footprint tetap dibaca.
- Poligon tanpa ring (juga MultiPolygon yang semua bagiannya kosong, atau GeometryCollection yang hanya berisi poligon kosong) adalah `Empty`, bukan `NotPolygon`.

Shapefile:
- `.shp` dengan `.dbf` dan `.prj` di sebelahnya, ekstensi huruf besar atau kecil. `.dbf` wajib hanya untuk atribut: tanpa `.dbf` tidak ada atribut. `.dbf` yang rusak adalah galat. `.prj` dibaca lewat `Crs::from_wkt`; tanpa `.prj`, `crs` dan `crs_error` sama-sama `None`; `.prj` yang gagal dibangun memberi `crs_error`.
- Polygon, PolygonZ, PolygonM. Z dan M dibuang. Satu record = satu `Footprint`: ring pertama menjadi `outer`, semua ring lain `holes`, apa pun tanda Outer/Inner dan arah putarnya (berkas di lapangan sering melanggar aturan ESRI). Aturan even-odd di `to_local` yang memilah mana lubang, pulau, dan bagian lain, sehingga satu record bisa menjadi beberapa footprint setelah dibersihkan. Shape null atau tanpa ring `Empty`. Tipe shape lain `NotPolygon` untuk setiap record, bukan galat.
- `.dbf` yang jumlah recordnya berbeda dari jumlah shape adalah `Parse`. Galat I/O pustaka `shapefile` menjadi `Unreadable`, galat lain `Parse`. Saudara berkas harus berupa berkas (bukan folder).
- Karakter dbf menjadi `Text` (dipangkas), numerik/float/double/integer/currency `Number`, logical `Bool`, tanggal `Text` ISO (`1999-03-07`). Pengodean mengikuti bawaan `dbase` (tanpa `.cpg`).

Penempatan (`to_local`):
- Semua titik lewat satu `Transformer` ke CRS proyek (tanpa transformasi bila kode EPSG sama), lalu dikurangi origin. Tidak finite, atau transformasi gagal: `Transform`. Satu titik di luar ±`PROJECT_BOUND_M` (50 km): `OutOfProject`, seluruh footprint dilewati, tidak pernah dipotong. CRS proyek yang bukan terproyeksi dalam meter: semua `Transform`.
- Pembersihan dilakukan di koordinat lokal, karena `i_overlay` bekerja di grid integer yang dipasang pada bentuk dan akan kasar bila melihat besaran UTM.
  1. Titik berurutan yang lebih dekat dari `MIN_VERTEX_SPACING_M` digabung, juga titik penutup ring.
  2. Persilangan diri diselesaikan dengan aturan isi **even-odd** (luas yang tertutup ganjil kali di dalam). Arah ring masukan tidak penting, simpul dasi kupu-kupu menjadi dua segitiga, dan lubang adalah yang tertutup ring luar dua kali. Bagian lubang yang keluar dari ring luar menjadi isi (XOR), bukan dipotong diam-diam; pemanggil bisa melihatnya dari jumlah footprint.
  3. Penggabungan titik dapat membuat ring bersentuhan atau berpotongan lagi, jadi bentuk yang berubah karena penggabungan dilewatkan ke overlay sekali lagi (paling banyak 3 putaran; bila masih berubah, dibuang sebagai `Degenerate`). Ring pertama keluaran overlay selalu ring luar: bila ia runtuh, seluruh poligon dibuang, lubang tidak pernah dinaikkan menjadi ring luar. Poligon yang ringnya bersentuhan (satu titik dipakai dua kali, atau titik yang jatuh di dalam tepi lain, dalam 1e-9 m) dibuang juga; pemeriksaan titik-di-tepi dilewati di atas 20.000 titik per bentuk karena kuadratik, karena Hew tidak menerimanya.
  4. Ring di bawah `MIN_RING_AREA_M2` dibuang (ring luar membawa poligonnya, lubang kecil terisi), ring luar berputar berlawanan jarum jam dan lubang searah jarum jam dilihat dari +Z, titik digabung sekali lagi.
- Satu masukan bisa menghasilkan beberapa footprint (atribut dan `feature` sama). Tidak ada yang tersisa: `Degenerate`.

## Toleransi
Dipusatkan di `footprint.rs`, `pub const`:
- `MIN_VERTEX_SPACING_M` = 1e-3 m. Hew menggabungkan titik dalam 1e-9 m. 1 mm jauh di bawah ketelitian ukur tepi bangunan, dan mencegah Hew menerima dua titik yang hanya kadang digabung.
- `MIN_RING_AREA_M2` = 0,01 m² (10 cm x 10 cm). Lebih kecil dari ini bukan bangunan atau halaman dalam; biasanya sisa pembersihan persilangan.

Pengukuran terhadap PROJ (`tests/fixtures/crs`, 499 titik, kecuali 28992): galat terbesar 0,071 mm setelah origin dikurangkan.

## Non-goals (menyusul)
- Impor glTF/GLB, CityJSON, CityGML, 3D Tiles (v0.2 dan seterusnya).
- Ekspor format Hew lintas tile.
- Pengodean dbf lewat `.cpg`.
- Z (tinggi) dari berkas sebagai tinggi bangunan atau elevasi dasar. Dasar selalu z = 0.
