# SPEC — `io` (wangungis-io)

## Tujuan
Menulis proyek ke format mesh yang dibaca aplikasi lain, membaca footprint bangunan dari GeoJSON, Shapefile, dan DXF (modul `footprint`), dan membaca DEM GeoTIFF menjadi mesh medan (modul `dem`).

## API publik
- `export(&Project, format) -> Result<Vec<u8>, ExportError>`. `format`, tanpa membedakan huruf besar: `obj`, `stl`, `glb`, `3mf`, `cityjson` (`FORMATS`; berkas CityJSON berakhiran `.city.json`).
- `export_cityjson(&Project, Option<&Crs>)` dan `export_cityjson_report(..) -> (bytes, CityJsonReport { objects, skipped })`.
- `sidecars(&Project, format) -> Vec<(&'static str, Vec<u8>)>`: berkas pendamping ekspor mesh, pasangan (akhiran, isi). `.prj` berisi WKT dari EPSG proyek (`Crs::epsg_wkt`); `.origin.json` berisi origin dan sumbu. Kosong bila proyek tanpa origin atau origin-nya tidak finite, untuk `cityjson` (sudah berreferensi sendiri), dan untuk format tak dikenal. EPSG yang tidak punya WKT di tabel: hanya `.prj` yang tidak ada.
- `ExportError { UnknownFormat, Merge(String), NothingToExport, Degenerate, BadCoordinate, NoProjectCrs, Crs(String), Mesh, Hew }`. `NothingToExport`: tidak ada solid sama sekali. `Degenerate`: ada solid, tetapi semuanya dilewati (terbuka, banyak shell, atau ditolak di grid 1 mm). `BadCoordinate`: ada koordinat yang tidak finite atau di luar ±1e9 m (dicek sebelum `translate` dan pembulatan, setelah reproyeksi; tidak ada pemotongan `i64`).

## Perilaku
- **Koordinat:** meter lokal proyek, Z ke atas. Origin proyek tidak ditambahkan, supaya perangkat yang memakai `f32` tetap presisi. OBJ mencatat EPSG dan origin di komentar.
- **OBJ** ditulis di sini, karena Hew tidak punya. Satu objek per solid, segitiga, melewati semua tile.
- **STL, GLB, 3MF** memakai `mesh-export` Hew, yang bekerja per `Document`. Proyek satu tile di (0, 0) diberikan apa adanya. Selain itu semua tile digabung ke satu `Document` sementara lewat `insert_document`, tiap tile digeser sebesar `TileKey::center()`; gagal menggabung memberi `Merge`. STL Hew berskala milimeter (`unit` di `.origin.json` memuatnya).
- Hanya yang terlihat yang diekspor di OBJ. Penulis Hew tidak menghormati sembunyi (node disembunyikan dan tag tersembunyi tetap ikut), baik untuk satu tile maupun gabungan: `insert_document` menyalin penanda sembunyi per node, tetapi `visible_object_ids` Hew hanya menyaring objek yang dibatalkan. Di OBJ, sketch tidak ikut. Di format Hew, perlakuannya mengikuti Hew (`solids_only = false`).
- **GLB saja, bukan `.gltf`:** penulis Hew memperlakukan "gltf" sebagai alias yang menulis byte GLB biner, jadi berkas `.gltf` berisi biner di tempat JSON diharapkan. `gltf` dikeluarkan dari `FORMATS` dan memberi `UnknownFormat`.
- **Presisi f32:** penulis STL, GLB, dan 3MF Hew menyimpan `f32`, jadi presisinya sekitar 0,25 mm pada jarak 4 km dari origin dan sekitar 4 mm pada 50 km. OBJ dan CityJSON memakai presisi penuh. Perbaikan nanti: jangkar ekspor (origin ekspor yang digeser dekat model). Tile kosong dilewati saat penggabungan.
- **Berkas pendamping (`sidecars`):** mesh tetap dalam meter lokal proyek (presisi `f32`); pendamping yang membuatnya bisa ditempatkan ulang di alat GIS. `<nama>.prj` (nama tanpa ekstensi, karena WKT tidak bergantung pada format): WKT EPSG proyek. `<nama berkas lengkap>.origin.json` (mis. `kota.obj.origin.json`, `kota.stl.origin.json`, supaya format dengan nama dasar sama tidak saling menimpa):  `{"epsg", "origin":[x,y,z] (meter, presisi penuh), "unit":"m"|"mm", "up":"z"|"y", "world":"<rumus>"}`. OBJ dan 3MF: Z ke atas, dunia = origin + (x, y, z). STL: sama, dalam milimeter, dunia = origin + (x, y, z) / 1000. GLB: Y ke atas karena Hew memutar (x, y, z) menjadi (x, z, -y), jadi dunia = origin + (x, -z, y).

## Ekspor CityJSON (`cityjson`)
CityJSON 2.0, LOD1. Satu `CityObject` per solid Hew yang terlihat, melewati semua tile. Sketsa dan gambar bebas tidak ikut.

Penelusuran: sama dengan penulis OBJ. Tiap node tingkat atas yang terlihat, lalu objek dunia di bawahnya (grup diratakan), lalu anggota tiap instans komponen dengan pose instans (`local.then(pose)`). Anggota yang disembunyikan dilewati. Pose yang membalik (determinan negatif) membalik urutan titik tiap ring, supaya arah luar tetap.

Solid yang ditulis: tertutup (`Watertight`) dan satu shell. Selain itu dilewati dan dihitung (`skipped`).

- **Geometri:** `{"type":"Solid","lod":"1","boundaries":[[permukaan...]]}`. Tiap permukaan = ring luar lalu ring dalam (lubang), dari loop face Hew apa adanya, tanpa triangulasi. Ring luar berlawanan jarum jam dilihat dari luar.
- **Koordinat:** dunia = origin proyek + pusat tile + lokal. Titik bulat = round((dunia - `translate`) / 0,001). `transform.scale` = 0,001. `translate` = origin proyek bila ada. Tanpa origin proyek: minimum bounding box semua titik, dibulatkan ke 1 m (angka lokal proyek, tanpa CRS). Dengan CRS tujuan: origin ditransformasi dan dibulatkan ke 1 m (Z tetap). Z tidak ditransformasi.
- **Titik:** diindeks global, tanpa duplikat (cjval memperingatkan duplikat dan titik tak terpakai). Setelah pembulatan, titik kembar berurutan dalam satu ring digabung. Sebuah solid ditolak seluruhnya (tidak ditulis, dihitung di `skipped`) bila: ring punya kurang dari 3 titik; ring tanpa luas (segaris); ring menyentuh dirinya (titik kembar tidak berurutan setelah pembulatan); dua ring dalam satu face berbagi titik; normal sebuah lubang tidak berlawanan dengan normal ring luar (hasil kali titik >= 0); sebuah titik face berjarak lebih dari 1 mm dari bidang Newell ring luar (batas val3dity 1 cm, kita jauh di dalamnya); atau volume bertanda tidak positif (arah dalam). Pemeriksaan ini jalan setelah pembulatan dan setelah reproyeksi. Penolakan terjadi sebelum titik solid itu masuk ke daftar, jadi tidak ada titik tak terpakai.
- **Tipe:** atribut `wangungis.class` = `Building` jadi `Building`; selain itu `GenericCityObject`. Atribut dibaca dari objek, bila kosong dari instans komponen yang memuatnya, bila kosong dari node tingkat atas (grup atau instans).
- **Semantik (Building saja):** `surfaces` berisi `GroundSurface` (normal z < -0,99), `RoofSurface` (normal z > 0,1: atap datar maupun miring), dan `WallSurface` (lainnya, termasuk bidang tegak dan tritisan yang menghadap bawah tetapi tidak datar), hanya jenis yang dipakai. Dihitung dari normal terhitung (z satuan) ring luar pada grid 1 mm; tidak disimpan di model (ADR-006). `GenericCityObject` tanpa semantik.
- **Atribut:** `attr.<nama>` menjadi `<nama>`; `height_m` menjadi `measuredHeight` (Building, hanya bila berupa bilangan; selain itu tidak ditulis) atau tetap `height_m` (lainnya). `lod`, `class`, `id` tidak ditulis sebagai atribut.
- **Kunci CityObject:** atribut `id` (teks atau bilangan bulat) bila ada. Selain itu `wg-<i>-<j>-<n>`: indeks tile dan urutan solid dalam tile. Kunci kembar diberi akhiran `-2`, `-3`, dan seterusnya, menurut urutan penelusuran.
- **CRS:** `metadata.referenceSystem` = `https://www.opengis.net/def/crs/EPSG/0/<n>` dari EPSG proyek, atau dari CRS tujuan. Tanpa origin proyek tidak ada `referenceSystem`, dan CRS tujuan ditolak (`NoProjectCrs`). CRS tujuan harus terproyeksi, bersatuan meter, dan punya kode EPSG, bila tidak `Crs`. XY ditransformasi per titik lewat `Transformer` (galat <= 0,071 mm, lihat `geo/SPEC.md`); Z tetap. Tanpa CRS tujuan, atau bila kodenya sama dengan proyek, tidak ada transformasi. Jendela Ekspor di UI memakai CRS proyek; pemilih CRS tujuan belum ada (hanya API).
- `metadata.geographicalExtent`: kotak titik yang ditulis, dalam koordinat nyata, dibulatkan ke luar (batas bawah ke bawah, batas atas ke atas, pada 0,1 mm) sehingga selalu memuat semua titik.
- Batas: hanya LOD1; satu shell per solid; tanpa tekstur, bahan, atau CityJSONSeq.
- Validasi: tes `io/tests/cityjson.rs` memeriksa struktur. Bila `WANGUNGIS_LOD_OUT=<folder>` diset, tes itu menulis contoh ekspor (kubus, banyak tile, halaman dalam, 50 bangunan, instans, CRS tujuan); `scripts/validate_lod.py --generated <folder>` memintanya lolos cjval (tanpa peringatan) dan val3dity. CI menjalankannya di job `validate-lod`.

## Impor footprint (`footprint`)
Dua tahap. Tahap baca memberi footprint apa adanya dalam CRS berkas. Tahap tempatkan memindahkannya ke meter lokal proyek dan membersihkannya. Tidak ada CRS yang ditebak: bila berkas tidak menyebutkannya, pemanggil yang memilih.

API (semua diekspor dari `wangungis_io`):
- `read_geojson(&[u8])`, `read_dxf(&[u8])`, dan `read_shapefile(&Path)`, semuanya `-> Result<Source, FootprintError>`.
- `Source { crs: Option<Crs>, crs_error: Option<String>, footprints, skipped: Vec<(usize, SkipReason)>, field_names, unit_m: Option<f64> }`. `unit_m` adalah meter per satuan gambar, hanya diisi DXF; `Source::scale(faktor)` mengalikan semua koordinat (dipanggil pemanggil sebelum `to_local`, bukan oleh pembaca).
- `Footprint { outer, holes, fields: Vec<(String, Field)>, feature }`. `feature` adalah indeks feature (GeoJSON), record (Shapefile), atau entitas (DXF). Satu feature multi-bagian menghasilkan beberapa footprint dengan indeks dan atribut yang sama.
- `Field { Text, Number, Bool }`. Atribut null atau tidak ada tidak disimpan.
- `to_local(&Source, &Crs, &ProjectOrigin) -> (Vec<Footprint>, Vec<(usize, SkipReason)>)`. Hasil kedua hanya yang gagal di tahap ini; yang gagal di tahap baca ada di `Source::skipped`.
- `HeightRule { Attr { name, default }, Fixed(h) }` dan `Footprint::height(&rule) -> (tinggi, dipakai_default)`. `Attr` mencari nama persis dulu, lalu tanpa membedakan huruf. Angka terhingga di atas 0, atau teks yang terbaca sebagai angka (`.` atau `,` sebagai desimal), jadi tinggi. Selain itu `default`.
- `FootprintError { Unreadable, Parse }`: berkas tidak terbaca, atau bukan GeoJSON/Shapefile/DXF yang sah. Pesan dalam teks Inggris biasa; UI membungkusnya dengan kalimat dari katalog i18n (`footprint.read_unreadable`, `footprint.read_parse`).
- `SkipReason { NotPolygon, Empty, Degenerate, OutOfProject, Transform }`.

GeoJSON:
- Menerima FeatureCollection, Feature, atau geometri polos. Polygon menjadi satu footprint. MultiPolygon menjadi satu footprint per bagian. GeometryCollection diambil poligonnya saja. Lainnya `NotPolygon`. Tanpa geometri atau tanpa ring `Empty`. Koordinat Z diabaikan.
- `properties` menjadi atribut. Objek atau larik bersarang menjadi `Text` berisi JSON-nya. Urutan `field_names` alfabetis (pustaka `geojson` memakai peta terurut).
- CRS: tanpa member `crs`, WGS 84 bujur/lintang (RFC 7946). Member `crs` gaya 2008 yang masih ditulis QGIS/GDAL dihormati bila bertipe `name`: `urn:ogc:def:crs:OGC:1.3:CRS84`, `EPSG:n`, `urn:ogc:def:crs:EPSG::n` (juga dengan versi). EPSG:4326 tetap bujur/lintang (kebiasaan GDAL, bukan urutan sumbu resmi EPSG). Pengenalan nama ketat (tanpa membedakan huruf besar-kecil): CRS84 hanya `crs84`, `urn:ogc:def:crs:ogc:1.3:crs84`, `urn:ogc:def:crs:ogc::crs84`; `epsg:` diikuti angka saja; URN EPSG tepat satu slot versi yang boleh kosong (`urn:ogc:def:crs:epsg:<versi?>:<angka>`). `crs` null, bertipe `link`, nama yang tidak cocok, atau kode yang tidak ada di tabel memberi `crs: None` dan `crs_error`; footprint tetap dibaca.
- Poligon tanpa ring (juga MultiPolygon yang semua bagiannya kosong, atau GeometryCollection yang hanya berisi poligon kosong) adalah `Empty`, bukan `NotPolygon`.

DXF (`read_dxf`, ASCII atau biner, lewat crate `dxf`):
- Hanya entitas model space. Entitas paper space diabaikan: bukan footprint dan tidak masuk `skipped`. Isi blok tidak dibaca.
- Satu footprint per `LWPOLYLINE` tertutup, `POLYLINE` 2D tertutup, dan `CIRCLE`; hanya ring luar, tanpa lubang. Polyline tertutup yang bertumpuk atau bersarang tetap footprint terpisah, jadi lubang harus digambar sebagai bangunan terpisah atau dibuat di aplikasi. Tertutup berarti flag closed, atau simpul terakhir jatuh pada simpul pertama (lebih dekat dari `MIN_VERTEX_SPACING_M`); duplikat penutup dibuang.
- Dua simpul dengan bulge sudah cukup (donat AutoCAD = dua setengah lingkaran); kurang dari 3 titik setelah dipecah `Degenerate`. Simpul penutup dibuang berulang selama sama dengan simpul pertama dalam `DXF_AXIS_TOL` (ambang meter tidak dipakai di sini karena satuan gambar belum diskalakan; `to_local` menggabungkan simpul sedekat 1 mm sesudahnya). Bulge pada simpul k melengkung sisi k ke k+1 (simpul terakhir: sisi penutup). Sapuan = 4·atan(bulge), positif berlawanan arah jarum jam. Busur dipecah menjadi ceil(48·|sapuan|/2π) ruas (kerapatan yang sama dengan ekspor, `SEGMENTS_PER_TURN`), minimal 1. `CIRCLE` menjadi 48 titik.
- `NotPolygon`: semua entitas lain (LINE, ARC, SPLINE, ELLIPSE, TEXT, HATCH, `INSERT`, ...), polyline terbuka, polyline 3D, mesh, dan polyline curve-fit atau spline-fit. Kurang dari 3 simpul (setelah duplikat penutup dibuang) `Degenerate`, tanpa simpul `Empty`, koordinat atau bulge tidak terhingga `Degenerate`.
- Koordinat adalah OCS. Ekstrusi (0,0,1) dipakai apa adanya. Ekstrusi (0,0,-1) (sering pada gambar CAD yang dicerminkan) menurut Arbitrary Axis Algorithm memberi sumbu X dunia = -X OCS dan Y sama, jadi x dinegasikan. Ekstrusi lain (bidang miring) `NotPolygon`, karena proyeksinya bukan footprint. Batas x dan y ekstrusi: `DXF_AXIS_TOL`. Elevasi dan Z diabaikan.
- Atribut: `layer` (`Text`) untuk setiap footprint; `field_names` = `["layer"]` bila ada footprint. `feature` = indeks entitas pada daftar entitas berkas.
- CRS: DXF tidak membawa CRS, jadi `crs` dan `crs_error` `None` dan pemanggil memilih EPSG. Batas (plafon ponytail): skala satuan menghasilkan meter, jadi DXF hanya bermakna dengan CRS terproyeksi dalam meter. CRS berderajat atau berkaki (mis. State Plane kaki) ditolak oleh pemanggil; dukungan CRS berkaki menyusul.
- Tanpa panik: crate `dxf` bisa panik di dalam chrono bila tanggal header rusak (mis. `$TDCREATE` 24613830597060185391). `read_dxf` memanggil `Drawing::load` di dalam `catch_unwind` dan memetakan panik ke `Parse`. Batas (plafon ponytail): pesan panik tetap tercetak ke stderr oleh hook bawaan; perbaikan di hulu akan menghapus kebutuhan ini. Test: `an_absurd_header_date_is_an_error_not_a_panic`, `mutated_dxf_never_panics`.
- Satuan: `$INSUNITS` 1 inci, 2 kaki, 4 mm, 5 cm, 6 m menjadi `unit_m` 0,0254; 0,3048; 0,001; 0,01; 1. Tanpa satuan (0) atau satuan lain `None`; UI lalu menganggap meter dan memberi tahu pengguna. Berkas tanpa entitas bukan galat (hasilnya kosong); teks yang bukan DXF `Parse`.
- Pengodean teks: bawaan crate (Windows-1252 untuk berkas lama).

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

## DEM GeoTIFF dan medan (`dem`)
Dua tahap, seperti footprint. `read_geotiff` memberi raster apa adanya dalam CRS berkas. `terrain` memilih sampel, memindahkannya ke meter lokal proyek, dan memotongnya menjadi segitiga per tile. Tidak ada yang ditebak atau dipotong: georeferensi yang tidak jelas ditolak, dan DEM yang tidak muat di proyek ditolak seluruhnya.

API (diekspor dari `wangungis_io`):
- `read_geotiff(&Path)` dan `read_geotiff_from(R: Read + Seek)`, `-> Result<Dem, DemError>`. `Dem { width, height, values: Vec<f64>, transform: [f64; 6], crs: Option<Crs>, crs_error: Option<String> }`. `values` berurutan baris demi baris; `NaN` = tanpa data.
- `terrain(&Dem, &Crs, &ProjectOrigin, step) -> Result<Vec<TerrainPatch>, DemError>`. `TerrainPatch { tile, positions: Vec<[f64; 3]>, triangles: Vec<[u32; 3]> }`: posisi relatif terhadap `tile.center()` (z relatif terhadap z origin), segitiga berlawanan jarum jam dilihat dari +Z. `tools::TerrainPatch` punya bidang yang sama; UI memindahkannya (tools tidak bergantung pada io).
- `auto_step(&Dem, max_triangles) -> usize`: `step` terkecil (minimal 1) yang menghasilkan paling banyak `max_triangles` segitiga bila semua sel valid. Bila satu sel pun masih melebihinya, `step` terbesar yang berarti.
- `DemError { Unreadable, NotGeoreferenced, Unsupported, TooLarge, Crs, OutOfProject }`. Pesan dalam teks Inggris biasa; UI membungkusnya dengan kalimat dari katalog i18n.

Membaca (`read_geotiff`):
- Crate `tiff` (tanpa kode C; fitur `deflate` dan `lzw`, tanpa JPEG, fax, WebP, zstd). Strip dan tile sesuai kemampuan crate itu; tidak ada test untuk tile, karena encoder crate itu hanya menulis strip.
- Tag yang dibaca: ModelPixelScale (33550) dengan **tepat satu** ModelTiepoint (33922), atau ModelTransformation (34264) sendirian; GeoKeyDirectory (34735); GDAL_NODATA (42113). Kombinasi lain, nilai tidak finite, atau transformasi singular (determinan 2D `t1·t5 - t2·t4` nol atau tidak finite): `NotGeoreferenced`. ScaleY negatif (raster selatan di atas) sah; segitiga tetap berlawanan jarum jam. Rotasi dan shear hanya lewat ModelTransformation.
- GeoKey: `GTRasterTypeGeoKey` (1025): `PixelIsArea` (1, juga bila kunci tidak ada) menggeser setengah piksel ke pusat piksel; `PixelIsPoint` (2) tidak menggeser; nilai lain `Unsupported`. `GTModelTypeGeoKey` (1024) menentukan kunci CRS mana yang dipakai: model 1 (terproyeksi) hanya memakai `ProjectedCSTypeGeoKey` (3072) dan **tidak pernah** jatuh ke 2048; tanpa 3072 yang sah (hilang, 0, atau 32767) `crs: None` dengan `crs_error`. Model 3 (geosentris) atau 32767: `crs: None` dengan `crs_error`. Model 2 atau tanpa kunci: 3072 bila ada, bila tidak `GeographicTypeGeoKey` (2048). Hanya nilai pendek; kode 0 dianggap tidak ada. 32767 (user-defined) atau kode yang tidak ada di tabel: `crs: None` dan `crs_error` berisi alasannya, DEM tetap terbaca. Tanpa kunci CRS: `crs` dan `crs_error` sama-sama `None`; pemanggil yang memilih. Kunci vertikal (datum tinggi) diabaikan.
- `Dem::transform` memuat geotransform untuk **pusat piksel**: x = t0 + kol·t1 + baris·t2, y = t3 + kol·t4 + baris·t5.
- Satu band saja (`SamplesPerPixel` 1, abu-abu). Lebih dari satu band, palet, atau tipe sampel selain u8, u16, i16, u32, i32, f32, f64 (mis. i8, i64, f16): `Unsupported`.
- Nodata (dibandingkan dengan `==`, sehingga -0,0 sama dengan 0,0): teks GDAL_NODATA dibaca sebagai `f64` (NUL dan spasi di ujung dibuang; teks kosong = tidak ada; teks yang bukan angka: `Unreadable`). Sampel menjadi `NaN` bila sama persis dengan nodata, dibandingkan setelah nodata dibawa ke tipe sampel (untuk raster f32, nodata dibulatkan ke f32 dulu, seperti GDAL), atau bila bukan bilangan finite. DEM yang tidak menyatakan nodata menyimpan semua nilainya, termasuk -9999.
- `MAX_DEM_PIXELS` = 100.000.000 (10.000 x 10.000). Lebih dari itu `TooLarge`, diperiksa dari header sebelum piksel dibaca, sehingga header palsu tidak bisa memaksa alokasi besar. Batas decoder `tiff` diturunkan dari jumlah piksel itu (buffer dekode dan perantara = piksel x 8 byte + 1 MiB, nilai IFD 1 MiB), sehingga strip atau tile yang mengaku lebih besar dari raster, atau bom dekompresi, menjadi galat, bukan alokasi gigabyte. Hanya klaim strip besar yang diuji; bom dekompresi tidak diuji (tidak murah). Puncak memori sekitar 12 byte per piksel (raster terurai, lalu salinan `f64`), jadi sekitar 1,2 GB pada batas itu.

Menempatkan (`terrain`):
- CRS asal harus terproyeksi dalam meter atau geografis (derajat); CRS proyek harus terproyeksi dalam meter; bila tidak `Crs`. Sampel valid dikumpulkan lebih dulu, lalu semuanya lewat **satu** `Transformer` ke CRS proyek (tanpa transformasi bila kode EPSG sama, jadi koordinatnya tepat), dikurangi origin. z = nilai - z origin; tidak ada transformasi datum vertikal (geoid tidak diterapkan).
- Sampling: setiap baris dan kolom ke-`step` (0 dianggap 1), dan **selalu** baris dan kolom terakhir, sehingga tepi tidak hilang (sel terakhir bisa lebih sempit).
- Satu sampel valid di luar ±`PROJECT_BOUND_M` (x, y, atau z): `OutOfProject`, seluruh DEM ditolak, tidak pernah dipotong. Sampel `NaN` tidak dihitung.
- Segitiga: sel dengan empat sudut valid dibelah sepanjang diagonal (baris, kolom) ke (baris+1, kolom+1) menjadi dua segitiga; tiga sudut valid menjadi satu segitiga lewat ketiganya; kurang dari itu tidak ada. Arah putar dicek per segitiga lewat luas bertanda dan dibalik bila perlu (geotransform yang menurunkan sumbu baris, memutar, atau mencerminkan raster tidak merusak arah). Segitiga di bawah `MIN_TRIANGLE_AREA_M2` dibuang.
- Tile: segitiga milik tile centroid-nya (`TileKey::of`); simpul diduplikasi per tile sehingga tiap `TerrainPatch` berdiri sendiri. Patch diurutkan menurut `TileKey`. Tidak ada yang valid: daftar kosong, bukan galat.
- Batas jumlah: grid sampel dengan `kolom x baris` >= `u32::MAX` ditolak (`TooLarge`; `u32::MAX` penanda "tanpa simpul"). Jumlah piksel yang tidak cocok dengan ukuran: `Unreadable`.
- Batas: segitiga yang terlalu besar (`step` kasar) membuat simpulnya lebih dari `KERNEL_FRAME_BOUND_M` dari pusat tile; `add_terrain` menolak patch itu (`OutOfTile`). `auto_step` dengan `DEM_MAX_TRIANGLES` menjaga sel jauh di bawah 1 km pada DEM ratusan km persegi, tetapi bukan jaminan.
- Footprint tetap di z = 0 sedangkan medan memakai tinggi nyata (dikurangi z origin). Bangunan dari footprint tidak ikut naik ke medan; itu pekerjaan berikutnya.

Toleransi dan anggaran, `pub const` di `dem.rs`:
- `MIN_TRIANGLE_AREA_M2` = 1e-6 m² (1 mm x 1 mm). Hanya menangkap grid yang runtuh (dua sampel di titik yang sama), bukan permukaan nyata; sliver sebesar itu akan menggagalkan seluruh patch di Hew.
- `DEM_MAX_TRIANGLES` = 500.000, anggaran bawaan untuk `auto_step`. Diukur (release, Apple Silicon): `Document::ingest` satu tile berisi 50 ribu segitiga 0,08 dtk, 200 ribu 0,23 dtk, 400 ribu 0,48 dtk (sekitar 1,2 µs per segitiga); simpan 400 ribu segitiga 0,38 dtk (16 MB), tessellate lalu tulis OBJ 0,29 dtk; undo dan redo di bawah 0,01 dtk; `terrain` untuk DEM 4000 x 4000 ke 500 ribu segitiga di 81 patch 0,06 dtk (waktu baca GeoTIFF terpisah dan menurut ukuran berkas). Impor kernel jauh di bawah batas 10 dtk; anggaran ditentukan oleh renderer dan indeks inference per sel 200 m, yang belum diukur di sini.

Uji: `src/dem/tests.rs` (GeoTIFF ditulis dengan encoder crate `tiff`, tanpa fixture biner; property test untuk grid acak dengan `NaN` acak) dan `tools/tests/terrain.rs`.

## Toleransi
Dipusatkan di `footprint.rs`, `pub const`:
- `MIN_VERTEX_SPACING_M` = 1e-3 m. Hew menggabungkan titik dalam 1e-9 m. 1 mm jauh di bawah ketelitian ukur tepi bangunan, dan mencegah Hew menerima dua titik yang hanya kadang digabung.
- `DXF_AXIS_TOL` = 1e-9. Komponen x dan y ekstrusi DXF sekecil ini dianggap nol, dan |z| sebesar 1 dianggap ±1; CAD menulis (0,0,±1) persis, 1e-9 hanya menyerap pembulatan teks.
- `MIN_RING_AREA_M2` = 0,01 m² (10 cm x 10 cm). Lebih kecil dari ini bukan bangunan atau halaman dalam; biasanya sisa pembersihan persilangan.

Pengukuran terhadap PROJ (`tests/fixtures/crs`, 499 titik, kecuali 28992): galat terbesar 0,071 mm setelah origin dikurangkan.

## Non-goals (menyusul)
- Impor glTF/GLB, CityJSON, CityGML, 3D Tiles (v0.2 dan seterusnya). Ekspor CityGML, LOD2 ke atas, dan pemilih CRS tujuan di UI.
- Pengodean dbf lewat `.cpg`.
- Z (tinggi) dari berkas sebagai tinggi bangunan atau elevasi dasar. Dasar selalu z = 0.
- DEM: datum vertikal (geoid), banyak band, tile GeoTIFF yang diuji, meletakkan bangunan di atas medan.
