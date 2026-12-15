# Uji asap WangunGIS

Untuk 3D engineer. Tujuannya memeriksa alur dasar: gambar, Push/Pull, undo, simpan. Catat apa yang terasa salah atau membingungkan, dengan langkah untuk mengulanginya.

## Menjalankan
Butuh [Rust](https://rustup.rs). Dari folder repo:

```bash
cargo run --release -p wangungis
```

Untuk membuka file: tambahkan `-- path/ke/file.hew`.

Di Windows, ikuti [panduan uji beta](panduan-uji-beta.md). Laporan memakai [format umpan balik](format-umpan-balik.md).

## Kontrol
| Aksi | Cara |
|---|---|
| Orbit | Seret tombol tengah, atau Alt + seret kiri (trackpad) |
| Pan | Shift + seret tombol tengah, atau Shift + Alt + seret kiri |
| Zoom | Scroll |
| Pilih / Garis / Persegi / Lingkaran / Poligon / Busur | Spasi / L / R / C / G / A |
| Push/Pull / Offset / Pindah / Putar / Skala / Cat / Hapus | P / F / M / Q / S / B / E, atau tombol di toolbar |
| Salin saat Pindah atau Putar | C atau tap Ctrl. Status bar menulis "Menyalin" |
| Solid baru saat Push/Pull | C atau tap Ctrl. Status bar menulis "Solid baru" (di tool lain, C berarti Lingkaran) |
| Masuk ke grup atau komponen | Klik dua kali dengan Pilih, atau tombol **Edit isi** |
| Keluar dari grup atau komponen | Esc saat tidak ada yang dibatalkan, atau tombol **Keluar** |
| Isi angka | Langsung ketik, lalu Enter. Muncul di status bar sebagai "Nilai" |
| Batal | Esc |
| Undo / Redo | Cmd+Z / Shift+Cmd+Z (Ctrl di Windows dan Linux) |
| Simpan | Cmd+S atau menu Berkas |
| Buka | Cmd+O atau menu Berkas |
| Simpan sebagai | Shift+Cmd+S atau menu Berkas |
| Kunci sumbu saat Garis atau Pindah; sumbu putar | Panah kanan = X, kiri = Y, atas = Z. Saat Garis, sumbu boleh keluar dari bidang gambar |
| Garis tegak lurus bidang gambar (keluar dari dinding) | Panah bawah |
| Garis miring | Ketik `30d` lalu Enter: 30° dari sumbu terkunci (tanpa kunci: dari X, atau horizontal di dinding), ke arah kursor. Lalu klik atau ketik panjang |

Baris di atas status bar selalu menulis apa yang ditunggu tool.

Kunci berlaku untuk satu segmen, lalu lepas sendiri. Sumbu yang keluar dari bidang gambar memakai bidang sumbu yang paling menghadap kamera.

Format angka: `5`, `2,5`, `5;4`, `5x4`, `250cm`, `1500mm`, `10ft`, `30d`. Angka tanpa satuan mengikuti satuan yang dipilih di status bar. Angka negatif untuk arah berlawanan. Tepat setelah menyalin: `x5` untuk lima salinan, `/5` untuk lima salinan yang mengisi jarak salinan pertama.

Warna penanda snap: hijau titik ujung, sian titik tengah, merah tepi, biru face, merah muda panduan dan sejajar atau tegak lurus. Nama jenis snap muncul di dekat kursor.

## Langkah
1. Jalankan tanpa file. Terlihat tiga garis sumbu: merah X, hijau Y, biru Z.
2. Tekan **R**. Klik satu titik di tanah. Gerakkan kursor: persegi oranye mengikuti.
3. Ketik `5;4` lalu Enter. Persegi 5×4 m tergambar, dengan isian abu-abu.
4. Tekan **P**. Arahkan kursor ke dalam persegi: garis tepinya menyala oranye. Klik.
5. Ketik `3` lalu Enter. Kotak setinggi 3 m terbentuk. Status bar: 1 objek, 12 segitiga.
6. Tetap di **P**, klik face atas, gerakkan kursor naik-turun, klik lagi. Tinggi berubah mengikuti kursor.
7. **Cmd+Z** berkali-kali sampai kosong, lalu **Shift+Cmd+Z** sampai kotak kembali.
8. Tekan **L**. Klik empat titik membentuk segi empat, lalu klik titik pertama lagi. Rantai berakhir sendiri. Dekatkan kursor ke sudut: penanda hijau muncul dan titik menempel.
9. Tekan **Cmd+S**: jendela penyimpanan OS terbuka. Pilih folder dan nama, misalnya `uji`. Buka menu **Berkas > Baru**: layar kosong. **Berkas > Buka**, cari file tadi: kotak yang sama muncul lagi. Buka **Berkas > Format yang didukung** dan baca apakah penjelasannya cukup jelas.
10. Gambar persegi di dinding atau atap kotak: face-nya terbelah. Tekan **P**, klik face baru, tarik keluar atau dorong ke dalam. Dorong sampai tembus untuk membuat pintu.
11. **Tugas referensi v0.1.** Dari layar kosong: buat kotak 5×4×3 m, gambar persegi 1×2 m di dinding menyentuh lantai, dorong tembus jadi pintu. Tekan **M**, tekan **C**, klik kotak, tekan panah kanan, gerakkan kursor ke kanan, ketik `7` lalu Enter, ketik `x10` lalu Enter. Ada sebelas kotak berpintu. Satu **Cmd+Z** menghapus semua salinan. Simpan, buka ulang: sama.
12. Tekan **E**, arahkan ke garis pintu yang belum didorong, klik: garis hilang dan face menyatu. Klik tepi kotak: seluruh kotak hilang. Cmd+Z mengembalikannya.
13. Tekan **Q**, klik sudut kotak, klik arah nol, ketik `90` lalu Enter. Lalu **S**, klik kotak, ketik `2` lalu Enter: dua kali lebih besar.
14. Tekan **C**, klik pusat, ketik `2` lalu Enter: lingkaran terisi, bisa di-Push/Pull jadi silinder. **G**, ketik `8s`, klik pusat, klik radius: segi delapan. **A**, klik dua ujung, gerakkan kursor, klik: busur. **F**, klik region, ketik `0,5` lalu Enter: tepi sejajar.
15. **Berkas > Ekspor**, pilih jenis `.obj` (atau `.stl`, `.glb`, `.3mf`) di jendela OS, simpan, buka di Blender. Skala dan posisinya harus sama.
16. Coba tombol tampilan: Atas, Depan, Kanan, Iso.
17. Tekan **Spasi**, klik kotak, Shift + klik kotak lain, tekan **Grup**. Tekan **M**, geser: keduanya ikut. **Pecah** mengembalikan. **Komponen** lalu salin dengan **M** dan **C**: salinannya berbagi geometri. **Delete** menghapus yang terpilih.
18. **Garis panduan.** Tekan **T**. Klik tepi bawah kotak (penanda merah atau sian). Gerakkan kursor menjauh: garis oranye sepanjang tepi mengikuti, dan status bar menulis jarak tegak lurus dari tepi. Ketik `2` lalu Enter: muncul garis merah muda sepanjang ±200 m, dan status bar menulis "Panduan dibuat". Tekan **R**, dekatkan kursor ke garis itu: titik menempel. **Hapus panduan** menghapusnya.
19. **Follow Me.**
    1. Tekan **Zoom extents** supaya kotak besar di layar. Tekan **R**, klik di dinding kotak, jauh dari tepinya, ketik `1;1` lalu Enter: persegi kecil.
    2. Tekan **L**, klik di tengah persegi. Tekan **panah bawah**. Baris petunjuk menulis "Terkunci tegak lurus bidang".
    3. Gerakkan kursor menjauh dari dinding, ketik `3` lalu Enter. Tekan **Esc**.
    4. Klik **Follow Me**, klik persegi (tepinya menyala oranye), klik garis: terbentuk batang menyatu dengan kotak. **Cmd+Z** membatalkannya.
    5. Di tempat kosong, tekan **L**, klik tanah, tekan **panah atas**, ketik `2` lalu Enter: garis tegak. **Esc**. Klik tanah lagi, gerakkan kursor, ketik `30d` lalu Enter, ketik `2` lalu Enter: garis miring 30° dari X.
20. **Dua tile, tanpa file besar.** Tekan **Baru**. Tekan **R**, klik dekat titik potong sumbu, gerakkan kursor ke arah sumbu X merah, ketik `800;10` lalu Enter. Tekan **Zoom extents**. Status bar: 1 tile. Klik tanah kosong di dekat ujung jauh, ketik `10;10` lalu Enter. Status bar: 2 tile. Tekan **L**, klik persegi kecil itu, dekatkan kursor ke sudut persegi panjang: penanda hijau muncul walau beda tile.
21. **Opsional, hanya bila punya model kota.** Buka filenya. Status bar menyebut "Dipecah menjadi N tile". Gambar sesuatu, lalu Cmd+Z. Lewati langkah ini bila tidak punya file.
22. **Satuan.** Di status bar, ganti `m` menjadi `mm`. Tekan **R**, klik tanah, ketik `5000;4000` lalu Enter: persegi 5×4 m. Tekan **T** dan ukur tepinya: status bar menulis `5000 mm`. Kembalikan ke `m`. Tutup dan buka lagi aplikasinya: pilihan satuan tetap diingat.
23. **Tooltip dan sejajar.** Tekan **L** dan gerakkan kursor ke sudut kotak: dekat kursor tertulis "Titik ujung". Gambar satu garis miring di tanah, lalu Esc. Mulai garis baru di tempat lain. Lewatkan kursor di atas garis miring tadi, lalu arahkan kursor searah dengannya: garis pratinjau menjadi merah muda dan tertulis "Sejajar tepi". Klik. Segmen berikutnya bisa dibuat "Tegak lurus tepi" terhadap segmen itu. Panjang yang diketik mengikuti arah itu. Periksa apakah inferensi ini membantu atau justru mengganggu saat Anda menggambar bebas.
24. **Solid baru dari face.** Tekan **P**, tap **Ctrl** (status bar: "Solid baru"), klik atap kotak, ketik `2` lalu Enter. Terbentuk solid kedua di atas kotak, dan kotak asal tidak berubah; dengan **M** keduanya bisa dipindah sendiri-sendiri. Ini berbeda dari SketchUp, yang menambah face pada satu benda. Cmd+Z membatalkannya sekali jalan.
25. **Cat.** Tekan **B**. Baris warna muncul di bawah toolbar. Pilih Bata, klik atap: atap berwarna, tetapi sisi lain tidak. Pilih warna lain lewat pemilih warna, klik dinding. **Hapus cat**, klik atap: warnanya hilang. Cmd+Z, simpan, buka lagi: warna tetap ada. Ekspor `.glb`, buka di Blender: warnanya ikut. Model tanpa cat kini abu-abu, bukan krem: nilai apakah tampilan ini nyaman.
26. **Edit isi grup.**
    1. Buat dua kotak berjauhan. Tekan **Spasi**, klik kotak pertama, tekan **Grup**.
    2. Tekan **P** dan klik atap kotak yang digrup: tidak ada yang terjadi, karena isinya tertutup.
    3. Tekan **Spasi**, klik dua kali kotak itu. Status bar menulis "Mengedit: Grup", dan kotak kedua memudar.
    4. Tekan **P**, klik atap, ketik `1` lalu Enter: atap naik. Coba Push/Pull atau hapus kotak kedua: tidak bisa.
    5. Tekan **Esc**: grup tertutup lagi dan kotak kedua kembali normal. Tekan **M**, geser grup: isinya ikut dengan bentuk baru. Cmd+Z berjalan mundur melewati tutup, edit, dan buka.
27. **Edit isi komponen.** Buat komponen dari satu kotak, salin dengan **M**, lalu klik dua kali salah satunya. Salinan lainnya hilang dari layar selama mengedit; ini batas v0.1. Tarik atapnya, tekan **Esc**: kedua salinan ikut berubah.
28. **Tags.** Di panel kanan, bagian Tags: pilih kotak, isi "Lantai 1" lalu **Buat dan beri**. Hilangkan centangnya: kotak hilang dan tidak bisa di-snap. Centang lagi. Coba **Lepas**, **Ubah nama**, **Hapus**, dan simpan lalu buka ulang.
29. **Outliner.** Di panel kanan, bagian Outliner: setiap objek, grup, dan komponen punya satu baris. Klik **+** pada grup untuk melihat isinya. Klik baris untuk memilih, klik dua kali untuk masuk. Hilangkan centang untuk menyembunyikan. Pilih baris, isi nama, tekan **Ubah nama**. Bila punya model kota, buka dan periksa apakah panel tetap ringan.
30. **Snap Push/Pull.** Buat dua kotak, tinggi 3 m dan 6 m. Tekan **P**, klik atap kotak rendah, arahkan kursor ke sudut atap kotak tinggi: penanda dan tulisan "Titik ujung" muncul. Klik: tinggi keduanya sama persis. Coba juga tepi, dan atap kotak lain dari tengahnya.
31. **Push/Pull dua objek.** Tekan **Spasi**, klik kotak pertama, Shift + klik kotak kedua. Tekan **P**: tepinya tetap menyala. Klik atap salah satunya, ketik `1` lalu Enter: keduanya naik 1 m, dan satu **Cmd+Z** mengembalikan keduanya. Cara lain: di tool **P**, Shift + klik dua face atau dua persegi gambar, lalu ketik jarak atau klik tinggi. Shift + klik lagi melepas.
32. **Impor point cloud.** **Berkas > Impor point cloud**, pilih `.las`. Jendela progres muncul di kanan bawah dan aplikasi tetap bisa dipakai; **Batal** menghentikannya. Setelah selesai, kamera memuat seluruh awan. Status menulis jumlah titik. Orbit dan zoom: nilai apakah terasa ringan, dan catat bila tersendat. Tutup lalu impor file yang sama lagi: harus nyaris seketika. Pada proyek baru yang masih kosong, impor pertama lebih dulu membuka jendela **Sistem koordinat proyek**, sudah terisi dari LAS (EPSG dan titik tengah). Periksa lalu tekan **OK**; **Batal** membatalkan impor. Status bar kini menulis `EPSG:…` (arahkan kursor untuk nama sistemnya), dan saat kursor menempel pada titik, koordinat E, N, Z serta lintang, bujur WGS84. **Berkas > Sistem koordinat proyek** menampilkan atau, pada proyek baru yang kosong, menetapkannya tanpa LAS.
33. **Membangun di atas awan.** Dari tampilan atas, tekan **R**, klik sudut bangunan: tooltip menulis "Titik awan". Klik sudut seberang, lalu **P**, klik persegi itu, arahkan ke titik di atap, klik: tembok berhenti setinggi atap. Untuk menggambar di tanah di bawah atap, klik titik tanah, atau matikan **Snap ke titik** di panel. Simpan, buka lagi: awan ikut muncul. Berkas `<proyek>.pointcloud.json` harus ikut bila proyek disalin.
34. **Ukuran titik dan potong area.** Geser **ukuran titik** di panel: langsung berubah. Tekan **K**, dari tampilan atas klik dua sudut mengelilingi satu bangunan: titik di luar kotak hilang, dan yang di dalam menjadi lebih rapat. Klik tanda silang di tengah sisi atas, gerakkan, klik lagi: sisi turun. Coba dari samping, dengan snap ke titik atap. **Tampilkan semua** memunculkan semuanya, **Potong aktif** menghidupkan lagi kotak yang sama. Nilai apakah cara memilihnya cukup mudah.
35. **Ukuran titik per awan.** Impor dua `.las`. Di panel, tiap awan punya slider **ukuran titik** sendiri: menggeser satu tidak mengubah yang lain. Simpan, buka lagi: ukurannya tetap.
36. **Geser awan.** Tekan **J**, klik satu titik pada awan, gerakkan: awan mengikuti kursor. Arahkan ke sudut kotak, tepi, atap, sumbu, atau origin: penanda muncul, klik: titik tadi tepat di sana. Panah mengunci sumbu, dan jarak bisa diketik. Esc membatalkan, **Cmd+Z** mengembalikan. Panel menulis jarak geser dari koordinat LAS, dan **Kembalikan posisi** memulangkannya. Tombol **Geser** di panel mengizinkan titik acuan di mana saja, misalnya sudut model. Nilai: apakah tool terpisah dari **M** terasa wajar.

37. **Impor footprint bangunan.** Bila punya GeoJSON atau Shapefile berisi poligon bangunan (Shapefile perlu `.dbf` dan `.prj` di sebelahnya), tekan **Baru** lalu **Berkas > Impor footprint bangunan**, pilih berkasnya. Jendela menulis nama berkas, jumlah poligon yang bisa diimpor dan yang dilewati, serta CRS berkas. Bila berkas tidak menyebut CRS (Shapefile tanpa `.prj`), tombol **OK** mati sampai kode EPSG dipilih. Kolom tinggi sudah terisi bila ada kolom bernama `height` atau `tinggi`; coba juga **tinggi tetap** dengan angka `2,5`. Tekan **OK**: jendela **Sistem koordinat proyek** terbuka dengan zona UTM dari lokasi data. Tekan **OK** lagi: bangunan muncul sebagai balok dari tanah, dan status bar menulis jumlah yang ditambahkan, yang dilewati, serta sebabnya. Cmd+Z menghapus semua sekaligus. Tekan **Spasi** dan klik satu bangunan: panel **Info entitas** menulis atributnya (`class`, `height_m`, `id`, dan `attr.` untuk tiap kolom berkas). Pilih dua bangunan: panel hilang. Bandingkan letak bangunan dengan peta atau QGIS. Coba juga mengimpor ke proyek yang sudah ada gambar tanpa CRS: harus ditolak dengan pesan. Periksa apakah bangunan berlubang (halaman dalam) tampil benar.

38. **Ekspor CityJSON.** Setelah langkah 37 (atau dengan proyek yang punya CRS dan beberapa bangunan), **Berkas > Ekspor**, pilih jenis `CityJSON (.city.json)`, simpan. Status bar menyebut berkas tadi (dan, bila ada, berapa solid yang dilewati). Buka berkasnya di penampil CityJSON, misalnya ninja.cityjson.org (seret berkas ke halamannya): bangunan harus muncul di tempat yang sama dengan di WangunGIS, dengan atributnya (nama, `measuredHeight`) saat diklik, dan atap, dinding, serta lantai terwarnai berbeda. Halaman dalam harus tetap berlubang. Tanpa CRS proyek, berkas tetap terbuka, hanya tanpa sistem koordinat.

39. **Berkas pendamping georeferensi.** Dengan proyek ber-CRS (langkah 37), **Berkas > Ekspor** ke `kota.obj`. Di folder yang sama harus muncul `kota.prj` (teks WKT, bisa dibuka di editor teks atau QGIS) dan `kota.obj.origin.json` (EPSG, origin dalam meter, `unit`, `up`, dan rumus `world`). Ekspor lagi ke `kota.glb`: muncul `kota.glb.origin.json` dengan `up` = `y`, dan `kota.obj.origin.json` tidak tertimpa. Ekspor ke `kota.stl`: `kota.stl.origin.json` dengan `unit` = `mm`. Pastikan tidak ada pilihan `.gltf` di jendela Ekspor. Ekspor ke `kota.city.json`: tidak ada pendamping baru. Pada proyek tanpa CRS, ekspor OBJ tidak menulis pendamping. Terakhir, gambar satu bangunan di dua tile berbeda (lebih dari 1 km) lalu ekspor ke `.stl` dan `.glb`: keduanya sekarang berhasil, dan di penampil kedua bangunan terpisah jarak yang benar.

40. **Impor DXF.** Siapkan gambar DXF berisi beberapa bangunan sebagai polyline tertutup (dari AutoCAD, QGIS, atau LibreCAD), beberapa garis atau teks, dan satu lingkaran. **Berkas > Impor footprint bangunan**, pilih `.dxf` (ada di daftar jenis berkas). Jendela menulis jumlah poligon yang bisa diimpor dan yang dilewati (garis, teks, blok), meminta EPSG karena DXF tidak punya CRS, dan menampilkan **Satuan gambar** yang sudah terisi dari berkas; bila berkas tidak menyebut satuan, terpilih m dan ada catatan. Ubah satuan ke mm pada gambar yang digambar dalam milimeter: bangunan harus mengecil seribu kali. Kolom **Tinggi** menawarkan `layer`. Tekan **OK** dan pilih CRS: balok muncul dari tanah. Periksa bahwa bentuk, ukuran, dan lengkungan (busur pada polyline) sesuai dengan gambar aslinya, dan catat bila ada bangunan yang hilang atau terbalik.

41. **Impor DEM.** Siapkan satu DEM GeoTIFF satu band (dari QGIS, atau unduhan DEMNAS/SRTM yang sudah diproyeksikan) beserta footprint bangunan di daerah yang sama. Di proyek baru, **Berkas > Impor DEM (GeoTIFF)**, pilih `.tif`. Jendela harus menulis nama berkas, ukuran piksel, CRS berkas, **Langkah grid** yang sudah terisi, perkiraan jumlah segitiga (tidak lebih dari 500.000), dan jarak antartitik. Ketik langkah `0` atau `abc`: **OK** mati dengan alasan. Pada DEM besar, ketik langkah 1: bila perkiraannya melewati batas, **OK** mati. Tekan **OK**, terima CRS yang disarankan: permukaan medan muncul dan kamera memuatnya, status bar menulis jumlah segitiga. Klik permukaannya dengan Pilih: Info entitas menulis `class` = `Terrain`. Impor footprint yang sama (langkah 40 atau GeoJSON): bangunan mulai dari z = 0, jadi bangunan di lereng akan tenggelam atau melayang, itu memang belum ditangani; catat saja. Tekan **Cmd/Ctrl+Z**: seluruh medan hilang dalam satu langkah, redo mengembalikannya. Terakhir coba berkas `.tif` biasa (foto, bukan DEM): muncul pesan merah dengan nama berkas dan alasan, tanpa jendela.

42. **Menu bar.** Di macOS menu muncul di bar paling atas layar (Windows: di bawah judul jendela; Linux: di dalam jendela): **WangunGIS** (macOS), **Berkas**, **Edit**, **Tampilan**, **Alat**, **Bantuan**. Buka tiap menu: **Alat** menulis hurufnya (mis. "Garis (L)"), **Tampilan** berisi Zoom extents dan enam sudut pandang, dan **Berkas** punya shortcut (Cmd/Ctrl+N, O, S, Shift+S). Gambar satu kotak: **Edit > Undo** menjadi aktif, **Hapus pilihan** aktif saat ada yang terpilih. Pilih Garis dari menu **Alat**: tool berganti dan tombol toolbar ikut tersorot. Tekan **Cmd/Ctrl+Z** dan **Cmd/Ctrl+Shift+Z**: sama dengan menu Edit, hanya satu langkah per tekanan. Pilih **Bahasa / Language** dan ganti ke English: semua judul menu berganti bahasa dan bahasa terpilih bertanda. Buka **Tentang WangunGIS**: nama, versi, dan lisensi tampil. Periksa juga **Keluar**: bila ada perubahan belum disimpan, aplikasi bertanya dulu.

43. **Cmd/Ctrl+Z di kotak teks.** Dengan model yang sudah punya gambar, ketik nama di kotak **Tag baru** di panel kanan (atau di kotak pencarian jendela CRS), lalu tekan **Cmd/Ctrl+Z**: teks di kotak itu yang dibatalkan, bukan gambar. Coba **Cmd/Ctrl+C** dan **Cmd/Ctrl+V** untuk menyalin dan menempel teks, dan **Cmd/Ctrl+A** untuk memilih semua teks. Klik viewport lalu tekan **Cmd/Ctrl+Z**: sekarang gambar yang dibatalkan.

44. **Judul jendela.** Judul jendela menulis "Proyek baru — WangunGIS". Gambar sesuatu: muncul titik ("Proyek baru • — WangunGIS"). Simpan sebagai `kota.hew`: judul menjadi "kota.hew — WangunGIS". Ubah lagi: titik muncul kembali.

45. **Menu dan jendela berkas.** Di macOS, **Berkas > Simpan sebagai**: di kolom nama file ketik teks, lalu coba **Cmd+A**, **Cmd+C**, **Cmd+V**, **Cmd+Z**. Tombol harus bekerja di kolom itu, dan sesudah jendela ditutup tidak ada aksi menu yang berjalan pada proyek (tidak ada gambar yang dibatalkan, tidak ada proyek baru).

46. **Akun: layar kunci.** Hanya untuk build resmi yang memuat pengaturan akun (build tanpa itu langsung ke langkah 47: **Bantuan > Akun** menulis "Layanan akun tidak dikonfigurasi untuk build ini", dan tidak ada login). Hapus `~/.wangungis/licence`, lalu buka aplikasi: jendela **Masuk ke WangunGIS** menutupi viewport. Klik di viewport dan tekan **R**: tidak ada yang tergambar. Kotak persetujuan kosong, dan tombol **Masuk dengan Google** serta **Masuk dengan GitHub** mati. Klik **Baca pemberitahuan privasi**: peramban membuka halaman privasi.
47. **Akun: persetujuan dan masuk.** Centang persetujuan: kedua tombol menyala. Klik **Masuk dengan GitHub**: peramban terbuka dan aplikasi menulis "Menunggu browser…". Klik **Batal**, lalu masuk lagi dan selesaikan di peramban: layar kunci hilang dan viewport bisa dipakai. Coba juga menolak akses di peramban: muncul pesan "Akses ditolak…". Matikan internet lalu coba masuk: muncul pesan tidak bisa terhubung ke server akun.
48. **Akun: Bantuan > Akun.** Jendela menulis email, paket, dan tanggal berlaku luring (kira-kira 7 hari dari sekarang), serta daftar perangkat dengan "(perangkat ini)". Masuk dari komputer kedua: di komputer pertama klik **Keluarkan perangkat ini** pada komputer kedua; komputer kedua terkunci dengan pesan bahwa akun dipakai di perangkat lain (setelah refresh berikutnya, atau saat dibuka lagi).
49. **Akun: ekspor data.** **Ekspor data saya**, pilih tujuan: berkas JSON berisi email, perangkat, dan waktu tersimpan, dan status bar menulis lokasinya.
50. **Akun: simpan saat terkunci.** Gambar satu kotak, lalu hapus `~/.wangungis/licence` dan tunggu atau buka ulang agar terkunci (atau mundurkan jam sistem lebih dari 5 menit). Di layar kunci klik **Simpan** lalu **Ekspor**: jendela berkas terbuka dan berkasnya tertulis. Dari menu native **Berkas > Simpan** juga harus bekerja. Menu lain (Baru, Buka, tool) tidak bekerja.
51. **Akun: peringatan.** Tanpa server uji, sisa lisensi kurang dari 2 hari tidak bisa dibuat dengan tangan. Peringatan "Masuk luring berakhir dalam N hari — hubungkan ke internet" di status bar diperiksa oleh test `smoke`; lewati langkah ini.
52. **Akun: hapus dan keluar.** **Keluar**: layar kunci muncul lagi. Masuk lagi, buka **Bantuan > Akun > Hapus akun**: tombol **Hapus akun saya** mati sampai email diketik persis. Ketik, tekan: akun terhapus di server, layar kunci muncul, dan `~/.wangungis/licence` hilang. Masuk dengan akun yang sama membuat akun baru yang kosong.
53. **Atap pada bangunan L.** Dengan **L** gambar bentuk L: titik (0,0), (12,0), (12,5), (5,5), (5,12), (0,12) meter, lalu **P** dan tarik ke atas 4 m. Tekan **Atap**, ketik `h` lalu klik sisi atas, ketik `3` lalu Enter: atap perisai mengikuti bentuk L, enam sisi miring dengan titik tertinggi 3 m di atas dinding. Cmd+Z mengembalikan balok L. Ulangi dengan `g`: dua ujung lengan L menjadi dinding pelana tegak dan bubungan mencapai ujungnya. Coba juga `s` (satu bidang naik dari sisi terpanjang) dan `f`. Bangunan dengan halaman dalam (persegi dengan lubang yang di-Push/Pull) juga bisa diberi atap; halamannya tetap berlubang. Simpan, buka lagi, ekspor CityJSON: atap tertulis `RoofSurface`. Sisi yang lebih pendek dari 1 cm atau solid yang sudah beratap ditolak dengan pesan di status bar.

54. **Periksa model.** Gambar dua kotak, lalu **Berkas > Periksa model**: jendela menulis "0 dari 2 solid bermasalah." dan catatan bahwa ini pemeriksaan cepat yang tidak memeriksa persilangan diri cangkang (306). Biarkan jendela terbuka, hapus satu kotak: angkanya berubah sendiri. Beri atap pada satu bangunan dan periksa lagi: tetap tanpa masalah. Jika punya solid bermasalah (misalnya hasil impor, atau solid yang menyempit di bawah 1 mm), barisnya menulis id, kode dan penjelasan (mis. `101`), serta "tidak diekspor"; tombol **Pilih** memilih solid itu di model. Bandingkan dengan ekspor CityJSON lalu jalankan `val3dity` bila terpasang: kodenya harus sama.

55. **Boolean.** Gambar dua kotak yang saling menumpuk: kotak A 10 x 10 x 5 m, kotak B 8 x 6 x 5 m yang menimpa sebagian A. Tekan **Boolean** di bilah alat: bilah status menulis "gabung". Klik A, lalu B: keduanya menjadi satu solid (Periksa model: 1 solid, 0 bermasalah). Cmd+Z mengembalikan kedua kotak. Ulangi dengan `s` (kurangi): klik A lalu B, hasilnya A dengan takik di tempat B; Cmd+Z, lalu klik B lalu A: hasilnya B dengan takik, jadi urutan klik menentukan. Ulangi dengan `i` (irisan): hanya bagian yang tumpang tindih tersisa. Coba juga: klik kotak yang sama dua kali (tidak terjadi apa-apa), Esc sekali (pilihan pertama hilang), dua kotak yang tidak bersentuhan dengan `i` (pesan "hasilnya kosong"), kotak kecil di dalam kotak besar tanpa menyentuh dindingnya dengan `s` (pesan "berongga di dalam"), dan kotak di dalam grup (pesan agar grup dipecah dulu). Setiap penolakan tidak mengubah model. Beri nama dan atribut pada A di Info entitas lebih dulu: hasil membawa nama dan atributnya, `height_m` ikut tinggi hasil, dan `roof` hilang bila A sudah beratap.

56. **Ekspor CityGML.** Dengan proyek ber-CRS dan beberapa bangunan (satu beratap, hasil langkah 53), **Berkas > Ekspor**, pilih jenis `CityGML 2.0 (.gml)`, simpan sebagai `kota.gml`. Status bar menyebut berkas tertulis. Buka di editor teks: baris pertama `<?xml ...?>`, lalu `core:CityModel` dengan `srsName` berisi `EPSG::` dan kode CRS proyek. Bangunan beratap punya `bldg:roofType` dan bagian `bldg:boundedBy` (lantai, atap, dinding). Bila ada, buka juga di QGIS (lapisan vektor) atau FZK Viewer: bangunan muncul di tempat yang sama dengan berkas CityJSON dari proyek yang sama.

57. **Ekspor 3D Tiles.** Dengan proyek ber-CRS (mis. UTM 49S) dan beberapa bangunan, **Berkas > Ekspor 3D Tiles 1.1 (folder)**, pilih folder kosong. Folder berisi `tileset.json` dan `tiles/*.glb`; folder yang tidak kosong ditolak dengan pesan. Bila CesiumJS atau viewer 3D Tiles lain tersedia, muat `tileset.json` (lewat server lokal): bangunan harus berada di lokasi yang benar di bumi, tegak, dan tidak terbalik. Catatan: tinggi dianggap tinggi elipsoid WGS84 (tanpa geoid), jadi bila Z proyek adalah elevasi di atas permukaan laut, bangunan bisa melayang atau terbenam beberapa puluh meter; itu bukan galat ekspor.

58. **Atap mansard.** Gambar kotak 10 x 6 x 4 m. Tekan **Atap**, ketik `m` (bilah status menulis "Mansard"), klik sisi atas, ketik `2` lalu Enter: dinding lalu lereng bawah yang curam, patah di 70 % tinggi atap dan masuk sekitar 0,9 m dari tepi, lalu atap perisai kecil di atasnya. Cmd+Z mengembalikan kotak. Ulangi pada kotak persegi (6 x 6): bagian atas menjadi piramida. Ketik `6` (lebih dari 1,2 kali sisi pendek): ditolak, "lebih curam dari 80°". Pada bangunan L: ditolak dengan pesan "perlu garis tepi persegi panjang". Ekspor CityJSON: `roofType` 1060.

59. **Atap dengan tritisan.** Gambar kotak 10 x 6 x 4 m. Tekan **Atap**, ketik `g`, klik sisi atas, ketik `2,5;0,5` lalu Enter (titik koma memisahkan tinggi bubungan dan tritisan; koma di sini hanya tanda desimal): atap menjorok 0,5 m melewati dinding di keempat sisi, dengan sisi bawah datar di tinggi dinding. Entity Info (bangunan dari footprint) menulis satu "langit-langit luar" di baris Permukaan. Cmd+Z mengembalikan kotak. Ketik `f` lalu ulangi dengan `0;0,5`: ditolak (atap datar tanpa tritisan). Ekspor CityJSON memuat `OuterCeilingSurface`.

## Pengaman data
Baru, Buka, dan menutup jendela menanyakan dulu bila ada perubahan belum disimpan. Autosave berjalan tiap 60 detik ke `~/.wangungis/autosave.bin` (Windows: `%USERPROFILE%\.wangungis\autosave.bin`). Setelah crash, aplikasi menawarkan pemulihan saat dibuka lagi.

## Yang diketahui belum ada
- Pratinjau Push/Pull berupa garis tepi, bukan solid.
- Menu bar Windows belum dijalankan di mesin pengembang: area gambar bisa terpotong setinggi menu sampai jendela diubah ukurannya. Jendela berkas di Windows dan Linux belum diuji manusia. Di Linux butuh xdg-desktop-portal atau zenity.
- Geser awan hanya translasi, belum putar.
- CityJSON dan CityGML: hanya LOD1 dan LOD2, tanpa sketsa. Atap, dinding, dan lantai ditentukan dari arah face, jadi atap miring tertulis dinding. Jendela Ekspor memakai CRS proyek; CRS tujuan lain baru lewat API.
- DEM: hanya GeoTIFF satu band, tinggi dipakai apa adanya (tanpa koreksi datum vertikal), bangunan belum diletakkan di atas medan, dan berkas dibaca di thread UI sehingga berkas sangat besar membuat jendela macet sebentar.
- Footprint bangunan: hanya poligon GeoJSON, Shapefile, dan DXF (DXF: polyline tertutup dan lingkaran di model space; blok `INSERT`, hatch, dan garis terbuka dilewati; lubang harus berupa bentuk terpisah). Balok selalu mulai dari z = 0, dan nilai Z di berkas diabaikan. Poligon yang cincinnya bersentuhan atau terlalu kecil dilewati. CRS proyek tidak bisa ditetapkan setelah ada pekerjaan, jadi proyek yang sudah berisi gambar tanpa CRS menolak impor. Info entitas hanya membaca.
- Point cloud: hanya `.las`, belum `.laz`. Tanpa reproyeksi, jadi EPSG berbeda ditolak. Warna dari RGB berkas, atau dari ketinggian bila tidak ada; belum ada warna atau saring per kelas. Kotak potong sejajar sumbu, belum bisa diputar. Solid menutupi titik di dalamnya. Cache di `~/.wangungis/cache/` memakai ±35% ukuran LAS dan belum dibersihkan otomatis.
- Bahasa UI: selain Indonesia dan Inggris, 14 bahasa masih draf terjemahan mesin (bertanda `*` di menu Bahasa). Arab tampil dengan huruf tersambung, tetapi tata letak tetap kiri-ke-kanan dan kalimat yang mencampur angka atau huruf Latin bisa tertukar urutannya. Dokumen pengguna hanya dalam bahasa Indonesia.
- Selama komponen dibuka, salinan lainnya hilang dari layar sampai ditutup.
- Tidak bisa menggambar pada bidang yang berisi gambar di sisi lain batas grup. Misalnya, garis bebas di dalam grup yang menempel di tanah menghalangi garis baru di tanah di luar grup. Aplikasi menolak dengan pesan.
- Cat hanya warna solid, tanpa tekstur dan transparansi. Tag belum punya warna. Tinggal satu presisi per satuan, dan ft hanya desimal.
- Pada proyek banyak tile, saat grup dibuka, tile lain tidak memudar.
- Status bar menulis "Grup" untuk grup yang sedang dibuka, walau grup itu punya nama.
