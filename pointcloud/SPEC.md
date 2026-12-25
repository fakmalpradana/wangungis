# SPEC — `pointcloud` (wangungis-pointcloud)

## Tujuan
Mengimpor LAS atau LAZ menjadi cache ringan yang dapat dibaca per area dan per tingkat detail. Titik dibagi dengan grid dua dimensi lalu diacak secara deterministik, sehingga prefix sebuah chunk menjadi sampel yang tersebar.

## API publik
- `read_header(source)` memberi `LasHeader`: CRS milik LAS (`crs`, atau `crs_error` bila ada CRS tetapi tidak bisa dipakai), batas dari header LAS (`min`, `max`, sistem koordinat LAS sendiri), dan jumlah titik. Tidak membaca titik, jadi murah. LAS tanpa titik menghasilkan `NoPoints`.
  - CRS dibaca dari WKT VLR lewat `wangungis_geo::Crs::from_wkt` (authority EPSG milik node terluar menang), lalu dari GeoKey. GeoKey: kode proyeksi (`ProjectedCRSGeoKey`); nilai 32767 (buatan pengguna) adalah galat, tidak pernah diganti tebakan dari kunci geografis. Kunci geografis (`GeodeticCRSGeoKey`) hanya dipakai bila model (`GTModelTypeGeoKey`) bukan 1 (proyeksi) dan tidak ada kunci proyeksi. Model proyeksi tanpa kunci proyeksi juga galat. Direktori GeoKey yang tidak terbaca adalah galat. Yang pertama berhasil dibangun dipakai; bila tidak ada, galat pertama masuk `crs_error`. Bila WKT dan GeoKey ada, WKT dipercaya.
- LAZ (LAS terkompresi) melewati jalur yang sama: `read_header` dan `import_las` menerima keduanya, dikenali dari bit kompresi di header, bukan dari ekstensi. Semua aturan di bawah untuk LAS berlaku juga untuk LAZ. Dekompresi memakai crate `laz` lewat fitur `laz` crate `las`, satu thread.
- Sebelum crate `laz` membaca LAZ, `laz::check` (privat) memeriksa ukuran yang tertulis di berkas, karena crate itu mengalokasikannya sebelum membaca: jumlah ukuran item harus sama dengan panjang record; tabel chunk harus ada, jumlah chunk-nya masuk akal, dan jumlah byte chunk tepat mengisi data titik; pada LAZ berlapis (LAS 1.4) ukuran lapisan tiap chunk harus berjumlah tepat ukuran chunk; chunk harus memuat sedikitnya titik yang diklaim header. Gagal berarti `ImportError::Las` atau `ImportError::Truncated`, tanpa cache.
- `needs_reprojection(las, target)`: benar kecuali kedua CRS punya kode EPSG yang sama. CRS tanpa kode selalu dipindahkan.
- `cache_path(source, cache_dir, target_epsg)` membuat nama cache dari path kanonik, ukuran, waktu modifikasi sumber, dan EPSG target. LAS yang sama di dua CRS proyek punya dua cache.
- `import_las(source, cache, target, progress)` memindai LAS, menulis cache sementara, mengacak setiap chunk, lalu mengganti cache tujuan secara atomik. Dengan `target: Some(crs)` dan CRS LAS berbeda, X dan Y setiap titik dipindahkan lewat `wangungis_geo::Transformer` per batch 65.536 titik, di pass pemindaian dan pass penulisan, sehingga grid chunk, batas, dan kuantisasi semuanya dalam CRS target. Z tidak diubah (aturan v0.2). LAS tanpa CRS tidak pernah ditransformasi; dianggap sudah dalam CRS target. `target` wajib punya kode EPSG (nama cache memakainya); tanpa kode hasilnya `ImportError::Reproject`. LAS dengan CRS yang tidak bisa dibangun menghasilkan `ImportError::Reproject` bila ada target, dan diimpor apa adanya bila tidak. Transformasi yang gagal (mis. lintang di luar ±90°) membatalkan impor dengan `ImportError::Reproject` dan tidak meninggalkan berkas sementara.
- `CloudInfo.epsg` adalah CRS koordinat yang tersimpan (target bila dipindahkan, selain itu milik LAS). `CloudInfo.source_epsg` adalah CRS asli LAS.
- `prune_cache(cache_dir, max_bytes, keep)` menghapus cache `.wpc` yang paling lama tidak dipakai (waktu modifikasi tertua lebih dulu) sampai sisanya muat dalam `max_bytes`, dan berkas sementara `*.wpc.*.tmp` yang lebih tua dari `STALE_TEMP` (1 hari, sisa import yang prosesnya mati). Tidak menyentuh path di `keep`, berkas lain, atau subfolder. Folder yang tidak ada dianggap kosong. Mengembalikan jumlah byte yang dibebaskan; berkas yang gagal dihapus dilewati.
- `Progress` melaporkan fase, jumlah selesai, jumlah total, dan menerima pembatalan antarth-batch atau antarchunk.
- `CloudFile::open(cache)` memvalidasi seluruh metadata sebelum memercayai offset atau jumlah titik.
- `CloudFile::read(chunk, start, count)` membaca bagian chunk tanpa melewati ujungnya.
- `ChunkInfo::world(point)` mengubah posisi kuantisasi menjadi koordinat dunia.

- `CloudSet`: awan-awan satu proyek, dimiliki `tools::Scene`. `add(file, source)`, `remove(id)`, `set_visible(id, on)`. Tiap frame: `poll()` mengambil hasil baca, `plan(&View)` memilih jumlah titik per chunk dan meminta yang kurang, `take_changed(f)` memberi chunk yang berubah untuk diunggah, `draws()` memberi daftar gambar. `busy()` berarti masih ada bacaan berjalan. `pick(origin, dir, aperture)` memberi id awan dan titik di bawah sinar dalam kerucut; `pick_parallel(origin, dir, radius)` sama untuk proyeksi paralel (silinder; titik sejauh `radius` di belakang yang terdekat dianggap satu permukaan; tetap teliti walau `origin` jauh di belakang model). `View::parallel` membuat `plan` tidak mengecilkan chunk menurut jarak, dan `focal_px` menjadi piksel per meter. `bounds()` memberi batas lokal proyek.
- `CloudSet::area(min, max) -> Area`: potret (milik sendiri, bisa dikirim ke thread lain) dari awan terlihat di atas persegi panjang lokal proyek, beserta offset, kelas tersembunyi, dan kotak potong saat itu. `Area::read(cap) -> Result<AreaPoints, ImportError>` membuka cache lagi dan membaca bagian yang sama dari tiap chunk yang menyentuh persegi panjang (awalan chunk adalah sampel merata), sekitar `cap` titik paling banyak; `AreaPoints { points: Vec<([f64; 3], u8 /* kelas */)>, read, total }`.
- Per awan (`Cloud`): `point_size` (1 sampai 8 titik layar, lewat `set_point_size`) dan `offset` (meter dari posisinya di LAS, lewat `set_offset`, angka tidak finite ditolak). LAS dan cache tidak berubah; menggeser tidak mengunggah ulang.
- Pengaturan publik di `CloudSet`: `frame` (posisi dunia dari nol proyek), `draw_budget` (bawaan 2 juta titik), `load_budget` (bawaan 5 juta titik), `point_size` (ukuran untuk awan baru), `snap`, `slice`, `slice_on`, `moving` (awan yang sedang digeser, yang tidak bisa dipilih `pick`). `active_slice()` memberi kotak yang berlaku.
- Klasifikasi LAS (0 sampai 255) disimpan di `u16` keempat `CloudPoint.pos[3]`. `CloudInfo.classes` menghitung titik per kelas yang ada. Format cache v3: magic `WPCLOUD3`; cache lama (`WPCLOUD1`, `WPCLOUD2`) ditolak `CloudFile::open`, sehingga aplikasi mengimpor ulang. Ukuran struktur titik tidak berubah.
- Visibilitas per kelas: `CloudSet::set_class_visible(id, class, visible)` dan `class_visible(id, class)`. Tiap awan menyimpan topeng `Cloud::hidden_classes: [u32; 8]` (kelas `c` tersembunyi bila bit `c % 32` pada kata `c / 32` menyala). Mengubahnya tidak membaca atau mengunggah ulang chunk; `DrawChunk::hidden_classes` membawa topeng ke renderer, dan `pick` melewati titik kelas tersembunyi seperti titik di luar kotak potong. Batas yang diketahui: titik tersembunyi tetap dihitung dalam `draw_budget` pada `plan`, jadi menyembunyikan kelas tidak menambah kepadatan kelas lain. Begitu juga `bounds()` (dipakai zoom extents) tetap memakai batas seluruh awan, termasuk kelas yang disembunyikan, karena batas per kelas tidak disimpan di cache.
- Mode warna per awan (`Cloud::color_mode`, `ColorMode::{File, Height, Class}`, bawaan `File`): `CloudSet::set_color_mode(id, mode)`. Seperti filter kelas, mengubahnya tidak membaca atau mengunggah ulang chunk dan bukan langkah undo. `DrawChunk` membawa `color_mode` dan `height` (Z terendah dan tertinggi awan, lokal proyek sebelum offset) ke renderer. `CLASS_COLORS` adalah satu tabel warna sendiri untuk kelas ASPRS 0..18 ditambah abu-abu untuk kelas lain; `class_color(class)` membacanya. `SavedCloud::color_mode` disimpan di berkas pendamping; berkas lama tanpa kolom ini, atau nilai yang tidak dikenal, terbaca sebagai `File`. Format cache tidak berubah.
- `SavedCloud::hidden_classes` (daftar nomor kelas tersembunyi, terurut) disimpan di berkas pendamping; berkas lama tanpa kolom ini terbaca dengan tidak ada yang tersembunyi. Awan dimuat terpisah dari `apply_saved`, jadi pemanggil memulihkan topeng tiap awan dengan `set_class_visible` setelah awan ditambahkan.
- Berkas pendamping menyimpan ukuran dan offset per awan. Berkas lama tanpa keduanya tetap terbaca: ukuran dari `point_size` berkas, offset nol.
- `saved(dir)`, `apply_saved(&SavedClouds)`, `saved_clouds_path(project)`: berkas pendamping `<proyek>.pointcloud.json`. Nilainya diperiksa dan dipotong ke rentang saat dibaca.
- `CloudSet::pick_where(origin, dir, aperture, parallel, keep)`: seperti `pick` atau `pick_parallel`, tetapi titik yang ditolak `keep` (koordinat lokal proyek) dianggap tidak ada selama pencarian; dipakai bidang potong.

## Cara kerja LOD
Titik tiap chunk teracak, jadi awalan berapa pun panjangnya adalah sampel merata. `plan` menghitung luas chunk di layar, lalu jumlah titik yang menutupinya pada ukuran titik saat ini. Chunk di luar pandangan atau di luar kotak potong tidak digambar. Uji pandangannya `box_in_view(view_proj, acuan, min, size)`, publik karena renderer memakainya untuk tile dan layer: konservatif, kotak dibuang hanya bila kedelapan sudutnya di luar bidang potong yang sama. Bila total melewati `draw_budget`, semua chunk dikurangi dengan porsi sama, sampai lantai per chunk. Pembacaan berjalan di satu thread, paling banyak 16 sekaligus, yang terdekat lebih dulu, dan dilebihkan sedikit agar gerakan kecil tidak menyentuh disk. Bila memori melewati `load_budget`, chunk dengan kelebihan terbesar dipotong. Satu chunk dimuat paling banyak `MAX_CHUNK_POINTS`, supaya buffer tidak melewati batas GPU.

## Hasil ukur `AQ_27.las` (Mac Apple Silicon, build release, file sudah di cache OS)
26.546.545 titik, 902 MB, 1 × 1 km, UTM 48S. Disk dingin belum diukur.

| Ukuran | Hasil | Target |
|---|---|---|
| Impor pertama lewat aplikasi | 1,43 s | ≤ 60 s |
| Buka lagi dari cache sampai tampil | 0,06 s | ≤ 2 s |
| Berkas cache | 319 MB, 289 chunk, chunk terbesar 218.094 titik | ±35% LAS |
| RAM proses tanpa jendela, penuh dan dekat (`rss`) | 104 MB dan 132 MB, dari 31 MB | tambahan ≤ 200 MB |
| RAM di jendela asli Retina, setelah impor | 184 MB, 0% CPU saat diam | |
| Titik di memori, dekat | 4,3 juta (±52 MB) | ≤ 5 juta |
| Frame saat orbit, tampilan penuh, 500 ribu titik, 1280 × 800 tanpa jendela | median 4,8 ms, terburuk 9,9 ms | ≤ 33 ms |
| Pilih titik di bawah kursor, dekat, 2 juta titik | rata-rata 0,83 ms, terburuk 1,39 ms | ≤ 5 ms |
| Potong dan tampilkan semua | 0,3 ms dan 0,4 ms per frame | satu frame |

Angka ini milik satu mesin. GPU terintegrasi lain belum diukur; anggaran bisa diturunkan dari panel.

## Ketelitian reproyeksi
Galat transformasi mengikuti `geo` (≤ 1 mm untuk UTM, lihat `geo/SPEC.md`); ditambah kuantisasi chunk (setengah langkah per sumbu, lihat Invariant). Terukur di `tests/reproject.rs`: EPSG:4326 ke 32749 dan 32749 ke 32748 (lintas zona) masing-masing paling jauh 1,2 cm dari hasil `Transformer` pada titik yang dibaca ulang dari LAS (batas uji 1 cm ditambah setengah langkah kuantisasi). Tinggi (Z) tidak ditransformasi dan tidak ada koreksi geoid atau datum vertikal.
Catatan: grid chunk memakai kotak header yang dipindahkan lewat sampel 9 x 9, bukan citra eksaknya. Titik di luar kotak masuk sel tepi, jadi grid bisa tak rata tetapi tidak ada titik hilang. Kotak header yang rusak (mis. lintang di luar ±90°) membatalkan impor dengan galat reproyeksi.

## Hasil ukur LAZ
5.000.000 titik buatan (format 7), Mac Apple Silicon, build release, berkas di cache OS: LAS 180 MB diimpor dalam 0,23 s, LAZ 17,5 MB dalam 1,1 s. Data buatan ini sangat teratur; LAZ nyata biasanya lebih besar. Ekspor Agisoft Metashape berisi 241.562 titik (2,8 MB) diimpor dalam 0,19 s; berkas contoh crate `las` (LASzip, COPC, extra bytes) juga terbaca. LAZ nyata berukuran besar belum diukur. Karena masih jauh di bawah target 60 s, dekompresi paralel (`laz-parallel`) tidak dipakai.

## Batas LAZ yang diketahui
- Chunk LAZ lama (format 0 sampai 5) tidak menyebut jumlah titiknya. Header yang mengklaim sedikit terlalu banyak, masih di dalam chunk terakhir, tidak terdeteksi: titik tambahannya berisi sampah.
- LAZ tidak membawa checksum. Byte terkompresi yang rusak dapat terbaca sebagai titik yang salah tanpa galat.

## Invariant
- Setiap titik sumber berada tepat dalam satu chunk nonkosong.
- Batas cloud dan chunk adalah batas sebenarnya dari titik yang dibaca dan seluruh angkanya finite.
- Posisi disimpan sebagai `u16` relatif terhadap batas chunk; galat kuantisasi maksimum setengah langkah pada tiap sumbu.
- Rentang byte chunk berada setelah header dan sebelum tabel, tidak tumpang tindih, dan jumlah titik chunk sama dengan jumlah titik cloud.
- Satu batch baca paling banyak 65.536 titik dan 16 MiB, berapa pun panjang record yang ditulis header.
- Buffer tulis bersama dibatasi 64 MiB. Pengacakan hanya memuat satu chunk pada satu waktu.
- Impor gagal (termasuk reproyeksi), panik pembaca, dan pembatalan tidak meninggalkan berkas sementara.
- Versi format cache ada di magic header (`WPCLOUD3`). Cache dengan magic lain ditolak `CloudFile::open` dan dibangun ulang. Versi 2: `source_epsg`, koordinat dalam CRS target. Versi 3: kelas LAS di `pos[3]`.
- `prune_cache` tidak pernah menghapus berkas di `keep`, berkas non-cache, atau berkas sementara yang lebih muda dari `STALE_TEMP`.
- `plan` tidak pernah menggambar lebih dari yang dimuat. Memori tidak melewati `load_budget`, termasuk bacaan yang masih berjalan. `pick` hanya melihat titik yang sedang digambar dan ada di dalam kotak.

## Non-goals
- Menulis LAZ atau LAS.
- Menyimpan intensitas, waktu GPS, atau atribut LAS selain warna dan klasifikasi.
- Rendering: milik `render`.
