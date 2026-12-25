# Spec v0.5 tahap 1 — melihat model

Status: **menunggu persetujuan pemilik** (ditulis 2026-12-25). Rencana: `v05-rencana.md`, tahap 1.

## Tujuan
Model kota dan bangunan mudah diperiksa: tampak tanpa distorsi perspektif, tembus pandang, dipotong untuk melihat isi, dan tetap lancar.

**Di luar lingkup:** bayangan, scene tersimpan, dimensi, dan PDF (tahap 4); beberapa bidang potong sekaligus; preset gaya (#40); mengekspor model dalam keadaan terpotong; mengganti pin Hew (awal tahap 2). Tahap ini berjalan di pin sekarang.

## Temuan (dicek pada kode dan benchmark)

| Temuan | Bukti |
|---|---|
| Menggambar 1 juta face hanya 5,1 ms per frame di M4, tanpa UI. Proyek ptv3 di jendela asli pernah tercatat 11–23 ms per frame | `docs/metrics/bench-v0.4.md`; log sesi 2026-12-23 |
| Semua tile selalu digambar, juga yang di luar layar | `Renderer::draw` di `render/src/lib.rs` |
| Tampak "Atas" dan sudut lain dibatasi 1,5 rad (86°), jadi bukan benar-benar tegak lurus. Pada proyeksi paralel dinding akan ikut terlihat | `PITCH_LIMIT` di `ui/src/camera.rs` |
| Hew sudah mendukung jangkauan snap untuk proyeksi paralel (`ApertureMode::Cylinder`), tetapi peringkat snap antar sel, jangkauan sel, dan point cloud di kode kita hanya mengenal kerucut perspektif | `Scene::snap`, `cloud_snap` di `tools/src/lib.rs` |
| Hew sudah punya aturan snap untuk X-ray dan wireframe (`FacePolicy::SeeThrough` dan `Absent`), belum kita pakai | crate `inference` |
| Hew menyimpan satu bidang potong per dokumen di berkas `.hew`, tetapi tidak menggambarnya dan snap-nya tidak tahu apa pun soal bidang itu | `Document::set_section_plane`; crate `inference` |
| Panel dan tombol sudah punya warna untuk tema gelap, tetapi tidak ada pilihan di menu, dan latar model selalu terang | `ui/src/account.rs`, `App::render` |

## 1. Kelancaran

### Perilaku
- Tile yang seluruhnya di luar pandangan tidak digambar. Hal yang sama berlaku untuk point cloud dan layer.
- Kotak batas diuji terhadap matriks yang diberikan, bukan terhadap kamera, supaya bayangan di tahap 4 bisa memakai sudut pandang matahari.
- Kotak batas adalah batas isi tile yang sebenarnya, bukan petak 1 km, dan selisihnya terhadap kamera dihitung dalam `f64`.

### Pengukuran lebih dulu
Waktu frame diukur di aplikasi: UI, overlay, dan gambar model, saat orbit. Pengukuran ini dikerjakan sebelum optimasi, supaya yang diperbaiki adalah bagian yang benar-benar lambat.

**Instancing (GH 71) diusulkan ditunda.** Gambar model sudah tiga kali lebih cepat dari target, sedangkan instancing mengubah cara mesh dibangun. Instancing dikerjakan hanya bila pengukuran di aplikasi menunjukkan gambar model atau memori sebagai penyebab.

### Selesai bila
- 95% frame orbit di aplikasi ≤ 16,7 ms di M4, pada proyek buatan 1 juta face, jendela 1920 × 1080, satu putaran penuh dengan seluruh model terlihat. Angka proyek ptv3 dicatat dengan cara yang sama, sebelum dan sesudah.
- Gambar dengan dan tanpa pemotongan tile sama persis (golden image), termasuk tile yang hanya tersentuh tepi layar.

## 2. Proyeksi paralel

### Perilaku
- Menu Tampilan: **Perspektif** dan **Paralel**, satu yang aktif. Bawaan: perspektif.
- Saat berganti proyeksi, benda di kedalaman titik orbit tetap berukuran sama di layar.
- Tampak Atas, Depan, Belakang, Kiri, dan Kanan benar-benar tegak lurus, pada kedua proyeksi. Tampak Atas menaruh utara di sisi atas layar.
- Zoom mengecilkan atau memperbesar ke arah kursor; geser, orbit, zoom ke seluruh model, dan zoom ke pilihan bekerja seperti biasa.
- Pilih, seleksi kotak, snap, dan semua tool bekerja sama. Jangkauan snap tetap 8 piksel di kedua proyeksi.

### Teknis
- `Camera` mendapat pilihan proyeksi. Pada paralel, sinar tiap piksel sejajar dan titik mulanya berada di belakang seluruh model, sehingga benda di belakang mata orbit tidak terpotong.
- RTC pada paralel dihitung dari titik orbit, bukan dari mata yang jauh, supaya ketelitian `f32` tetap terjaga.
- Uji halangan snap memakai arah sinar, bukan garis dari satu titik mata. Peringkat antar sel memakai jarak ke sinar, bukan sudut; bila sama, yang terdekat ke mata menang, seperti sekarang.
- Saat pandangan tegak lurus ke tanah, arah atas layar diambil dari arah putar orbit, sehingga kamera tidak melompat dan matriks tetap finite.
- Proyek kosong memakai rentang kedalaman paling kecil, supaya matriks tetap sah.

### Selesai bila
- Titik terlihat yang diproyeksikan ke layar lalu di-snap kembali ke titik yang sama di kedua proyeksi (property test). Galat ≤ 1e-9 m dalam koordinat lokal proyek, juga dengan origin UTM dan di tepi tile. Titik uji berjarak lebih dari 8 piksel dari titik lain.
- Orbit melewati tampak tegak lurus tidak membuat gambar melompat.
- Dua dinding sejajar arah pandang tampak sebagai garis pada tampak Atas paralel (golden image).

## 3. Gaya face

| Gaya | Tampilan | Pilih dan snap |
|---|---|---|
| Warna | Warna material saja, tanpa gambar tekstur | Seperti sekarang |
| Tekstur (bawaan) | Seperti sekarang | Seperti sekarang |
| X-ray | Face setengah tembus, semua garis terlihat | Titik dan garis di belakang face bisa di-snap; klik face memilih yang terdekat |
| Wireframe | Hanya garis | Hanya titik dan garis; face tidak bisa dipilih |

- Dipilih di menu Tampilan. Berlaku untuk seluruh model.
- Pada X-ray, warna beberapa face yang bertumpuk bisa sedikit berbeda menurut urutan gambar. Ini batas yang diterima; mengurutkan face setiap frame terlalu mahal untuk model kota.
- Face X-ray tidak menulis kedalaman, supaya face di belakangnya tetap terlihat.
- Point cloud dan layer footprint tidak terpengaruh.
- Garis lengkung yang sengaja dihaluskan tetap tersembunyi di wireframe, sama seperti sekarang.

Selesai bila: tiap gaya punya golden image, dan test snap membuktikan titik di balik dinding terpilih pada X-ray dan wireframe, tetapi tidak pada dua gaya lain.

## 4. Bidang potong

### Perilaku
- Tool **Potongan** di menu Alat dan toolbar. Klik sebuah face: bidang potong dibuat sejajar face itu, melewati titik yang diklik. Klik di tanah kosong: bidang mendatar.
- Yang disembunyikan adalah sisi yang menghadap pengguna saat bidang dibuat. Perintah **Balik** menukar sisi.
- Bidang digeser sepanjang arah tegak lurusnya dengan menarik pegangannya, atau dengan mengetik jarak.
- Menu Tampilan: **Potongan aktif** (nyala atau mati), **Balik potongan**, **Hapus potongan**.
- Satu bidang untuk satu proyek, berlaku di semua tile, point cloud, dan layer.
- Potongan solid diisi satu warna, sehingga dinding dan lantai terlihat tebal. Bentuk yang bukan solid tertutup, seperti isian gambar 2D, hanya terpotong, tanpa isian. Pada X-ray isian setengah tembus; pada wireframe hanya garis tepi potongannya.
- Bidang yang baru dibuat berimpit dengan face yang diklik, jadi belum ada yang hilang sampai bidang itu digeser.
- Potongan hanya mengubah tampilan. Geometri, ekspor, volume, dan pemeriksaan tidak berubah.
- Bagian yang terpotong tidak bisa dipilih, di-snap, atau ikut seleksi kotak. Pilih semua tetap mencakup seluruh model. Isian potongan menghalangi benda di belakangnya, dan mengkliknya memilih solid yang terpotong.

### Penyimpanan
Bidang dan keadaan nyala atau matinya disimpan di isian yang sudah disediakan Hew, dalam koordinat tiap tile. **Format berkas tidak berubah**, dan `.hew` satu tile tetap terbaca Hew. Memasang atau menggeser bidang menandai proyek belum disimpan, tetapi tidak masuk undo, seperti kamera.

Bila tile menyimpan bidang yang tidak cocok satu sama lain (berkas dari luar), bidang tile pertama menurut urutan nomor tile dipakai dan sisanya diabaikan. Proyek tanpa satu pun tile, misalnya hanya point cloud, bisa memakai bidang potong tetapi tidak menyimpannya.

### Teknis
- Pemotongan dilakukan di shader, jadi menggeser bidang tidak membangun ulang mesh.
- Isian memakai stencil buffer: selisih jumlah face belakang dan depan di tiap piksel menentukan apakah piksel itu berada di dalam solid. Hitungannya naik dan turun, bukan ganjil-genap, karena kusen tertanam di dalam dinding. Hanya solid tertutup yang ikut dihitung, jadi mesh tile memisahkannya dari bentuk lain. Bidang depan kamera tidak boleh memotong solid saat menghitung.
- Isian membutuhkan format depth `Depth32FloatStencil8`. Bila GPU tidak mendukungnya, model tetap terpotong tanpa isian, dan aplikasi menampilkan pesan sekali. Format dengan depth 24 bit tidak dipakai, karena ketelitiannya kurang untuk model kota.
- Pilih face dan uji halangan: sinar hanya berlaku di bagian yang berada di sisi terlihat, baik saat mata di sisi terbuang maupun saat sinar menembus dari sisi terlihat ke sisi terbuang. Aturan yang sama berlaku untuk point cloud. Seleksi kotak memakai bidang potong sebagai sisi tambahan.
- Snap: Hew hanya memberi satu jawaban terbaik per sel, jadi menyaring jawabannya tidak cukup; sudut yang terbuang bisa menutupi sudut yang terlihat. Karena itu isi indeksnya yang diubah:
  - solid yang seluruhnya terbuang tidak masuk indeks;
  - garis solid dan bentuk lain yang terbelah dipotong tepat di bidang, lalu dimasukkan sebagai garis sementara Hew (`add_transient_segment`), bersama garis tepi potongannya;
  - snap ke face yang terbelah dijawab oleh pilih face di atas.
  - Batas: garis dari solid yang terbelah tidak dikenali sebagai milik objek tertentu, jadi inferensi sejajar ke garis itu bisa hilang.
- Face yang berimpit dengan bidang tetap terlihat, tanpa berkedip: shader menyisakan jarak kecil yang tetap, dan isian diberi depth bias. Jarak ini hanya untuk gambar; pilih dan snap memakai toleransi kernel.

### Selesai bila
- Luas isian yang dihitung dari piksel cocok dengan luas hitungan dalam 1%, untuk kotak, bangunan berlubang, bangunan dengan jendela, dan solid di dua tile (golden image di kedua proyeksi). Untuk solid yang tumpang tindih, luas acuannya adalah gabungan, bukan jumlah.
- Gambar 2D dan bentuk terbuka tidak menimbulkan isian.
- Tidak ada snap atau pilihan di sisi yang dibuang, pada 10.000 sinar acak, dengan bidang miring dan lintas tile.
- Simpan lalu buka mengembalikan bidang yang sama; proyek tanpa bidang potong menghasilkan byte yang sama seperti v0.4.

## 5. Tema

- Menu Tampilan: **Ikuti sistem** (bawaan), **Terang**, **Gelap**. Disimpan per pengguna, seperti satuan dan bahasa.
- Latar model, sumbu, panduan, dan warna seleksi punya pasangan untuk tema gelap. Warna material tidak berubah.
- Garis tepi di atas face tetap gelap di kedua tema. Pada wireframe tema gelap, garis tepi menjadi terang.
- Kontras teks panel paling sedikit 4,5:1. Garis tool, seleksi, dan garis wireframe paling sedikit 3:1 terhadap latar.

Selesai bila: kedua tema punya golden image, dan test menghitung kontras setiap pasangan warna di atas.

## Yang disimpan

| Hal | Disimpan di |
|---|---|
| Bidang potong | Proyek |
| Tema | Pengaturan pengguna |
| Proyeksi dan gaya face | Tidak disimpan; kembali ke bawaan saat aplikasi dibuka. Scene di tahap 4 yang menyimpannya |

## Perubahan API publik

- `render`: `Camera` mendapat proyeksi; fungsi baru untuk gaya face, bidang potong, dan warna tema; konstanta `DEPTH_FORMAT` diganti fungsi pada `Renderer`, karena formatnya bergantung pada GPU.
- `tools`: jangkauan tool mendapat mode kerucut atau silinder; fungsi baru untuk gaya snap dan bidang potong.

Tidak ada dependensi baru, perubahan format berkas, atau perubahan toleransi geometri. Teks baru ditambahkan ke-16 bahasa.

## Urutan PR

Satu PR satu bagian, masing-masing langsung ke `main`:

1. Pengukuran frame di aplikasi dan pemotongan tile di luar layar.
2. Proyeksi paralel dan tampak yang tegak lurus.
3. Gaya face.
4. Bidang potong: gambar, isian, dan simpan.
5. Bidang potong: pilih dan snap, serta tool.
6. Tema.

Setelah semuanya: uji di jendela asli macOS dengan proyek Bontang dan ptv3, lalu uji pemilik.

## Yang perlu disetujui

1. Instancing ditunda sampai pengukuran di aplikasi menunjukkan perlunya.
2. Satu bidang potong untuk satu proyek, disimpan di proyek, tidak masuk undo.
3. Bidang potong juga memotong point cloud dan layer footprint.
4. Tampak Atas menjadi benar-benar tegak lurus, juga di perspektif.
5. Proyeksi dan gaya face tidak disimpan sampai ada scene di tahap 4.
6. Perubahan API publik di atas.
