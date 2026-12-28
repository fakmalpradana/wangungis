# Rencana v0.5

Status: **disetujui pemilik** 2026-12-24. Dokumen ini menetapkan isi, urutan, dan cara uji v0.5. Tiap tahap tetap mendapat spec sendiri yang disetujui pemilik sebelum kode ditulis.

`#n` adalah nomor di [`feature-matrix.md`](feature-matrix.md); `GH n` adalah issue GitHub.

## Tujuan

1. Model kota yang sudah bisa dibuat v0.4 menjadi mudah diperiksa: bisa dilihat tembus, dipotong, dan tetap lancar.
2. Atap bangunan yang rumit menjadi benar. Uji Bontang menunjukkan 975 dari 1.805 atap (54%) kurang pas.
3. Data kota bisa masuk, bukan hanya keluar: impor CityJSON.
4. Hasil bisa disajikan (scene, bayangan, dimensi, PDF) dan dikerjakan otomatis (CLI, Python, IFC).
5. Agen AI bisa memakai WangunGIS dengan mudah dan hemat token, lewat MCP.
6. Aplikasi siap menjadi berlangganan saat pemilik memutuskannya.

## Rilis dan tahap

Semua tahap tetap bernama v0.5, tetapi dirilis empat kali supaya pemilik bisa menguji lebih awal.

| Rilis | Tahap | Isi singkat |
|---|---|---|
| **v0.5.0** | 0 sampai 3 | Fondasi, tampilan, penyuntingan, atap dan data kota |
| **v0.5.1** | 4 | Presentasi: scene, bayangan, dimensi, teks, PDF/SVG |
| **v0.5.2** | 5 | Otomasi: CLI, MCP untuk agen AI, API Python, ekspor IFC |
| **v0.5.3** | 6 | Langganan: dukungan lengkap, tetapi belum diaktifkan |

## Tahap 0: Fondasi

Dikerjakan pertama karena hasilnya menentukan cara membuat tahap 2 dan 3.

| Langkah | Selesai bila |
|---|---|
| 0.1 Penutup v0.4: `/ponytail-audit`, `/ponytail-debt`, metrik, retrospektif, koreksi taksiran, status matrix; tutup GH 48 (LAZ) dan GH 53 (paket `.app` dan `.deb`) setelah diperiksa | Catatan ada di log sesi |
| 0.2 Benchmark (GH 54): waktu frame, buka proyek, impor LAS, snap | Angka awal tercatat dan ambang regresi diusulkan ke pemilik |
| 0.3 Percobaan pin Hew baru di branch `spike/` | Laporan tertulis: lolos atau tidak, dan apa yang berubah pada solid, komponen, bidang potong, scene, anotasi, `hlr`, dan `pdfwrite` |
| 0.4 Test snap pada koordinat UTM dan di tepi tile (#30, GH 73) | Test ada di CI |

**Mengapa mencoba pin Hew baru.** Pin sekarang adalah v1.3.1. Hew v1.5.2 (rilis stabil terbaru, 2026-12-05) punya dua hal yang kita perlukan:

- atribut per face (`face_attr_set`), syarat impor CityJSON tanpa kehilangan semantik;
- cermin (`flip_nodes`), sedangkan pin sekarang menolak cermin pada solid (`TransformError::Reflection`).

Biayanya: versi manifest berkas `.hew` naik dari 22 menjadi 33 dan versi geometri dari 8 menjadi 11. Berkas dari v0.5 mungkin tidak bisa dibuka v0.4; ini diperiksa di 0.3. **Pin tidak diganti sebelum pemilik menyetujui hasil percobaan.** Bila disetujui, aplikasi menyimpan cadangan berkas lama sebelum menimpanya dengan format baru. Bila ditolak, cermin dibuat dengan membangun ulang solid, dan impor CityJSON keluar dari v0.5.0 sampai ada cara lain yang disetujui pemilik.

**Hasil.** Percobaan lolos dan pemilik menyetujui penggantian pin (2026-12-25). Penggantiannya dikerjakan di PR sendiri sebagai pembuka tahap 2, dengan cadangan `<nama>.v0.4.bak`.

## Tahap 1: Melihat model

| Fitur | Yang didapat pengguna |
|---|---|
| Culling dan instancing (#37, GH 71) | Orbit tetap lancar pada model kota |
| Proyeksi paralel (#33, GH 50) | Tampak atas, depan, dan samping tanpa distorsi perspektif |
| Gaya face (#35, GH 49) | Shaded, tekstur, X-ray, wireframe |
| Bidang potong (#39) | Memotong bangunan untuk melihat isinya, dengan isian di potongan |
| Tema terang dan gelap (#98) | Pilihan di menu Tampilan |

Selesai bila:

- 95% frame saat orbit selesai dalam 16,7 ms (60 FPS) di M4, pada proyek uji tetap berisi 1 juta face;
- di kedua proyeksi, titik 3D yang terlihat dan diproyeksikan ke layar kembali ke titik yang sama saat dipilih atau di-snap, dalam toleransi snap yang berlaku;
- bagian yang terpotong tidak bisa dipilih atau di-snap, juga bila bidang potong melewati beberapa tile;
- setiap gaya face dan kedua tema punya golden image.

Culling dibuat menurut sudut pandang yang diberikan, bukan hanya kamera, supaya bayangan di tahap 4 tidak kehilangan objek di luar layar.

## Tahap 2: Menyunting

Spec: [`v05-edit-spec.md`](v05-edit-spec.md).

| Fitur | Yang didapat pengguna |
|---|---|
| Cermin (#18, GH 51) | Membalik seleksi, juga sebagai salinan |
| Protractor (#29) | Mengukur sudut dan membuat garis bantu miring |
| Shortcut yang bisa diubah (#97, GH 52) | Disimpan per pengguna |
| Warna tag (GH 43) | Mewarnai model menurut tag |
| Pratinjau Push/Pull solid (GH 42) | Bentuk akhir terlihat saat menarik |
| Salinan komponen tetap terlihat saat diedit (GH 44) | Tidak hilang lagi dari layar |
| Menggambar di bidang yang melewati batas grup (GH 45) | Tidak ditolak lagi |
| Objek tersembunyi di dalam komponen tidak ikut STL/GLB/3MF (sisa GH 65) | Sama dengan format lain |

Selesai bila: setiap perubahan model bisa di-undo dan di-redo; test acak 10.000 kasus tidak menemukan solid yang terbuka, terbalik, atau punya face tanpa luas; tiap fitur baru punya test perilaku; dan tiap perbaikan (GH 42, 44, 45, 65) punya test yang gagal pada perilaku v0.4.

## Tahap 3: Atap dan data kota

Spec: [`v05-city-spec.md`](v05-city-spec.md) (usulan, menunggu persetujuan pemilik).

| Fitur | Yang didapat pengguna |
|---|---|
| **Atap banyak bagian** (baru, dari uji Bontang) | Satu tapak dipecah menjadi beberapa bagian atap, dari titik, di aplikasi dan `wangungis-automodel` |
| Impor CityJSON (#85, GH 74) | Membuka data seperti 3D BAG, dengan atribut dan semantik |
| Georeferensi proyek yang sudah berisi gambar (GH 60) | CRS bisa dipasang belakangan |
| `wangungis-automodel` di paket rilis | Tidak perlu build dari sumber; login akun mengikuti keputusan 5 di [`skema-langganan.md`](skema-langganan.md) |

Atap banyak bagian belum ada di matrix, begitu juga server MCP dan langganan. Baris baru ditambahkan setelah rencana ini disetujui.

Selesai bila (Bontang, data yang sama dengan uji v0.4):

- atap kurang pas (jarak median titik ke atap lebih dari 0,25 m, sama dengan uji v0.4) turun dari 54% menjadi paling banyak 30% (usulan; ditinjau setelah percobaan pertama), dan persentase yang sama di `ptv3` tidak naik;
- garis tapak sama dengan hasil v0.4, dan semua geometri lolos val3dity;
- satu tile 3D BAG yang ditetapkan di spec, beserta bagian CityJSON yang didukung, diimpor, disimpan, lalu diekspor tanpa kehilangan atribut, semantik, atau LOD, dengan selisih koordinat paling banyak 1 mm;
- CRS yang dipasang belakangan tetap ada setelah simpan dan buka, dan undo lama tetap jalan;
- `wangungis-automodel` ada di arsip rilis ketiga OS.

**Rilis v0.5.0** setelah tahap ini.

## Tahap 4: Presentasi

| Fitur | Yang didapat pengguna |
|---|---|
| Bayangan (#38) | Menurut lokasi proyek, tanggal, dan jam |
| Preset gaya (#40) | Garis tepi, face, dan latar |
| Scene (#47) | Menyimpan kamera, tag, potongan, bayangan, dan gaya dengan nama |
| Dimensi (#53) dan teks (#54) | Ukuran dan label yang mengikuti objek |
| Ekspor PDF dan SVG (#56) | Gambar garis berskala |

Pin Hew sekarang sudah memuat dasar scene, bidang potong, dimensi, teks berpenunjuk, penghilang garis tersembunyi (`hlr`), dan penulis PDF (`pdfwrite`). Yang ditulis sendiri adalah alat, tampilan, dan bagian lintas tile, karena Hew hanya mengenal satu dokumen. Teks 3D diperiksa di spec tahap ini. Memakai `hlr` dan `pdfwrite` menambah dependensi, jadi perlu ADR dan persetujuan.

SVG ditulis oleh `hlr` sendiri, tanpa dependensi lain.

Selesai bila: arah bayangan cocok dengan posisi matahari acuan dalam 1°; scene kembali persis setelah simpan dan buka; garis sepanjang 10 m pada PDF dan SVG 1:100 terukur 100 mm dengan galat paling banyak 0,1 mm; semuanya juga lulus pada proyek beberapa tile.

**Rilis v0.5.1** setelah tahap ini.

## Tahap 5: Otomasi

| Fitur | Yang didapat pengguna |
|---|---|
| CLI tanpa jendela (#94, GH 72) | Impor dan ekspor massal dari terminal |
| **Server MCP** (baru) | Agen AI seperti Claude memodelkan bangunan langsung lewat WangunGIS |
| API Python (#95) | Skrip Python mengendalikan proyek, sebagai proses terpisah (ADR-007) |
| Ekspor IFC dasar (#92) | Lewat IfcOpenShell di sisi Python |

Usulan bentuk: paket Python menjalankan CLI dan berbicara lewat stdin/stdout, tanpa membuka port jaringan. Pengguna memakai Python miliknya sendiri; aplikasi tidak membawa Python. Karena itu ekspor IFC hanya tersedia dari Python, tidak dari menu aplikasi. Spec tahap ini juga memutuskan apakah `wangungis-automodel` menjadi bagian dari CLI baru; nama perintah yang sudah dirilis tetap berfungsi.

### MCP untuk pemodelan otomatis

v0.4 belum punya MCP. Integrasi AI sekarang adalah skill `pointcloud-to-lod` yang menyuruh agen menjalankan `wangungis-automodel` dan skrip Python di terminal, dengan pemasangan manual. MCP (Model Context Protocol) adalah cara baku agen AI memanggil alat, sehingga agen tidak perlu terminal.

| Masalah di v0.4 | Perbaikan |
|---|---|
| Harus memasang Rust, Python, dan beberapa paket | Satu program di paket rilis: `wangungis-automodel mcp`, dengan contoh konfigurasi siap salin |
| Gambar tinjauan dibuat skrip Python terpisah | Gambar dibuat di dalam alat |
| Agen membaca satu baris untuk tiap bangunan | Jawaban berupa ringkasan dan daftar yang bermasalah saja, per halaman; rincian hanya bila diminta |
| Semua bangunan ditinjau lewat gambar | Hanya bangunan yang ditandai, ditambah contoh acak |
| Proses lama menahan agen | Alat langsung memberi nomor pekerjaan; agen menanyakan kemajuan atau membatalkan |

Alat yang direncanakan, sengaja sedikit karena setiap definisi alat memakan token:

| Alat | Fungsi |
|---|---|
| `segment` | Menemukan bangunan dari point cloud, dengan atau tanpa tapak |
| `model` | Membuat LOD 1 sampai 3 untuk bangunan terpilih |
| `review` | Ringkasan, bangunan bermasalah, dan gambar bila diminta |
| `fix` | Mengubah atap, bentuk tapak, atau mengeluarkan bangunan |
| `export` | Menyusun proyek dan menulis berkas |
| `job` | Kemajuan, hasil, dan pembatalan |

Batas keamanan: berjalan lokal lewat stdin/stdout tanpa port jaringan; hanya membaca dan menulis di folder yang diizinkan pengguna saat memasangnya; tidak menimpa berkas tanpa izin eksplisit; isi berkas data diperlakukan sebagai data, bukan perintah. MCP versi pertama bekerja pada berkas, tidak mengendalikan jendela aplikasi yang terbuka. Gambar dan ringkasan yang diminta agen dikirim ke penyedia AI milik pengguna; ini ditulis di panduan.

Spec memilih antara SDK resmi `rmcp` (Apache-2.0, menarik `tokio`) dan penulisan sendiri di atas `serde_json`. Dependensi baru perlu ADR dan persetujuan. Skill lama diperbarui agar memakai MCP bila ada.

Ukuran keberhasilan memakai data Bontang yang sama. Angka v0.4: 1.435.584 token untuk 1.805 bangunan, yaitu 795 token per bangunan, belum termasuk token koordinator. Alur v0.4 diukur ulang lebih dulu dengan token koordinator, supaya perbandingannya adil.

- **token total**, koordinator dan semua agen, turun paling sedikit setengahnya, dengan model dan perintah yang sama, median tiga kali jalan (usulan);
- mutu tidak turun: persentase atap kurang pas tidak lebih tinggi daripada alur skill dengan versi alat yang sama;
- agen yang baru memakainya menyelesaikan contoh kecil dari pasang sampai ekspor tanpa perintah terminal selain pemasangan.

Selesai bila: ukuran MCP di atas tercapai; CLI berjalan di CI 3 OS tanpa layar dan memberi kode galat saat gagal; ekspor lewat CLI dan Python sama dengan ekspor aplikasi; IFC lolos validasi IfcOpenShell.

**Rilis v0.5.2** setelah tahap ini.

## Tahap 6: Langganan

Rancangan lengkap ada di [`skema-langganan.md`](skema-langganan.md). Tahap ini baru dikodekan setelah model langganannya diperiksa ahli hukum. Intinya:

1. Aplikasi tetap gratis sampai pemilik mengaktifkan langganan; tidak ada pengaktifan otomatis.
2. Setelah aktif, pengguna tanpa langganan atau masa coba tidak bisa masuk. Pekerjaan yang sedang terbuka tetap bisa disimpan dan diekspor.
3. Dukungannya dirilis lebih awal dengan saklar mati, supaya pengguna sudah memakai versi yang mengenalnya.

Selesai bila: seluruh alur bayar, gagal bayar, berakhir, dan bayar lagi lulus di server uji dengan mode uji penyedia, dan perilaku dengan saklar mati sama dengan sebelumnya.

**Rilis v0.5.3** setelah tahap ini. Mengaktifkan langganan adalah keputusan terpisah, bukan bagian dari rilis.

## Yang diuji mendalam

Semua fitur mendapat test otomatis. Sembilan bagian berikut diuji lebih dalam karena kesalahannya merusak data atau sulit terlihat.

| # | Bagian | Cara uji | Lolos bila |
|---|---|---|---|
| 1 | Berkas lama setelah pin Hew baru | Buka, simpan, dan buka lagi semua fixture dan proyek nyata (salinan Bontang dan `ptv3`) | Jumlah solid, warna, atribut, dan tag sama; volume sama dalam toleransi kernel |
| 2 | Atap banyak bagian | 1.805 bangunan Bontang, dibandingkan dengan hasil v0.4 | Target tahap 3; tidak ada bangunan yang hilang |
| 3 | Impor CityJSON | Bolak-balik 3D BAG dan Bontang; berkas rusak dan input acak | Atribut, semantik, dan LOD lengkap, koordinat ≤ 1 mm; berkas rusak ditolak dengan pesan, tidak crash |
| 4 | Cermin | 10.000 kasus acak, termasuk bangunan beratap, berjendela, bertekstur, dan komponen | Solid tertutup, normal ke luar, volume sama, dan dua kali cermin kembali ke semula, dalam toleransi kernel |
| 5 | Bidang potong dan proyeksi paralel | Golden image; luas potongan dibandingkan dengan hitungan, juga pada bangunan berlubang dan lintas tile; pilih dan snap | Gambar dan luas cocok; tidak ada snap ke bagian terpotong |
| 6 | Kinerja | Benchmark tahap 0 pada proyek uji 1 juta face dan proyek Bontang, sebelum dan sesudah | Target tahap 1; tidak melewati ambang regresi |
| 7 | API Python dan IFC (v0.5.2) | Hasil Python dibandingkan dengan hasil aplikasi; IFC divalidasi IfcOpenShell | Hasil sama; IFC valid dan terbuka di dua penampil IFC (dipilih di spec) |
| 8 | MCP (v0.5.2) | Bontang lewat agen, dibandingkan dengan alur skill; masukan rusak, jalur di luar folder izin, dan pembatalan di tengah pekerjaan | Target token dan mutu tahap 5; tidak ada berkas di luar folder izin yang tersentuh |
| 9 | Langganan (v0.5.3) | Daftar uji di `skema-langganan.md`, di server uji tanpa uang sungguhan | Pelanggan aktif tidak terkunci saat perpanjangan terlambat dikabarkan; pengguna yang berakhir tidak bisa masuk; pekerjaan terbuka selalu bisa disimpan |

Data asli pemilik di `data/` tidak diubah; uji memakai salinan di luar folder itu.

Pengujian berlapis tiga:

1. **Otomatis:** test unit, test acak, golden image, dan CI 3 OS. Ekspor kota diperiksa val3dity dan cjval.
2. **Jendela asli oleh Claude** di macOS, dengan HOME sementara.
3. **Pemilik** mengikuti langkah baru di `docs/user/uji-asap.md`. Windows dan Linux juga perlu diuji manusia, karena jendela berkas di sana belum pernah diuji.

## Alur tiap tahap

1. Claude menulis spec singkat. **Pemilik menyetujui.**
2. Sonnet menulis kode dan test, satu fitur per PR.
3. Gemini Neon mereview kebenaran; Claude memutuskan temuan dan menjalankan gerbang lokal.
4. PR dibuka, CI 3 OS hijau.
5. **Pemilik menguji.** Merge setelah pemilik setuju.
6. Sebelum rilis: `rc`, uji pemilik, lalu tag final. **Tag dan publikasi selalu dengan persetujuan pemilik.**

## Ditunda sampai setelah v0.5

Material PBR (#51), tekstur fasad dari foto (#52), dokumen 2D setara LayOut (#55), segmentasi ML (#96), impor OSM (GH 75), dan garis serta blok DXF (GH 67). Roadmap menaruh #51, #52, dan #55 di v0.5+ dan #96 sesudahnya, jadi penundaan tiga yang pertama adalah usulan baru. Tidak satu pun dibutuhkan tahap di atas.

## Risiko

| Risiko | Penanganan |
|---|---|
| Pin Hew baru mengubah perilaku geometri atau format berkas | Percobaan 0.3 lebih dulu, seluruh test, dan uji mendalam 1 |
| Berkas yang disimpan v0.5 mungkin tidak bisa dibuka v0.4 | Cadangan otomatis sebelum menimpa; ditulis di catatan rilis |
| Susunan 3D BAG (beberapa LOD dan `BuildingPart`) tidak pas dengan grup bangunan kita | Diperiksa di percobaan 0.3 dengan satu tile asli |
| Potongan, bayangan, dan gambar garis salah di batas tile | Fixture beberapa tile wajib di tahap 1 dan 4 |
| Versi Python dan IfcOpenShell pengguna berbeda-beda | Versi yang didukung ditulis dan diperiksa saat mulai, dengan pesan yang jelas |
| Pemecahan atap tidak mencapai 30% | Percobaan kecil dulu pada tapak ≥ 9 sudut, tempat 72% atap kurang pas; target diputuskan dari hasilnya |
| CI macOS sering dibatalkan karena GitHub tidak memberi runner | Jalankan ulang job yang batal; gerbang lokal tetap dijalankan di macOS |
| Token turun tetapi kesalahan model lolos dari tinjauan | Contoh acak selalu ditinjau; mutu dibandingkan dengan alur skill |
| Fork membuang kunci langganan, yang memang diizinkan AGPL | Diterima; pelindungnya merek, build resmi, dan layanan server |
| Model langganan bertentangan dengan AGPL | Pemeriksaan hukum sebelum tahap 6 dikodekan |
| Pengguna pergi saat aplikasi menjadi berbayar | Pengumuman lebih dulu, masa coba, dan berkas tetap milik pengguna |
| Lingkup besar | Tiap rilis berdiri sendiri; tahap 4, 5, dan 6 bisa digeser tanpa menahan v0.5.0 |

Belum ada taksiran jam. Angka v0.5 di roadmap (100/180/300 jam) adalah asumsi lama dan belum dikoreksi dengan data nyata.

## Keputusan pemilik

1. Isi dan urutan tahap, termasuk pembagian empat rilis.
2. Daftar yang ditunda.
3. Percobaan pin Hew v1.5.2. Penggantian pin diputuskan terpisah, setelah laporannya ada.
4. Target atap kurang pas paling banyak 30%.
5. Target MCP: token total turun paling sedikit setengahnya.
6. Skema langganan, dengan daftar keputusannya sendiri di `skema-langganan.md`.
