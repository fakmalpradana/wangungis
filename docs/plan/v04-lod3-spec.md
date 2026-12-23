# Spec dan rencana v0.4 bagian 3 — sisa LOD3

Mencakup #77 (template fasad), #78 dan #79 (library komponen, balkon, kolom, ornamen), #80 (multi-LOD), #81 (generalisasi), #50 (tekstur), #64 (LAZ), #72 (atap dari point cloud dan DSM), dan set uji 50 bangunan LOD3. Bagian 1 (`v04-modeling-ux-spec.md`) dan bagian 2 (jendela dan pintu) sudah selesai dan dipakai apa adanya.

Pemilik meminta pengerjaan mandiri sampai v0.4 siap rilis (2026-12-22). Keputusan bertanda **[K]** diambil agen dan bisa diubah pemilik saat beta.

## 1. Bangunan sebagai grup [K]

Satu bangunan bisa memiliki bagian (kusen, balkon) dan beberapa LOD. Semuanya disimpan sebagai anggota satu **grup bangunan**: grup Hew dengan atribut `wangungis.building` = 1. Menyalin, memindah, dan menghapus grup membawa semuanya, tanpa id yang bisa kembar.

- Atribut baru, semuanya tambahan di namespace `wangungis` (berkas lama tetap terbaca, aplikasi lama mengabaikannya):
  - grup: `building` = 1;
  - bagian (instans komponen): `part` = nama jenis (`window_frame`, `door_leaf`, `balcony`, `canopy`, `column`, `cornice`, `sill`);
  - solid LOD: `lod_rep` = 1, 2, atau 3. Hanya ada sejak bangunan punya LOD kedua; solid utama tanpa `lod_rep` dianggap LOD tertinggi.
- Grup dibuat saat pertama dibutuhkan (bagian pertama, atau LOD kedua). Solid tetap memegang atributnya sendiri.
- Grup bangunan yang tertutup **tembus** untuk alat Jendela, Pintu, Template fasad, dan Komponen: dindingnya bisa diklik tanpa membuka grup. Alat lain tetap memperlakukannya sebagai grup biasa. `replace_solid` mengembalikan solid baru ke grup asalnya (`Document::reparent_nodes`) di dalam transaksi yang sama, beserta nama, tag, dan semua atribut `wangungis`-nya. Hew menyimpan geometri anggota grup dalam koordinat tile (transformasi grup langsung mengubah anggotanya); test memastikan edit setelah grup dipindah dan diputar jatuh di tempat yang benar.
- Di dalam komponen yang tertutup atau terbuka: ditolak, seperti bukaan sekarang.

## 2. Template fasad (#77)

`FacadeSpec { floor_height, window: OpeningSpec, gap, margin, door: Option<OpeningSpec> }`, meter.

- Masukan ditolak kecuali semuanya finite, `floor_height`, `w`, `h` > 0, dan `gap`, `margin`, `sill` >= 0; `sill + h` jendela dan tinggi pintu harus kurang dari `floor_height` sedikitnya `lod::MIN_SIDE_M`.
- Lantai: `n = floor((tinggi dinding + IN_PLANE) / floor_height)`, sedikitnya 1. Tinggi dinding = tepi atas terendah dinding dikurangi titik terendahnya (dinding pelana: sampai tepi atap; segitiga pelana dibiarkan kosong).
- Kolom: `k = max(0, floor((lebar - 2 margin + gap + IN_PLANE) / (w + gap)))`. Sisa lebar dibagi ke celah: `g = (lebar - 2 margin - k w) / (k - 1)` untuk `k` > 1, jadi `g >= gap`, jendela pertama mulai tepat di `margin`; `k` = 1 ditaruh di tengah. `k` = 0: tanpa jendela.
- Ambang tiap jendela = `lantai * floor_height + sill`.
- Pintu: di tengah dinding yang diklik saja, tidak bergantung pada `k`, jadi juga mungkin saat `k` = 0. Jendela lantai dasar yang bertumpuk atau terlalu dekat dengan pintu dilewati.
- Jendela yang akan bertumpuk atau terlalu dekat dengan bukaan lama, atau keluar dari bentuk dinding, dilewati dan dihitung; sisanya tetap dibuat. Bila tidak ada satu pun yang bisa dibuat: ditolak.
- Cakupan: dinding ini, atau semua dinding tegak datar solid itu. Satu langkah undo. Batas 5.000 bukaan per perintah.
- UI: alat **Fasad** di toolbar (kelompok Bangunan) dan menu Alat: baris isian di bawah toolbar dengan tiga preset (Rumah, Kantor, Ruko) dan pilihan **Dinding ini** atau **Semua dinding**; hover pada dinding menampilkan garis bukaan dan jumlah lantai serta bukaan, klik membuatnya. Nilai terakhir diingat selama aplikasi terbuka.

## 3. Library komponen (#78, #79)

Bentuk dibuat oleh fungsi murni di `lod::parts` dari parameter, jadi tidak ada aset berkas. Setiap bentuk adalah satu solid tertutup, satu shell, face datar, diperiksa validator `lod` sebelum dipakai. Parameter yang membuat panel, kaca, atau rongga lebih sempit dari `MIN_SIDE_M`, atau tidak finite, ditolak dengan pesan sebelum bentuk dibuat. `door_leaf` ganda adalah satu badan dengan alur di tengah, bukan dua solid.

| Jenis | Ditempatkan di | Parameter (default, m) |
|---|---|---|
| `window_frame`: satu, dua, empat panel | bukaan jendela, mengikuti ukurannya | tebal batang 0,06; kedalaman 0,06 |
| `door_leaf`: penuh, berkaca, ganda | bukaan pintu, mengikuti ukurannya | batang 0,10; tebal 0,05 |
| `balcony`: pelat dengan parapet tiga sisi | dinding | lebar 2,4; kedalaman 1,2; pelat 0,15; parapet tinggi 1,0 tebal 0,10 |
| `canopy`: pelat | dinding | lebar 1,6; kedalaman 0,8; tebal 0,10 |
| `sill`: balok ambang | dinding | lebar 1,3; kedalaman 0,08; tinggi 0,05 |
| `cornice`: profil dua undak, selebar dinding | dinding | tinggi 0,30; kedalaman 0,20 |
| `column`: bulat (16 sisi) atau persegi, dengan alas dan kepala | permukaan mendatar mana pun atau tanah | diameter 0,30; tinggi 3,0 |

- Alat **Pustaka komponen** di toolbar dan menu Alat (nama "Komponen" sudah dipakai tombol pembuat komponen Hew). Baris isian memilih jenis dan parameternya; hover menampilkan garis bentuknya; klik menempatkan. Kusen dan daun pintu punya pilihan **Semua bukaan sejenis di bangunan ini**.
- Setiap ukuran menjadi satu definisi komponen Hew; penempatan berikutnya dengan parameter sama memakai definisi yang sama.
- Kusen dan daun pintu mengikuti bukaannya: memindah, menyalin, dan menghapus bukaan melakukan hal yang sama pada isinya, dalam langkah undo yang sama. Hubungannya dibaca dari letak, bukan disimpan: titik tengah sisi belakang bukaan dalam 1 mm **dan** arah luar yang sama (hasil kali titik > 0,99), jadi dua bukaan yang saling membelakangi tidak tertukar. Menempatkan kusen di bukaan yang sudah berisi menggantikan isinya. Bila dinding digeser dengan Push/Pull, kusen tidak ikut; menempatkan ulang memperbaikinya (batas yang ditulis di dokumen pengguna).
- Komponen buatan pengguna: komponen Hew biasa yang ditempatkan pengguna di dalam grup bangunan tidak bertanda `part` dan diekspor seperti sekarang. Library berkas antarproyek tidak termasuk v0.4.

### Ekspor
- Bagian di dalam grup bangunan: CityJSON `BuildingInstallation` dengan `parents`, Building memuat `children`; geometri `Solid` LOD 3 tanpa semantik. CityGML 2.0: `bldg:outerBuildingInstallation/bldg:BuildingInstallation/bldg:lod3Geometry/gml:Solid`, menurut urutan skema.
- Satu grup bangunan = satu `Building`, dengan kunci dari solid LOD tertingginya; kunci itu juga dipakai `children` dan `parents`. Solid utama lain tanpa `lod_rep` di grup yang sama menjadi Building sendiri, dan bagian menginduk ke yang pertama. Tanpa solid utama: `GenericCityObject` seperti solid lain.
- Bagian yang disembunyikan karena LOD 1 atau 2 sedang ditampilkan tetap diekspor. Bagian yang disembunyikan pengguna sendiri saat LOD tertinggi tampil tidak diekspor.
- Setiap solid bagian diperiksa seperti solid lain; yang gagal dihitung di `skipped`.

## 4. Multi-LOD (#80)

- Grup bangunan memuat paling banyak satu solid per `lod_rep`. Satu terlihat; lainnya disembunyikan (node hidden). Bagian (`part`) ikut tampil dan tersembunyi bersama solid LOD tertinggi. Tanpa `lod_rep` di grup, bagian selalu tampil.
- Info entitas: **LOD 1 / 2 / 3** untuk pindah, dan **Buat LOD lebih rendah**, yang membuat LOD 2 (bila sumbernya LOD 3) dan LOD 1, menggantikan yang lama. LOD yang dibuat tidak ikut berubah saat sumbernya diedit; perintah yang sama memperbaruinya. **[K]**
- Menu Tampilan: **Tampilkan LOD 1 / 2 / 3 / tertinggi** untuk semua bangunan sekaligus. Bangunan tanpa LOD itu tetap menampilkan yang ada.
- Ekspor CityJSON dan CityGML menulis satu Building dengan satu geometri per LOD, urut naik, dari semua anggota ber-`lod_rep` pada grup yang terlihat, juga yang tersembunyi. Kunci dan atribut dari LOD tertinggi, ditambah `lod1_height` dari LOD 1. Semantik dihitung per geometri (CityJSON: `semantics` di tiap geometri; CityGML: `lod2MultiSurface` dan `lod3MultiSurface` di `boundedBy`). Urutan elemen CityGML mengikuti `AbstractBuildingType`: `lod1Solid`, `lod2Solid`, `outerBuildingInstallation`, `boundedBy`, `lod3Solid`, dan diperiksa terhadap XSD resmi. Ekspor mesh dan 3D Tiles tetap menulis yang terlihat. Dua geometri dengan LOD sama tidak pernah ditulis; bila terjadi, yang terlihat menang, lalu yang pertama; sisanya dilewati dan dihitung.
- Grup yang disembunyikan seluruhnya tidak diekspor, seperti sekarang.

## 5. Generalisasi (#81)

- **LOD 3 → LOD 2:** semua ceruk persegi panjang diisi: yang berlabel selalu, yang tidak berlabel bila kedalamannya tidak lebih dari 0,5 m (model luar). Termasuk ceruk pintu yang memotong lantai: takik di face dasar ikut ditutup. Bagian tidak ikut. Atap, atribut, dan cat dinding dipertahankan.
- **LOD 2 → LOD 1:** garis luar = gabungan proyeksi semua face yang menghadap bawah, tanpa soffit bila solid punya `roof_overhang` (model luar tanpa atribut itu: tritisan ikut masuk garis luar, batas yang ditulis di dokumen); lubang halaman dalam dipertahankan; dibersihkan dengan aturan cincin `lod`; diekstrusi dari titik terendah sampai **rata-rata tinggi atap berbobot luas proyeksi** **[K]** (tinggi eksak di titik berat proyeksi tiap segitiga face atap, tritisan ikut dihitung). Tinggi acuan ditulis sebagai atribut `attr.lod1_height` = `mean_roof`. Atribut `roof` dan `roof_overhang` tidak disalin.
- Garis luar yang terdiri atas beberapa bagian terpisah, atau yang cincinnya menyilang atau menyentuh dirinya,: ditolak dengan pesan, tanpa mengubah apa pun.
- Berlaku untuk solid tertutup apa pun, termasuk yang tidak dibuat dengan alat WangunGIS.
- Hasil harus lolos pemeriksaan model yang sama dengan ekspor (`val3d`).

## 6. Tekstur (#50)

- Kernel Hew sudah menyimpan tekstur (`Material.texture`, byte PNG atau JPEG, ukuran dunia) dan kerangka UV per face. Yang ditambah: memilih gambar di panel cat, ukuran tekstur dalam meter, menggambar di renderer, dan mengatur posisi (geser, putar, skala) lewat isian pada face terpilih.
- Decode memakai crate `image` 0.25, yang sudah ada di `Cargo.lock` lewat eframe; fitur hanya `png` dan `jpeg`. Batas 8.192 piksel per sisi dan 64 MB berkas; ukuran dibaca dari header sebelum decode, lebih dari itu ditolak. Gambar dikecilkan saat diunggah bila melebihi batas GPU. `image` menjadi dependensi langsung, jadi butuh ADR singkat dan persetujuan pemilik sebelum merge, seperti LAZ.
- Ekspor `.glb` dan `.obj` mengikuti yang sudah didukung `mesh-export`; CityJSON dan CityGML tetap tanpa tekstur.

## 7. Atap dari point cloud dan DSM (#72)

- Masukan: titik (x, y, z) di dalam footprint solid prisma terpilih, dari point cloud terlihat (kelas 6 bila titik kelas itu sendiri memenuhi syarat jumlah dan cakupan di bawah, selain itu semua yang tidak disembunyikan) atau dari DEM GeoTIFF yang dipilih sebagai DSM.
- Cara: mencocokkan tiap jenis atap yang didukung `lod` ke titik, bukan mendeteksi bidang bebas. Untuk tiap jenis, tinggi tepi atap dan tinggi bubungan dicari dengan kuadrat terkecil yang tahan pencilan; jenis dengan rata-rata galat terkecil dipilih (tiap galat dipotong di 1 m), lalu jenis lebih sederhana menang bila, pada titik tempat kedua atap berbeda, galat mediannya paling banyak 5 cm lebih buruk (urutan: flat, shed, gable, hip, mansard; hip dan gable hanya berbeda di ujung, jadi median atas semua titik tidak bisa membedakannya). **[K]** `lod` hanya membuat satu arah bubungan (sejajar sisi panjang) dan satu arah miring; Shed yang titiknya miring ke arah lain dan gable yang melintang akan kalah galat, dan RMSE yang ditampilkan memberi tahu pengguna.
- Batas pencarian: tepi atap sedikitnya `MIN_SIDE_M` di atas dasar, bubungan sedikitnya `MIN_SIDE_M` di atas tepi atap, kemiringan paling curam 80°. Puncak prisma disetel ke tinggi tepi atap hasil pencocokan dalam langkah undo yang sama.
- Hasilnya masuk lewat `apply_roof`, jadi solidnya sama dengan atap buatan tangan dan selalu lolos validator. Galat (RMSE) dan jumlah titik ditampilkan sebelum pengguna menekan **Terapkan**.
- Kurang dari 20 titik, atau titik mengisi kurang dari 30% sel 1 m di dalam footprint: ditolak. Tanah: tinggi dasar solid tidak diubah.

## 8. LAZ (#64)

- Reproyeksi dan kelas sudah ada. Yang tersisa: membaca `.laz` lewat fitur `laz` crate `las`, dan pewarnaan per kelas LAS.
- **Dependensi baru** (`laz`), jadi PR-nya tersendiri, dengan amandemen ADR-009, dan tidak di-merge sebelum pemilik menyetujuinya (AGENTS.md §14).

## 9. Set uji 50 bangunan LOD3

- Test `io/tests/lod3_set.rs` membuat 50 bangunan dengan alat yang sama seperti pengguna: footprint persegi panjang, L, T, U, dan courtyard; semua jenis atap; template fasad; pintu; bagian. Benih tetap.
- Tiap bangunan memuat LOD 1, 2, dan 3. CI menjalankan val3dity dan cjval; benihnya tetap, jadi CI menuntut 50 dari 50 (kriteria rilis roadmap: 98%). Pemeriksaan internal `val3d` harus sepakat.

## Rencana kerja

Tiap butir satu cabang bertumpuk: brief, implementasi Sonnet, diff dibaca, gerbang lokal, review Neon, perbaikan dengan test, commit, PR.

1. `lod`: `parts` (bentuk) dan test invariant.
2. `tools`: grup bangunan, tembus grup, `replace_solid` di dalam grup.
3. `tools`: `facade` dan `Scene::add_facade`; `ui`: jendela template.
4. `tools`: penempatan bagian, bagian mengikuti bukaan; `ui`: alat Komponen.
5. `tools`: generalisasi dan multi-LOD; `ui`: Info entitas, klik kanan, menu Tampilan.
6. `io`: `BuildingInstallation`, multi-LOD, set uji 50 bangunan, CI.
7. `render`, `ui`: tekstur.
8. `lod`, `tools`, `ui`: atap dari titik.
9. `pointcloud`, `ui`: warna per kelas; PR terpisah: LAZ.
10. Uji sendiri di jendela macOS, audit, dokumen pengguna, versi 0.4.0, catatan rilis.

## Bukan lingkup v0.4
Impor CityJSON dan CityGML; library komponen antarproyek; pagar berjeruji; kusen melengkung; `BuildingPart`; tekstur di CityJSON dan CityGML; deteksi bidang atap bebas.
