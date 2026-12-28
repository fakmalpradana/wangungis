# Spec v0.5 tahap 3 — atap dan data kota

Status: **disetujui pemilik 2026-12-28** (tujuh keputusan di akhir dokumen). Rencana: [`v05-rencana.md`](v05-rencana.md), tahap 3. Hasil percobaan: [`atap-banyak-bagian.md`](../research/atap-banyak-bagian.md).

## Tujuan
Atap bangunan sesuai dengan titiknya, data kota dari luar bisa dibuka dan disimpan kembali tanpa kehilangan isi yang didukung, proyek yang sudah berisi gambar bisa diberi lokasi, dan `wangungis-automodel` bisa dipakai tanpa membangun dari sumber.

**Syarat mulai:** tahap 2 sudah di-merge. Terpenuhi 2026-12-27.

**Di luar lingkup:** atap lengkung, pemisahan bangunan yang menempel di `ptv3`, impor CityJSONSeq, CityGML, dan IFC, tekstur dan material CityJSON, dan mengganti CRS proyek yang sudah punya CRS.

## Temuan (dicek pada kode dan dengan percobaan)

| Temuan | Bukti |
|---|---|
| Atap kurang pas turun dari 54,1% ke 1,9% di Bontang dan dari 39,4% ke 7,4% di `ptv3` (8,0% sebelum aturan "pakai yang lebih dekat") | Percobaan, solid nyata |
| Semua solid baru valid, dan garis tapak berubah paling banyak 0,0034 m² | val3dity, 9.175 geometri |
| Atap baru mengurangi jendela LOD 3 sebesar 15% (17% dengan aturan baru di bagian 1), karena tinggi dinding lama terlalu besar dan gaya bangunan ikut berubah | Percobaan; dua dugaan lain diuji dan gugur |
| Kernel menerima semua solid CityJSON Bontang pada kisi 0,1 mm, tetapi menolak sebagian kecil pada kisi 1 mm | Percobaan; 7 dari 1.805 LOD 2 dan 428 dari 24.870 LOD 3 |
| Bangunan kita hanya mengenal LOD 1, 2, dan 3; 3D BAG memakai 1.2, 1.3, dan 2.2 | `tools/src/lods.rs`; dokumentasi 3D BAG |
| Bidang potong sudah disimpan di luar undo dan ditulis ke salinan saat menyimpan. CRS bisa memakai cara yang sama | `Project::save` |
| Berkas `licence` milik aplikasi bisa diperiksa tanpa membuka keychain | `account::status` |

## 1. Atap banyak bagian

### Perilaku di aplikasi
- Baris **Dari titik** di tool Atap punya pilihan **Beberapa bagian** (bawaan) dan **Satu atap** (cara sekarang).
- Aturan cadangannya sama dengan alat di bawah. Bila cara lama yang dipakai, baris itu menyebutkannya. Garis hasil terlihat sebelum **Terapkan**, bersama jumlah bagian dan jarak median ke titik. Satu langkah undo.
- Hasilnya satu solid biasa: bisa dipotong, didorong, diberi jendela, dan diekspor seperti atap lain.
- Mengubah satu bagian secara terpisah belum ada. Pengguna memakai Push/Pull, atau mencocokkan ulang.

### Perilaku di `wangungis-automodel`
- LOD 2 memakai cara baru. Bangunan memakai cara lama bila cara baru gagal, solidnya tidak valid, tepi atapnya kurang dari 1 m di atas tanah, atau cara lama **lebih dekat** ke titik. "Lebih dekat" berarti jarak median semua titik atap ke solid jadi, ukuran yang sama dengan laporan. Jadi median tidak pernah naik.
- `--roof` tetap memaksa satu atap. `--parts one` memakai cara lama untuk semua.
- Laporan menulis jumlah bagian dan P90, selain median.

### Teknis
- `lod` mendapat dua fungsi: mencocokkan bagian ke titik, dan membuat satu solid dari garis tapak dan daftar bagian. Keduanya tanpa kernel dan tanpa UI, seperti atap yang ada.
- Batas dua sel ditentukan dengan orientasi eksak, bukan epsilon. Angka jarak memakai `RECT_TOL_M` dan `MIN_SIDE_M` yang sudah ada; **toleransi geometri tidak berubah**.
- Sel yang terlalu tipis diberikan ke tetangganya. Bila solid tetap ditolak, garis potong digeser beberapa cm, lalu denda dinaikkan. Baru setelah itu cara lama dipakai.
- Tiap bagian mendapat satu bidang datar tambahan 0,3 m di atas titik tertingginya. Bidang ini memotong atap seperti bidang lain, jadi semua face tetap datar dan atap tidak melambung di daerah tanpa titik. Belahan yang salah satu sisinya kurang dari 8 sel bertitik tidak dibuat.
- **LOD 3:** gaya dan tinggi lantai dihitung dari median tinggi dinding (berbobot lebar), bukan dari tepi atap terendah. Satu teras rendah tidak lagi menghilangkan pintu. Untuk bangunan dengan satu tinggi tepi atap hasilnya sama seperti sekarang.
- **Berkas:** `wangungis.roof` mendapat nilai baru `parts` bila bagiannya lebih dari satu. Dengan satu bagian nilainya tetap `flat`, `shed`, `gable`, atau `hip`. Versi format tidak berubah. Kode `roofType` CityGML untuk gabungan bentuk diperiksa di daftar kode resmi saat dikerjakan.

### Selesai bila
- Bontang: kurang pas ≤ 5% (rencana semula 30%) dan P90 di atas 1 m ≤ 10%. `ptv3`: kurang pas ≤ 12%.
- Tidak ada bangunan yang median jaraknya naik dibanding cara lama.
- Semua geometri kedua kota lolos val3dity, dan lantai dasar berbeda paling banyak 0,015 m² dari tapak.
- Pintu LOD 3 di Bontang paling sedikit 1.710 (cara lama 1.759, percobaan 1.718), dan bukaan hanya ada di dinding luar yang menyentuh tanah, bukan di dinding tegak antara dua bagian atap. Jumlah jendela dilaporkan, tetapi bukan target: jendela lama sebagian ada di dinding yang terlalu tinggi.
- 10.000 kasus acak (tapak L, T, U, bintang, dan berhalaman tengah; bagian dan bidang acak): tidak pernah panik, dan setiap solid yang dibuat tertutup dengan volume sama dengan integral tinggi atap (selisih paling banyak 0,0001 m³ atau sepersejuta volume, mana yang lebih besar). Paling sedikit 95% kasus menghasilkan solid; sisanya ditolak dengan galat.
- Bangunan di bawah 1.000 m² dengan paling banyak 64 sudut tapak dan 50.000 titik selesai dalam 1 detik di M4.

## 2. Impor CityJSON (#85, GH 74)

### Perilaku
- **Berkas > Impor > CityJSON** membuka CityJSON 1.1 dan 2.0 (`.json`, `.city.json`). Jendela menampilkan jumlah bangunan, LOD yang ada, CRS, dan ukuran, lalu meminta konfirmasi. Pembacaan berjalan di latar dan bisa dibatalkan.
- **CRS**, sama dengan impor tapak yang ada:

| Proyek | Berkas ber-CRS |
|---|---|
| Belum berisi apa pun | CRS dan origin diambil dari berkas |
| Punya CRS | Koordinat dikonversi ke CRS proyek |
| Berisi gambar, belum punya CRS | Ditolak dengan petunjuk untuk memasang CRS dulu (bagian 3) |

- Bila CRS berkas bukan meter, proyek kosong meminta pengguna memilih CRS proyek. Berkas tanpa CRS meminta pengguna memilihnya. Tinggi disalin apa adanya; datum vertikal tidak dikonversi, dan jendela menyebutkannya.
- Keadaan proyek diperiksa lagi saat pengguna menekan **Impor**, karena proyek bisa berubah selama berkas dibaca.
- LOD tertinggi ditampilkan; LOD lain bisa dipilih dari panel yang ada.
- Setelah impor, laporan menyebut apa yang dibuat, apa yang dilewati, dan alasannya. Seluruh impor adalah satu langkah undo. CRS yang dipasang oleh impor itu ikut dicabut bila impor di-undo, dan kembali bila di-redo. CRS yang sudah ada sebelumnya tidak pernah diganti.

### Yang didukung

| Bagian CityJSON | Menjadi |
|---|---|
| `Building` dan `BuildingPart` | Satu grup per `BuildingPart`, di dalam grup `Building`. `Building` tanpa bagian menjadi satu grup; `Building` yang punya geometri sendiri dan juga bagian menjadi grup dengan solid dan grup di dalamnya |
| `Solid` LOD 1.x, 2.x, 3.x | Solid dengan nama LOD aslinya |
| LOD 0, serta `MultiSurface`, `CompositeSurface`, dan solid yang ditolak kernel (tidak tertutup atau face-nya degenerate) pada LOD lain | Data mentah milik bangunan: disimpan dan diekspor kembali, tidak digambar |
| Atribut, termasuk kosong, daftar, dan objek | Atribut dengan jenis yang sama |
| Jenis permukaan dan atributnya | Atribut per face |
| `BuildingPart` tanpa solid yang bisa digambar, di bangunan yang punya solid | Data mentah milik `Building` |
| `Building` yang tidak punya satu pun solid yang bisa digambar, termasuk di bagiannya | Dilewati; id-nya ada di laporan |
| Jenis objek lain, `MultiSolid`, `CompositeSolid`, `GeometryInstance`, material, tekstur | Dilewati dan dihitung di laporan |
| Bagian tanpa induk, atau `parents` dan `children` yang tidak cocok | Berkas ditolak bila melingkar; selain itu `parents` yang dipakai, dan bagian tanpa induk menjadi bangunan sendiri. Dilaporkan |

### Teknis
- **LOD.** Nama asli ("1.2", "1.3", "2.2") disimpan sebagai atribut baru `wangungis.lod_name`, dan `lod_rep` tetap 1 sampai 3. Dua solid boleh punya `lod_rep` yang sama bila `lod_name`-nya berbeda. Urutannya menurut angka utama, lalu angka di belakang titik. Pilihan LOD untuk seluruh proyek tetap 1, 2, dan 3, dan memilih yang tertinggi di tingkat itu untuk tiap bangunan. Ekspor menulis nama asli bila ada.
- **Face yang tidak datar.** Kernel menolak face yang titiknya lebih dari `IMPORT_PLANE_DIST` (1 mm) dari bidangnya. Nilai kernel itu yang dipakai, bukan nilai baru. Face yang ditolak dibagi menjadi segitiga dengan nomor kelompok yang sama. Titiknya tidak digeser.
- **Setelah disunting.** Saat impor, tiap solid mendapat sidik bentuk: hash dari semua titik dan susunan face-nya, persis tanpa pembulatan. Bila ragu, hasilnya "berubah", yaitu arah yang aman. Ekspor membandingkannya dengan solid sekarang:
  - **Solid masih sama:** segitiga digabung lagi menjadi face aslinya, dan semantik serta atribut permukaan ditulis seperti di berkas.
  - **Solid berubah, termasuk dipindah atau diputar:** semantik solid itu ditentukan ulang dengan aturan ekspor yang ada, dan atribut permukaannya tidak ditulis. Nama LOD-nya tetap, supaya "1.2" dan "1.3" tidak bertabrakan.
  - **Data mentah** hanya ditulis bila semua solid pemiliknya masih sama dan tidak ada yang ditambah atau dihapus. Untuk itu, `Building` dan `BuildingPart` menyimpan daftar isinya saat impor. Pemilik LOD 0 pada `Building` mencakup semua bagiannya.
  - Atribut bangunan selalu ditulis. Laporan ekspor menyebut berapa bangunan yang data mentah atau atribut permukaannya tidak ditulis.
  - Data mentah tidak pernah dihapus dari proyek selama bangunannya ada. Jadi undo cukup mengembalikan bentuk, dan ekspor kembali lengkap.
  - LOD lain dari bangunan yang sama tidak ikut berubah, sama seperti bangunan buatan sendiri sekarang.
- **Yang disimpan.** `wangungis.lod_name`, `wangungis.cj_face` (jenis permukaan, atributnya, dan nomor kelompok, per face), `wangungis.cj_print` (sidik bentuk solid, dan daftar isi pada grup), dan `wangungis.cj_raw` (data mentah sebagai JSON, dalam meter lokal proyek). Membuka proyek seperti ini di v0.4.0 diperiksa sebelum PR 6 di-merge; hasilnya ditulis di `CHANGELOG.md`.
- **Berkas dari luar tidak dipercaya.** Batas awal: 1 GB per berkas, 10 juta titik, 200.000 objek, dan kedalaman JSON 128; jauh di atas tile yang diperiksa. Angka ini, indeks di luar daftar, angka yang tidak finite, dan induk yang melingkar diperiksa sebelum apa pun dibuat. Berkas yang rusak ditolak utuh dengan pesan; proyek tidak berubah.
- Tanpa dependensi baru: `serde_json` sudah ada.

### Selesai bila
- Bontang dan satu tile 3D BAG: impor, simpan, buka, ekspor, lalu dibandingkan. Untuk isi yang didukung (tanpa bangunan yang dilewati), atribut, semantik, LOD, dan hubungan induk sama; koordinat berbeda paling banyak 1 mm.
- Bangunan yang disunting lalu di-undo diekspor sama seperti sebelum disunting. Bangunan yang disunting tidak pernah diekspor bersama data mentah lamanya.
- 10.000 berkas acak dan rusak: tidak pernah panik dan tidak pernah mengubah proyek setengah jalan.
- Fixture kecil buatan sendiri dengan susunan 3D BAG ada di CI. Tile aslinya tidak disimpan di repo.
- Satu tile terbuka dan tampil dalam 10 detik di M4 (tile yang diperiksa: 3.028 bangunan, 9.087 solid, 15,8 MB).

## 3. Memasang CRS pada proyek yang sudah berisi (GH 60)

### Perilaku
- **Sistem koordinat proyek…** di menu bisa diisi pada proyek mana pun yang belum punya CRS. Pengguna memilih CRS dan menuliskan koordinat timur dan utara untuk titik nol proyek. Hanya CRS bermeter yang bisa dipilih, seperti sekarang. Tinggi nol proyek dianggap tinggi nol CRS.
- Gambar tidak bergerak dan tidak diproyeksikan ulang. Jendela menjelaskan hal ini, dan status bar menampilkan koordinat dunia setelahnya.
- Proyek ditandai berubah. Undo dan redo lama tetap jalan. Pemasangan CRS sendiri **tidak** masuk undo; jendela yang sama bisa mengubah atau mencabutnya, selama proyek belum disimpan dan belum ada point cloud, tapak, DEM, atau CityJSON yang diimpor setelahnya. Data itu sudah dikonversi ke CRS tersebut.
- Setelah disimpan, CRS hanya bisa dilihat, seperti sekarang.

### Teknis
- Origin disimpan di `Project` dan ditulis ke salinan tiap tile saat menyimpan, seperti bidang potong. Dokumen yang memegang undo tidak disentuh.
- Semua tile selalu ditulis saat menyimpan, jadi tidak ada tile yang tertinggal tanpa CRS. Tanda "belum disimpan" tidak hilang karena undo.
- Proyek yang dibuka dari berkas ber-CRS menghasilkan byte yang sama seperti sebelumnya.

### Selesai bila
- CRS bertahan setelah simpan dan buka, juga pada proyek beberapa tile, dan setiap tile lolos pemeriksaan yang sudah ada.
- Undo impor pertama pada proyek kosong mencabut CRS-nya; undo pada proyek yang sudah punya CRS tidak.
- Pada urutan acak edit, undo, redo, dan pemasangan CRS, undo sampai awal mengembalikan proyek ke bentuk awal, dan CRS yang dipasang lewat jendela tidak hilang.

## 4. `wangungis-automodel` di paket rilis

- Binary ditambahkan ke arsip ketiga OS dan ke paket `.deb`. Ukurannya sekitar 20 MB sebelum dikompres. `.dmg` dan pemasang Windows belum memuatnya; panduan menunjuk ke arsip.
- **Akun.** Build resmi memerlukan pengguna yang sudah masuk di aplikasi pada komputer itu (keputusan 5 di [`skema-langganan.md`](skema-langganan.md)). Alat membaca lisensi yang disimpan aplikasi, tanpa jaringan dan tanpa keychain. Bila belum masuk atau lisensinya kedaluwarsa, alat berhenti dengan pesan untuk membuka WangunGIS dan masuk. `--help` dan `--version` selalu jalan.
- Build dari sumber tanpa pengaturan akun tetap tanpa login.
- Akibatnya: komputer tanpa layar, seperti server, belum bisa memakai build resmi. Login untuk komputer seperti itu dibahas di tahap 5 bersama CLI.
- Panduan singkat di `docs/user/automodel.md`.

Selesai bila: di CI, binary dari arsip ketiga OS dan dari `.deb` menjalankan `--version` dan berhenti dengan pesan login yang benar saat dipakai tanpa lisensi. Contoh kecil dijalankan dengan build tanpa akun. Test dengan kunci uji membuktikan empat keadaan lisensi: sah, belum masuk, kedaluwarsa, dan build tanpa akun.

## Perubahan API publik

- `lod`: jenis untuk bagian atap, fungsi pencocokan, dan fungsi pembuat solid.
- `tools`: pencocokan dan penerapan atap banyak bagian di `RoofPrism` dan `Scene`; memasukkan bangunan dari CityJSON; daftar LOD bangunan dengan nama, menggantikan tiga saklar di `BuildingLods`.
- `scene`: `Project::set_origin`.
- `io`: pembaca CityJSON, dan ekspor yang memakai atribut per face serta nama LOD.
- `automodel`: isi laporan dan pilihan `--parts`.

Tidak ada dependensi baru, perubahan versi format berkas, atau perubahan toleransi geometri. Teks baru ditambahkan ke-16 bahasa.

## Urutan PR

1. Atap: fungsi di `lod`, dengan test acak.
2. Atap: `wangungis-automodel`, termasuk aturan gaya dan tinggi lantai LOD 3. Diukur pada kedua kota.
3. Atap: tool di aplikasi.
4. CRS pada proyek yang sudah berisi.
5. CityJSON: pembaca dan pemeriksaannya, tanpa UI.
6. CityJSON: memasukkan ke proyek, nama LOD, dan ekspor kembali.
7. CityJSON: jendela impor.
8. Paket rilis.

PR 2 dan 3 bergantung pada PR 1; PR 6 dan 7 pada PR sebelumnya. PR 4 dan 8 berdiri sendiri. Alur tiap PR sama seperti tahap 2.

## Risiko

| Risiko | Penanganan |
|---|---|
| Kode solid atap adalah kode geometri baru yang rumit | Test acak dengan volume pembanding, pemeriksa yang ada, val3dity dua kota, dan cara lama sebagai cadangan |
| Denda dan ambang cocok untuk dua kota ini saja | Keduanya berbeda jenis data; angkanya ditulis di `SPEC.md` dan ditinjau bila ada kota ketiga |
| Tile 3D BAG lain berbeda dari yang diperiksa | Yang tidak dikenal dilewati dan dilaporkan; berkas acak dan rusak diuji |
| Nama LOD mengubah banyak kode LOD | Dikerjakan di satu PR; proyek tanpa `lod_name` harus menghasilkan ekspor yang sama byte demi byte |

## Keputusan yang diminta

1. Cara atap baru menjadi bawaan, dengan target baru: Bontang ≤ 5% dan `ptv3` ≤ 12%.
2. Isi baru di berkas proyek: nilai `parts`, serta atribut `lod_name`, `cj_face`, `cj_print`, dan `cj_raw`. Versi format tidak berubah.
3. Batas impor CityJSON pada tabel di bagian 2, termasuk data mentah yang disimpan tetapi belum digambar, dan aturan ekspor setelah disunting.
4. Pemasangan CRS lewat jendela tidak masuk undo; CRS dari impor pertama ikut undo impor itu.
5. `wangungis-automodel` memakai login aplikasi, sehingga server tanpa layar menunggu tahap 5.
6. Izin mengunduh satu tile 3D BAG (CC BY 4.0) untuk diuji. Berkasnya tidak masuk repo.
7. Perubahan API publik di atas.
