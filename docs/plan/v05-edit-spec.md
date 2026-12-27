# Spec v0.5 tahap 2 — menyunting

Status: **disetujui pemilik** 2026-12-27, termasuk tujuh keputusan di bagian akhir. Rencana: `v05-rencana.md`, tahap 2.

## Tujuan
Menyunting model menjadi lebih cepat dan lebih mudah ditebak: benda bisa dicerminkan, sudut bisa diukur, bentuk akhir terlihat sebelum klik, dan batas grup serta komponen tidak lagi menghalangi.

**Syarat mulai:** PR #136 (pin Hew v1.5.2) sudah di-merge. Seluruh spec ini memakai pin itu.

**Di luar lingkup:** cermin terhadap bidang miring, shortcut berupa urutan beberapa tombol, warna per grup atau per objek, dan pratinjau solid untuk tool selain Push/Pull.

## Temuan (dicek pada kode dan dengan percobaan di pin baru)

| Temuan | Bukti |
|---|---|
| Hew sekarang bisa mencerminkan solid dan grup: solid tetap tertutup, volume sama, dan bisa di-undo | Percobaan dua kotak dalam grup; 18 dan 16 m³ sebelum dan sesudah |
| Komponen tercermin sekarang bisa dibuka untuk diedit dan dipecah. Di pin lama keduanya ditolak | Percobaan; catatan batas di PR #56 |
| Tool cermin sudah ada di kode, tetapi hanya untuk komponen dan tidak punya tombol atau menu | `Tool::mirror`, `Scene::mirror` |
| **Salinan komponen lain tetap ada dan ikut berubah saat satu salinan diedit.** Hew v1.5 hanya menyembunyikan salinan yang dibuka | Percobaan tiga salinan; `open_explode_session` |
| Menggambar di dalam grup, pada bidang yang punya gambar di luar grup, sekarang tetap terpisah | Percobaan |
| Arah sebaliknya masih salah: garis yang digambar di luar grup menyatu ke gambar milik grup. Penolakan kita (`check_open_plane`) masih dibutuhkan untuk kasus itu | Percobaan: gambar grup naik dari 4 menjadi 10 garis |
| Hew punya gambar "terpisah" yang tidak menyatu dengan gambar lain di bidang yang sama, bisa dilanjutkan garis demi garis, dan bisa ditarik menjadi solid | Percobaan empat garis menjadi satu region, lalu Push/Pull |
| Menghitung bentuk hasil Push/Pull pada salinan solid memakan 0,01 ms (4 sisi) sampai 1,6 ms (400 sisi) di M4, belum termasuk triangulasi dan belum diukur pada proyek besar | Percobaan |
| Warna bisa disimpan sebagai atribut tag; atribut itu ikut saat tag diganti nama dan saat berkas disimpan. Tag harus didaftarkan lebih dulu | Percobaan |
| Huruf shortcut tertulis di dalam label di 16 bahasa, misalnya "Garis (L)" | `i18n/locales/*.json` |
| Untuk GH 65, objek tersembunyi di tingkat atas dan di dalam grup sudah tidak ikut STL, GLB, dan 3MF. Yang tersisa hanya anggota komponen | `shown` di `io/src/lib.rs` |

## 1. Cermin (#18, GH 51)

### Perilaku
- Tool **Cermin** di menu Alat dan toolbar. Bila sudah ada pilihan, tool langsung memakai pilihan itu; bila belum, klik benda yang akan dicerminkan.
- Berlaku untuk solid, grup, komponen, gambar 2D, dan pilihan campuran.
- Bidang cermin tegak lurus sumbu merah, hijau, atau biru. Awalnya sumbu merah; tombol panah menggantinya, sama seperti penguncian sumbu di tool lain.
- Bidang melewati titik di bawah kursor, dengan snap. Klik menjalankan cermin. **Enter** memakai titik tengah pilihan.
- **C** menukar antara membalik benda dan membuat salinan tercermin, sama seperti di Move.
- Sebelum klik, garis bidang dan garis bentuk hasil terlihat.
- Bangunan ber-LOD tidak bisa dicerminkan terhadap sumbu biru, karena atapnya akan berada di bawah. Aplikasi menolak dengan pesan.
- Satu langkah undo, juga untuk pilihan berisi banyak benda.

### Teknis
- Memakai transformasi Hew yang sudah dipakai Move dan Rotate, dengan matriks pantulan. Tidak ada kode geometri baru.
- Komponen tetap komponen: pantulan disimpan di penempatannya, sedangkan bentuk yang dipakai bersama tidak berubah. Salinan lain tidak ikut tercermin.
- Bangunan bertingkat LOD dicerminkan utuh: semua LOD, jendela, dan pintunya.
- Gambar tekstur ikut tercermin, jadi tulisan pada tekstur akan terbalik.
- Hasil yang keluar dari batas tile atau batas proyek ditolak sebelum ada yang berubah, seperti di Move.

### Selesai bila
- 10.000 kasus acak, termasuk bangunan beratap, berjendela, bertekstur, dan komponen: solid tertutup, normal ke luar, volume sama, dan dua kali cermin kembali ke semula, dalam toleransi kernel.
- Bangunan tercermin masih bisa diubah atapnya, ditambah jendela, dan lolos val3dity.

## 2. Busur derajat (#29)

### Perilaku
- Tool **Busur** di menu Alat dan toolbar, dengan tiga klik: pusat, arah awal, arah akhir. Hasilnya garis bantu melalui pusat pada arah akhir.
- Bidang ukur mengikuti face di bawah kursor pada klik pertama, atau tanah bila tidak ada face. Tombol panah mengunci bidang tegak lurus sumbu merah, hijau, atau biru.
- Kotak nilai menampilkan sudut selama kursor bergerak, dari 0° sampai 180°, dengan dua angka di belakang koma.
- Sudut bisa diketik dalam derajat, atau sebagai kemiringan seperti `1:12` (naik : datar) untuk atap dan ramp. Arah putarnya mengikuti sisi tempat kursor berada, atau berlawanan arah jarum jam bila kursor tepat segaris dengan arah awal. Nilai negatif ke sisi sebaliknya. Kemiringan dengan angka datar nol atau negatif ditolak.
- Garis bantu dibuat, di-snap, dihapus, dan disimpan sama seperti garis bantu dari Ukur.

### Selesai bila
- Sudut antara arah awal dan garis bantu sama dengan nilai yang diketik dalam 1e-9 rad, dengan arah garis diperhitungkan sehingga sudut di atas 90° tidak tertukar, pada 10.000 bidang dan sudut acak, juga dengan origin UTM.
- Arah awal atau akhir yang jatuh tepat di pusat setelah diproyeksikan ke bidang ukur ditolak dengan pesan.

## 3. Shortcut yang bisa diubah (#97, GH 52)

### Perilaku
- Jendela **Shortcut** di menu Bantuan: daftar semua perintah dan tool, tombolnya sekarang, dan kotak pencarian. Klik satu baris, lalu tekan tombol baru.
- Yang bisa dipakai: satu tombol, Shift + tombol, Cmd/Ctrl + tombol, dan Cmd/Ctrl + Shift + tombol.
- Bila tombol sudah dipakai, jendela menyebut pemiliknya dan menawarkan **Ganti** atau **Batal**. Ganti membuat perintah lama tidak punya tombol.
- Setiap baris bisa dikosongkan atau dikembalikan ke bawaan. Ada juga **Kembalikan semua**.
- Tombol baru langsung berlaku dan langsung terlihat di menu, toolbar, dan petunjuk.

### Yang tidak bisa diubah
- Enter, Esc, Tab, Backspace, Delete, tombol panah, angka, dan tanda baca, karena dipakai kotak nilai dan semua tool.
- Potong, salin, tempel, pilih semua, undo, dan redo, karena kotak teks memakainya; dan kombinasi milik sistem operasi, seperti Cmd+Q dan Cmd+H.

Selain itu, beberapa huruf punya arti tetap di dalam satu tool: jenis atap, operasi boolean, dan C untuk menyalin. Huruf itu tetap boleh dipakai sebagai shortcut, tetapi selama tool tersebut aktif, arti di dalam tool yang berlaku, seperti sekarang. Jendela Shortcut menyebutkan hal ini pada baris yang terkena.

### Penyimpanan
- Disimpan per pengguna di `~/.wangungis/shortcuts.json`, hanya yang berbeda dari bawaan. Setiap perintah punya nama tetap, bukan nomor urut, supaya tool baru tidak menggeser shortcut lama.
- Berkas rusak: aplikasi memakai bawaan, memberi tahu pengguna sekali, dan tidak menimpa berkas itu sampai pengguna mengubah shortcut. Nama yang tidak dikenal diabaikan.

### Teknis
- Semua tombol dibaca dari satu tabel. Sekarang tombol tersebar di menu dan di `handle_key`.
- Hanya kombinasi Cmd/Ctrl yang didaftarkan ke menu asli. Satu huruf dan Shift + huruf hanya ditulis sebagai teks di menu dan dijalankan aplikasi saat tidak ada kotak teks yang aktif.
- Huruf dihapus dari label di 16 bahasa dan ditambahkan dari tabel saat ditampilkan.

Bawaan baru: **X** untuk Cermin dan **D** untuk Busur. Keduanya belum terpakai.

### Selesai bila
- Dengan berkas kosong, semua shortcut sama seperti v0.4.
- Tidak pernah ada satu tombol untuk dua perintah, pada urutan perubahan acak.
- Tombol yang diubah bekerja di menu asli macOS dan di menu dalam jendela (Windows dan Linux), dan tidak berjalan dua kali.
- Mengetik di kotak teks tidak pernah menjalankan shortcut satu huruf.

## 4. Warna tag (GH 43)

### Perilaku
- Setiap tag di panel Tags punya kotak warna. Klik membuka pemilih warna.
- Menu Tampilan: **Warnai menurut tag**, nyala atau mati. Saat nyala, benda tampil dengan warna tagnya, atau warna tag grup atau komponen terdekat yang membungkusnya. Benda tanpa tag, atau dengan tag yang belum diberi warna, tetap memakai warna aslinya.
- Benda dengan beberapa tag memakai tag berwarna yang pertama menurut abjad.
- Material tidak berubah, dan ekspor tetap memakai material.
- Pada gaya Tekstur, warna tag menggantikan gambar tekstur. Pada X-ray warnanya setengah tembus, dan pada wireframe tidak terlihat karena face tidak digambar.

### Penyimpanan
- Warna disimpan sebagai atribut `wangungis.color` pada tag, di setiap tile. **Versi format berkas tidak berubah**; tag di berkas lama belum berwarna sampai pengguna memilihnya.
- Tile baru menerima warna dari tile yang sudah ada, dengan cara yang sama seperti tag tersembunyi sekarang. Bila tile di berkas dari luar berbeda warna, tile pertama menurut urutan nomor yang dipakai.
- Mengubah warna adalah satu langkah undo untuk seluruh proyek. Pilihan "Warnai menurut tag" tidak disimpan, sama seperti gaya face.

### Selesai bila
- Warna bertahan setelah ganti nama, undo dan redo, simpan dan buka, dan saat benda berpindah tile atau tile baru dibuat.
- Golden image untuk benda bertag, bertag lewat grup, bertag ganda, tag tanpa warna, dan tanpa tag.
- Undo warna yang berselang-seling dengan edit geometri di beberapa tile mengembalikan keduanya dengan benar.

**Catatan.** Kolaborator `ricoadtxx` menawarkan diri mengerjakan GH 43 pada 2026-12-15 dengan rancangan yang sama, dan belum dijawab. Percobaan di atas membenarkan rancangannya.

## 5. Pratinjau Push/Pull solid (GH 42)

### Perilaku
- Saat menarik, bentuk akhir terlihat sebagai solid dengan warna dan bayangannya, termasuk lubang saat menekan ke dalam dan tembus saat melewati dinding seberang.
- Berlaku untuk face solid, region gambar, banyak face sekaligus, dan mode "solid baru".
- Bentuk aslinya tidak digambar selama pratinjau solid tampil, supaya tekanan ke dalam terlihat. Pada mode "solid baru", dan saat pratinjau hanya berupa garis, bentuk asli tetap digambar.
- Bila jarak itu akan ditolak, yang terlihat hanya garis seperti sekarang. Pesan tetap muncul saat klik, bukan saat menggeser.

### Teknis
- Pratinjau menjalankan operasi yang sama pada salinan, jadi hasilnya sama dengan hasil klik. Proyek dan undo tidak tersentuh.
- Waktu menyalin tile dan triangulasi diukur lebih dulu pada salinan proyek Bontang. Bila menyalin seluruh tile terlalu lambat, yang disalin hanya objek yang ditarik.
- Mesh tile menyimpan letak tiap objek, sehingga objek asli bisa dilewati tanpa membangun ulang tile.
- Pratinjau dihitung ulang hanya bila jaraknya berubah, paling banyak sekali per frame.
- Bila satu hitungan lebih dari 8 ms, sisa tarikan itu memakai garis, supaya gerakan tetap lancar.
- Pratinjau memakai warna yang sedang tampil, termasuk warna menurut tag.
- Bidang potong juga memotong pratinjau, tetapi isian potongannya baru dihitung setelah klik.

### Selesai bila
- Titik dan face pratinjau sama dengan hasil klik, pada 10.000 tarikan acak.
- 95% frame saat menarik ≤ 16,7 ms di M4 pada salinan proyek Bontang, dan pratinjau solid benar-benar tampil di semua frame itu. Batas 8 ms dimatikan di test acak, supaya hasilnya tidak bergantung pada kecepatan mesin CI.
- Golden image untuk tarik keluar, tekan ke dalam, dan tembus.

## 6. Salinan komponen saat diedit (GH 44)

Pin baru sudah menyelesaikan bagian Hew. Yang dikerjakan di sini:

- memastikan salinan lain tergambar redup dan ikut berubah pada setiap langkah edit, juga setelah undo dan redo;
- salinan redup tidak bisa dipilih, tetapi bisa di-snap, seperti benda lain di luar grup yang terbuka;
- salinan di dalam grup atau di dalam komponen lain ikut berubah;
- memperbaiki penjelasan di `tools/SPEC.md` dan di kode yang masih menyebut salinan disembunyikan.

Batas: komponen yang sama di tile berbeda adalah komponen terpisah di Hew, jadi tidak ikut berubah. Ini sama seperti sekarang.

Selesai bila: test pada mesh tile menunjukkan jumlah dan bentuk salinan benar selama sesi edit, dan test itu gagal bila dijalankan di pin lama.

## 7. Menggambar pada bidang yang melewati batas grup (GH 45)

### Perilaku
- Menggambar tidak lagi ditolak karena ada gambar milik grup lain di bidang yang sama.
- Garis baru tidak menyatu dengan gambar di sisi lain batas, dan tidak mengubahnya. Garis baru tetap bisa membentuk region dan ditarik menjadi solid.
- Snap ke gambar di sisi lain tetap bekerja.

### Teknis
- Ukurannya adalah lingkup yang sedang dibuka, bukan sekadar di dalam atau di luar grup. Contohnya, saat grup induk terbuka, gambar milik grup anak juga berada di sisi lain batas.
- Bila Hew sudah memisahkan gambar di sisi lain, penolakan cukup dihapus. Ini terbukti untuk gambar bebas di luar grup yang terbuka.
- Bila belum, garis baru masuk ke satu gambar terpisah per bidang, dan garis berikutnya melanjutkan gambar yang sama. Gambar itu dicari di dokumen setiap kali, tidak diingat, supaya tetap benar setelah undo, hapus, atau pengelompokan.
- Grup bertingkat dan grup bersebelahan dicoba lebih dulu, sebelum kode ditulis.
- Aturan yang sama berlaku untuk menggeser, memutar, mencerminkan, menghapus, offset, dan menyalin garis di bidang itu.

### Batas
- Garis bebas yang sudah ada sebelum gambar grup itu dibuat tidak menyatu dengan garis baru di bidang tersebut.
- Garis di atas face solid tidak membelah face itu bila bidangnya juga berisi gambar milik grup.

Kedua batas ini hanya berlaku pada bidang yang juga berisi gambar milik grup, tempat aplikasi sekarang menolak sama sekali. Bidang tanah paling sering terkena: satu gambar tanah di dalam grup membuat batas ini berlaku untuk seluruh tanah di tile itu.

### Selesai bila
- Pada 10.000 urutan gambar acak di dalam dan di luar grup, termasuk grup bertingkat dan bersebelahan, gambar di sisi lain batas tidak berubah sedikit pun.
- Test regresi untuk kedua arah gagal bila perbaikannya dilepas.

## 8. Ekspor tanpa anggota komponen tersembunyi (sisa GH 65)

- Anggota komponen yang disembunyikan, langsung atau lewat tag, tidak ikut ke STL, GLB, dan 3MF, sama dengan OBJ dan CityJSON. Berlaku juga untuk komponen di dalam komponen.
- Bila semua anggota tersembunyi, komponennya tidak ikut. Bila tidak ada yang tersisa, ekspor ditolak dengan pesan yang sudah ada.
- Penyaringan dilakukan pada salinan dokumen; proyek tidak berubah.

Selesai bila: pada proyek acak dengan benda tersembunyi di semua tingkat, jumlah segitiga dan volume di STL, GLB, dan 3MF sama dengan OBJ, dalam ketelitian `f32`, dan testnya gagal bila perbaikannya dilepas.

## Yang disimpan

| Hal | Disimpan di |
|---|---|
| Warna tag | Proyek, sebagai atribut tag |
| Shortcut | Pengaturan pengguna |
| "Warnai menurut tag" | Tidak disimpan |

## Perubahan API publik

- `tools`: `Scene::mirror` menerima pilihan, titik, dan mode salinan; tool dan input Busur; `Scene::set_tag_color`, dan warna di `Scene::tags`; fungsi pratinjau Push/Pull.
- `render`: mesh pratinjau, daftar objek yang dilewati, dan pilihan warna menurut tag.

Tidak ada dependensi baru, perubahan versi format berkas, atau perubahan toleransi geometri. Teks baru ditambahkan ke-16 bahasa, dan ikon Cermin dan Busur digambar sendiri.

## Urutan PR

Satu PR satu bagian, masing-masing langsung ke `main`:

1. Ekspor tanpa anggota tersembunyi, dan salinan komponen saat diedit (bagian 8 dan 6).
2. Cermin.
3. Menggambar melewati batas grup.
4. Pratinjau Push/Pull.
5. Busur derajat.
6. Shortcut.
7. Warna tag. Bisa dikerjakan bersamaan dengan PR lain; yang selesai belakangan antara PR ini dan PR 4 memastikan pratinjau memakai warna tag.

Setiap perbaikan (GH 42, 44, 45, 65) dibuktikan sekali di PR-nya: testnya gagal tanpa perbaikan itu.

Untuk setiap PR: undo dan redo diuji, test acak memeriksa bahwa tidak ada solid terbuka, terbalik, atau punya face tanpa luas, lalu review Gemini Neon dan gerbang lokal. Setelah semuanya: uji di jendela asli macOS, termasuk menyimpan berkas v0.4 yang belum sempat diuji di PR #136, lalu uji pemilik.

## Yang disetujui

1. Cermin hanya terhadap bidang tegak lurus sumbu merah, hijau, atau biru; bangunan ber-LOD tidak terhadap sumbu biru.
2. Tombol bawaan baru: X untuk Cermin, D untuk Busur.
3. Daftar tombol yang tidak bisa diubah.
4. Dua batas pada menggambar melewati batas grup (bagian 7).
5. Warna tag disimpan sebagai atribut baru di berkas, dan ekspor tetap memakai material.
6. GH 43 dikerjakan `ricoadtxx`, dengan spec ini sebagai acuan. Bila belum ada PR saat enam PR lain selesai, Claude yang mengerjakannya.
7. Perubahan API publik di atas.
