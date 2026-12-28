# SPEC — `automodel` (wangungis-automodel)

## Tujuan
Membuat bangunan LOD1, LOD2, dan LOD3 dari point cloud yang sudah diklasifikasi, tanpa jendela aplikasi. `segment` menemukan bangunan dan bentuk tapaknya, `model` membuat tiap level satu bangunan, dan `assemble` menggabungkannya menjadi satu proyek. Folder kerja menyimpan satu folder per bangunan, sehingga beberapa proses dapat mengerjakan bangunan yang berbeda bersamaan.

## Masuk (build resmi)
`licence::check(cfg, dir, now)` memutuskan apakah alat boleh jalan; `licence::require()` memanggilnya untuk build, pengguna, dan waktu sekarang, sebelum setiap perintah kecuali bantuan (`help`, `-h`, `--help`, tanpa argumen) dan `--version`/`-V`.

- Tanpa pengaturan akun saat build (`Config::from_build()` = `None`): selalu boleh.
- Selain itu `wangungis_account::peek_status` atas `~/.wangungis` (`HOME`, lalu `USERPROFILE`, sama dengan `ui`) harus `Valid`. `Expired` (termasuk jam yang dimundurkan) punya pesan sendiri; keadaan lain mendapat pesan belum masuk. Keluar dengan kode 1.
- Hanya membaca: tanpa jaringan, tanpa keychain, tidak ada berkas atau folder yang dibuat.
- Tidak ada variabel lingkungan atau pilihan untuk melewati pemeriksaan.
- Paket: arsip rilis ketiga OS dan `.deb`; `packaging/check-automodel.sh` menguji binary dari paket itu.

## API publik (segmentasi)
- `segment::segment(las, work) -> ProjectInfo`: membaca LAS atau LAZ lewat cache `wangungis_pointcloud` (`<work>/survey.wpc`), menemukan bangunan, lalu menulis `project.json`, `raster.bin`, dan `b/<id>/{building.json, points.bin}`. Berkas `lod<n>.hew` dan `lod<n>.json` dari run sebelumnya dihapus untuk id yang ditulis ulang. Cloud tanpa kode EPSG, tanpa kelas 6, atau tanpa kelas 2 dan 11 ditolak.
- `segment::find(cloud) -> Found`: tahap yang sama atas titik di memori (`Cloud`: `roof`, `ground`, `road`, `other`). Koordinat lokal proyek: x dan y dari 0 sampai 100 km, z paling jauh 100 km dari nol; di luar itu atau bukan angka adalah galat.
- `segment::overlap(buildings)`: luas (m2) yang tertutup lebih dari satu tapak, disampel tiap 0,25 m.
- `shape::Raster::open(work)`: label bangunan, tinggi atap tertinggi, tinggi tanah, dan penanda jalan, tanah, dan titik lain per sel.
- `shape::reshape(raster, building, points, shape) -> Building`: membuat ulang tapak sebagai `Rect`, `Ortho`, atau `Free` atas permintaan reviewer, tanpa uji lolos. `points.bin` tidak diubah. Galat bila bentuk itu tidak menghasilkan cincin sederhana.

- `footprints::segment_footprints(las, work, file) -> ProjectInfo`: mode tapak (`segment <las> <work> --footprints <file>`). `MIN_POINTS` = 10, `MIN_COVER` = 0,1.
- `check_editable(building)`: galat untuk bangunan dari tapak; dipakai `reshape` dan `drop`.

## Mode tapak
Outline berasal dari berkas GeoJSON atau Shapefile (menurut ekstensi), tinggi dari cloud. Aturan pemilik: **tapak yang berisi titik bangunan wajib dimodelkan; tapak tanpa titik bangunan dilewati; titik bangunan tanpa tapak dilewati.** Tapak dianggap berisi bila paling sedikit 10 titik kelas 6 berada di dalamnya DAN paling sedikit 10% sel 0,5 m-nya (pusat sel di dalam; paling sedikit satu sel) memuat salah satunya.

- **CRS:** tapak dipindah ke EPSG dan origin cloud lewat `to_local`. Berkas tanpa CRS dianggap dalam CRS cloud; begitu juga GeoJSON tanpa anggota `crs` yang angkanya bukan derajat. CRS yang disebut tetapi tidak dikenal adalah galat. Cloud tanpa EPSG memakai CRS berkas tapak bila CRS itu terproyeksi bersatuan meter.
- **Satu bangunan per poligon** hasil `to_local`; id = posisinya (mulai 1). Yang dilewati tetap memegang nomornya, hanya tidak ada di `buildings`.
- **Outline** dipakai persis seperti keluaran `to_local`: tidak disederhanakan dan tidak ada sudut yang digeser, sehingga tetangga tetap berbagi sudut. Satu pengecualian: jarum (cincin keluar lalu kembali dalam 1 cm) dan sisi di bawah 1 cm dibuang titiknya, karena pemeriksa solid dan pembuat atap menolaknya. Dari dua titik yang berdekatan, yang lebih kecil secara leksikografis tetap, ke arah mana pun cincin berjalan, sehingga tetangga tetap sama. Lubang yang runtuh dibuang. Poligon yang cincin luarnya runtuh atau luasnya di bawah 0,01 m² dihitung `unusable`, dan nomornya tetap terpakai.
- **Ukuran** sama dengan mode biasa (`sides`, `ground`, `roof_mid`, `roof_top`, `points.bin`). `iou` berisi bagian sel yang memuat titik (cakupan). Semua tapak, juga yang dilewati, diberi label di raster. `open` dihitung dari poligon tapak itu sendiri, bukan dari raster: sampel tiap 0,25 m sepanjang sisi (juga 1 cm dari kedua ujung), ke luar 0,02 sampai 1,5 m. Tapak tanpa pusat sel memakai cakupan = sel bertitik / maks(1, luas / 0,25), paling besar 1. `--door-side` pada sisi yang tidak terbuka penuh adalah galat. Tapak boleh melewati batas cloud.
- **Berkas:** `building.json` mendapat `footprint` dan `fields` (atribut berkas); `project.json` mendapat `footprints`, `skipped` (`id`, `reason` = "no points" atau "few points", `points`, `cover`, `area`, `ground`, `outer`, `holes`, `fields`), dan `unusable`. Berkas lama tanpa field ini tetap terbaca. `covered` = titik kelas 6 di dalam tapak yang dimodelkan.
- **Model:** atribut `attr.<nama>` dari `fields`, `attr.source` = `footprint` (menang atas field bernama `source` atau `ref`). Bendera `low` (`roof_mid - ground` < 2 m) dan `partial` (cakupan < 0,5). Bila atap terpilih tidak ada, eave-nya terlalu rendah, atau ditolak (tidak valid), jenis lain dicoba menurut kedekatan ke titik. Atap diganti datar (`roof_fallback`) bila: hasilnya tidak valid (pemeriksaan model, atau face atap dengan segitiga yang benar-benar muncul pada triangulasi Delaunay dan miring lebih dari 20° atau lebih rendah dari 1 mm, karena val3dity menolaknya dengan kode 204), tapak `low`, eave kurang dari 1 m di atas tanah, atau outline hampir persegi panjang (pembuat atap akan menggeser sudut lebih dari 0,5 mm). Bukaan hanya pada sisi yang terbuka penuh (`open` = 1), sehingga tidak ada jendela di dinding yang sebagian menempel tetangga. Pintu mulai 2 cm di atas tanah agar tidak menakik outline tanah. Bila pembuat atap menolak outline untuk LOD bawah, bangunan tetap dipakai dengan level yang ada.
- **Bagian LOD 3** (kusen, daun pintu) berada di dalam ceruk, jadi tidak keluar dari tapak; tidak ada ambang, kanopi, balkon, atau tangga.
- **Perakitan:** juga menulis `<out>.lod0.geojson` (semua tapak menurut id, koordinat dunia 1 mm, properti = field + `lod0_id`, `ground_z`, `status` = "modelled" hanya bila bangunan ada di proyek, "unmodelled", atau "skipped"; `reason`, `cover`, `points`) dan `<out>.hew.footprints.json`, memakai CityJSON dengan LOD 0, dan summary mendapat `footprints`, `skipped` per alasan, `unusable`.

## Cara kerja segmentasi
Titik asal proyek adalah minimum x dan y cloud yang dibulatkan ke bawah ke 1 m, z = 0.

1. **Raster** 0,5 m. Tinggi sel adalah titik kelas 6 tertinggi; bila titik tertinggi lebih dari 1 m di atas titik kedua, titik kedua yang dipakai (spike tunggal). Tanah adalah rata-rata kelas 2 dan 11, diisikan ke luar dari sel terdekat. Petak tanpa titik apa pun (atap gelap) sampai 400 m2 yang tepinya sebagian besar atap dan tidak menyentuh tepi data diisi dari tepinya; sel kosong yang keempat tetangganya atap diisi.
2. **Wilayah**: banjir (watershed) dari puncak atap ke bawah pada tinggi yang dihaluskan 3 x 3. Sel bertetangga hanya menyatu bila selisih tingginya paling banyak 0,9 m. Dua puncak digabung bila puncak yang lebih rendah kurang dari 0,9 m di atas pelananya. Batas antarwilayah diluruskan dua kali dengan filter mayoritas 5 x 5 di antara sel setinggi; bagian yang terputus karenanya menjadi wilayah sendiri. Tinggi isian lubang data diratakan seperti membran (100 lintasan), sehingga lubang tidak membuat langkah atau puncak sendiri.
3. **Wilayah kecil** (di bawah 12 m2, atau lebar rata-rata 2 × luas / keliling di bawah 1,5 m) diberikan ke tetangga dengan batas bersama terpanjang. Tandon dan rumah tangga jadi bagian atap tempatnya berdiri.
   **Gabung menurut keteraturan**: dua wilayah bersentuhan tanpa langkah nyata (median beda tinggi di batas di bawah 1,2 m, atau lebih dari separuh batas berada di lubang data) digabung bila persegi panjang atau tapak siku (sampai 8 sudut) gabungannya lebih pas: IoU naik paling sedikit 0,05 dari rata-rata tertimbang keduanya (cukup tidak turun bila batasnya lubang data), gabungan paling besar 250 m2. Keuntungan terbesar digabung lebih dulu.
4. **Saringan**: bangunan disimpan bila luasnya paling sedikit 12 m2, median atapnya paling sedikit 2 m di atas tanah, dan paling sedikit 40% selnya muat dalam cakram berdiameter 2,5 m (pagar dan selasar sempit gugur).
5. **Nomor**: id 1.. menurut baris setinggi 25 m dari selatan, lalu dari barat, menurut pusat massa.
6. **Arah**: tiap bangunan punya tiga calon arah. Arah blok adalah rata-rata berbobot panjang (modulo 90°) arah sisi kontur semua bangunan dalam 30 m. Arah sendiri diambil dari konturnya lalu dipertajam pada titik (±8° tiap 0,5°). Yang ketiga adalah arah persegi panjang terkecil. Bila arah blok berbeda kurang dari 8° dari arah sendiri, arah sendiri yang dipakai. Arah blok menang bila selisih IoU tidak lebih dari 0,03.
7. **Tapak** (luas sel di bawah 300 m2 disebut kecil):
   - `Rect`: persegi panjang berorientasi, sisi pada persentil 1 dan 99 titik; sisi mundur selama lebih dari 25% jalur luarnya berada di tetangga. Lolos bila IoU ≥ 0,80 (besar: 0,85).
   - `Ortho`: kontur sel dalam sumbu calon, sisi di bawah 1,5 m dibuang, tiap sisi ditaruh pada titik. Di antara semua arah dan batas sudut (4 sampai 24), dipilih sudut paling sedikit yang IoU-nya dalam 0,03 dari yang terbaik. Lolos bila IoU ≥ 0,78 (besar: 0,85 dan paling sedikit 60% kontur sejajar atau tegak lurus arah sendiri, sehingga kurva tetap `Free`).
   - `Rect` dipakai bila lolos, kecuali `Ortho` juga lolos dengan IoU lebih dari 0,08 di atasnya; lalu `Ortho` bila lolos.
   - Bila keduanya tidak lolos, satu bentuk teratur jadi calon: `Ortho` bila IoU-nya lebih dari 0,03 di atas `Rect`, selain itu `Rect`. Bangunan kecil memakainya bila IoU-nya ≥ 0,60, `Free` tidak lebih dari 0,25 di atasnya, dan paling banyak 12% di tetangga. Bangunan besar memakainya hanya bila IoU `Free` di bawah 0,85, IoU calon di atas `Free`, dan paling banyak 10% di tetangga (syarat 60% sejajar tidak berlaku di sini). Selain itu `Free`; bila `Free` tidak menghasilkan cincin sederhana, calon dipakai.
   - `Free`: kontur sel disederhanakan (Douglas-Peucker 0,9 m), paling banyak 60 sudut. Pada bangunan kecil, atau yang paling sedikit 60% konturnya searah, sisi dalam 20° dari arah blok diputar ke arah itu, bila hasilnya tetap paling banyak 60 sudut dan IoU-nya tidak turun lebih dari 0,03.
   - `Rect` dan `Ortho` yang lolos paling banyak 10% di tetangga; pada bangunan besar IoU-nya juga tidak boleh lebih dari 0,07 di bawah `Free`.
   - Courtyard (paling sedikit 10 m2) menjadi lubang bila berada di dalam cincin luar, berjarak paling sedikit 0,25 m dari cincin lain.
8. **Tumpang tindih**: tapak yang lebih dari 15% luasnya berada di atas tapak lain yang lebih besar diganti `Free`; bila tidak ada `Free` atau masih begitu, dibuang.
9. **Atribut**: `ground` adalah tanah terendah 1 m di luar sisi; `roof_mid` dan `roof_top` adalah median dan persentil 95 titik di dalam tapak; `Side.open` adalah bagian sisi tanpa bangunan lain sampai 1,5 m di luarnya; `Side.street` adalah bagian sel jalan atau tanah dalam 6 m di luarnya. `points.bin` berisi titik kelas 6 di dalam cincin luar yang diperbesar 1 m.

## Invariant
- Cincin luar berlawanan jarum jam, lubang searah jarum jam, semua cincin sederhana (orientasi eksak pada koordinat milimeter), tiap sisi ≥ 1,0 m.
- `sides.len() == outer.len()`.
- Hasil deterministik: masukan yang sama memberi berkas yang sama.

## Batas
- Deretan beratap datar tanpa langkah tinggi dan tanpa lembah tetap satu bangunan. Pemisahan menurut warna atap tidak dibuat.
- Aula dengan beberapa bubungan sejajar dapat terpecah menjadi beberapa bangunan.
- Atap gelap (lubang data besar, misalnya deretan rumah) masih terpecah menjadi potongan yang tidak sama dengan unit rumah sebenarnya; tapaknya siku menurut arah blok tetapi batasnya tidak dapat dipercaya.
- Selasar beratap selebar 2,5 m atau lebih dianggap bangunan.
- Tetangga boleh tumpang tindih (sekitar 2% luas total); keteraturan didahulukan atas ketepatan batas. Sebagian tapak berbeda lebih dari 10% dari luas selnya.
- `reshape` menghitung arah blok dari seluruh raster, dan hanya punya titik di sekitar tapak lama, sehingga hasilnya bisa sedikit berbeda dari `segment` untuk bentuk yang sama.
- Titik yang berada di sel tanpa bangunan tidak dihitung dalam `covered`.

## Model dan perakitan

`model::level(work, id, lod, options)` memodelkan satu bangunan dalam proyek sendiri (origin `project.json`) dan menulis `b/<id>/lod<n>.hew` serta `lod<n>.json`. `seconds` adalah waktu seluruh panggilan. Menulis LOD 2 menghapus LOD 3 lama.

- **LOD 1:** prisma atas outline (berikut lubang) dari `ground` ke `roof_mid`, paling rendah 2 m. Atribut: `class` = `Building`, `id` = `b<id>`, `attr.ref` = `<nama LAS>-<id>`, `attr.source` = `point cloud`.
- **LOD 2:** atap dicocokkan (`RoofPrism::fit`) dengan titik bangunan di dalam outline. Titik lebih dari 0,7 m di bawah puncak sel 0,5 m dianggap titik dinding dan dibuang. Bila median jaraknya di atas 0,25 m, jenis datar, sandar, pelana, dan limas juga dicoba satu per satu, dan yang lebih dekat sedikitnya 0,05 m menggantikannya. `--roof` memaksa satu jenis: tinggi eave dan bubungan dicocokkan sendiri lewat solid `lod::roof_solid_polygon_turned`. Gagal: atap datar di `roof_mid`, bendera `roof_fallback`. Median jarak titik ke atap model di atas 0,25 m: bendera `roof_poor`. File LOD 2 sudah memuat LOD 1 (dari atap, `make_lower_lods`).
- **LOD 3:** gaya `hall` (luas > 600 m2, atau satu lantai lebih dari 6 m, yang hanya mungkin dengan `--floor-height`), `office` (4 lantai atau lebih), `shophouse` (muka < 8 m, 2 lantai atau lebih), selain itu `house`. Tinggi lantai = tinggi eave / jumlah lantai bulat. Dinding mendapat bukaan bila `open` >= 0,6 dan cukup panjang. Pintu satu, di dinding terbuka dengan `street` terbesar, atau di `--door-side` (walau dinding itu tidak terbuka; dinding tertutup hanya mendapat pintu itu, tanpa jendela). Pilihan yang salah ditolak sebelum file apa pun ditulis. Sisi segaris yang menjadi satu face dihitung satu dinding, dengan `open` terkecil. Jendela tidak pernah lebih dari 60: celah diperlebar sampai paling sedikit satu jendela per lantai per dinding, lalu dinding yang tidak muat dibiarkan polos (dinding pintu tetap berpintu). Kusen dan daun pintu dipasang di semua bukaan, lalu LOD 1 dan 2 dibuat ulang. Jendela dan pintu adalah **asumsi** (titik hampir tidak mengenai dinding): atribut `attr.openings` = `assumed`. Bila tidak ada bukaan yang muat, tidak ada `lod3.hew`, bendera `no_opening`, dan LOD 2 tetap tertinggi.
- **Warna:** face atap = median RGB per kanal titik di atasnya (tegak dalam rencana, paling jauh 0,5 m dari bidangnya). Dinding = median titik paling jauh 0,5 m dalam rencana, dari 0,3 m di atas tanah sampai 0,3 m di bawah eave, bila sedikitnya 15; selain itu median semua titik dinding bangunan; selain itu abu-abu. Face atap tanpa titik memakai median titik atap di dalam outline. Sisi ceruk memakai warna dinding. Label `wangungis:*` dipertahankan. Face tanah tidak dicat.
- Setiap level diperiksa `validate_project`; kodenya masuk `problems`.

`assemble::assemble(work, out)` memasukkan file level tertinggi tiap bangunan yang tidak di-`drop` ke satu proyek (`insert_document`), menampilkan level tertinggi, lalu menulis `<out>.hew`, `<out>.hew.pointcloud.json`, `<out>.city.json`, dan `<out>.summary.json`. File tersimpan dibuka lagi dan diperiksa. `gross_floor_area` adalah perkiraan (luas x tinggi/3,2 m).

CLI: `segment` (`--footprints <file>`), `lod`, `show`, `reshape`, `drop`, `keep`, `assemble` (lihat `--help`). `segment` dan `reshape` menghapus file level yang sudah basi. Satu bangunan yang gagal (termasuk panic) tidak menghentikan yang lain.
