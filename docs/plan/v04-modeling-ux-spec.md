# Spec v0.4 bagian 1 — toolbar, grouping, Move titik/garis/face

Status: **usulan, menunggu persetujuan pemilik** (2026-12-21). Rencana kerja: [`v04-modeling-ux-plan.md`](v04-modeling-ux-plan.md).

## Tujuan
Empat keluhan pemilik diselesaikan sebelum fitur LOD3, karena jendela, pintu, dan fasad bergantung pada seleksi, grup, dan edit titik/face.

1. Toolbar tetap bisa dijangkau di window kecil.
2. Toolbar bisa disusun pengguna per kategori, sampai 3 baris.
3. Mengelompokkan objek terasa mudah dan hasilnya terlihat.
4. Move bisa menggeser titik, garis, atau face, dan bagian yang melekat ikut menyesuaikan.

**Di luar lingkup:** jendela/pintu, fasad, multi-LOD (spec sendiri); grup lintas tile; menyusun tombol satu per satu; Rotate dan Scale pada bagian solid; mengubah atau mem-fork Hew.

## Temuan (dicek pada kode dan program uji, Hew rev `612c1c1`)

| Temuan | Bukti |
|---|---|
| Toolbar tidak turun baris karena `add_enabled_ui` membungkus tiap tombol dalam scope, sehingga `horizontal_wrapped` tidak bekerja | program uji egui 0.37, 36 tombol, lebar 800: 15 tombol di luar layar; tanpa scope: 0 |
| Shift+klik objek di tile lain menghapus seleksi lama tanpa pesan | `handle_select` di `tools/src/tool.rs` |
| Setelah Grup, seleksi dikosongkan, jadi tidak ada tanda berhasil | `on_picked` di `ui/src/main.rs` |
| Tidak ada seleksi kotak dan pintasan grup | `ui/src/main.rs`, `ui/src/menu.rs` |
| Menggrup gambar 2D di tanah membuat **semua gambar berikutnya di bidang itu ikut masuk grup** | program uji: sketch berisi 1 kotak menjadi 2 kotak, tetap milik grup |
| Solid dengan sudut yang digeser bisa dibangun ulang lewat `ingest`, tertutup dan sehat, bila face yang tidak datar dilipat dulu | program uji: kubus, satu sudut naik 1 m, 7 face, tertutup |
| Kernel **menerima** solid terbalik dan solid yang menembus dirinya sendiri sebagai sehat | program uji: kubus terbalik dan prisma bersilang, keduanya "sehat" |
| Bangun ulang di dalam grup yang terbuka berhasil dan tetap jadi anggota; di dalam komponen ditolak Hew | program uji: `ExplodeSessionScope` |

## 1. Toolbar

### Perilaku
- Tombol dibagi delapan kategori, urutan bawaan seperti di bawah, semuanya satu baris:

| Kategori (id) | Tombol |
|---|---|
| Pilih (`select`) | Pilih, Hapus, Cat |
| Gambar (`draw`) | Garis, Persegi, Lingkaran, Poligon, Busur, Ukur, Hapus panduan |
| Ubah (`modify`) | Push/Pull, Offset, Follow Me, Pindah, Putar, Skala |
| Bangunan (`building`) | Atap, Boolean |
| Point cloud (`cloud`) | Potong area, Geser awan |
| Riwayat (`history`) | Undo, Redo |
| Grup (`group`) | Grup, Komponen, Pecah, Edit isi, Keluar (hanya saat grup terbuka) |
| Tampilan (`view`) | Zoom extents, Atas, Depan, Belakang, Kiri, Kanan, Iso |

- Baris yang lebih lebar dari window bisa digeser kiri/kanan dengan roda mouse, trackpad, atau scrollbar. Scrollbar hanya muncul bila baris tidak muat.
- Tiap kategori punya pegangan di kirinya. Menyeret pegangan memindahkan kategori ke posisi lain, juga ke baris lain. Selama menyeret, garis penanda menunjukkan tempat jatuhnya, dan muncul area "baris baru" bila baris masih kurang dari 3.
- Klik kanan pegangan: pindah ke baris 1, 2, atau 3, dan Reset toolbar. Jadi drag bukan satu-satunya cara.
- **Tampilan > Reset toolbar** mengembalikan susunan bawaan.
- Baris kosong hilang sendiri. Susunan langsung disimpan di `~/.wangungis/toolbar` per pengguna.

### Format berkas
Teks; satu baris per baris toolbar, id kategori dipisah spasi. Id tak dikenal dan duplikat dibuang; kategori yang tidak disebut ditambahkan di ujung baris terakhir; baris keempat dan seterusnya digabung ke baris ketiga. Berkas hilang atau rusak berarti susunan bawaan. Jadi tidak ada berkas yang bisa menghilangkan tombol.

## 2. Grouping

### Perilaku
- **Seleksi kotak** (tool Pilih): seret di viewport. Kiri ke kanan mengambil objek yang seluruhnya di dalam kotak; kanan ke kiri mengambil juga yang tersentuh. Shift menambah ke seleksi. Alt+seret tetap orbit.
- Kotak hanya mengambil node dalam lingkup yang sedang terbuka dan yang terlihat. Bila kotak mengenai lebih dari satu tile, yang diambil adalah tile dengan objek terbanyak (seri: kunci tile terkecil; dengan Shift: tile seleksi lama), dan status bar menyebutkan bahwa sisanya tidak ikut.
- **Shift+klik objek di tile lain** tidak lagi menghapus seleksi. Seleksi tetap, dan muncul pesan.
- **Pintasan:** Cmd/Ctrl+G = Grup, Cmd/Ctrl+Shift+G = Pecah. Keduanya dan Komponen juga ada di menu Edit.
- Setelah Grup atau Komponen, hasilnya langsung terpilih dan tersorot, jadi bisa langsung dipindah atau diberi nama.
- Bila yang dipilih gambar 2D, pesannya menyebut sebabnya: gambar harus dijadikan solid dulu dengan Push/Pull.

### Perubahan dari usulan sebelumnya
Usulan awal menyebut gambar 2D bisa digrup. Itu **ditunda**: di Hew, grup memiliki seluruh gambar pada satu bidang, sehingga menggrup satu denah di tanah akan menarik semua gambar berikutnya di tanah ke grup itu, atau memblokir gambar baru. Perbaikannya butuh perubahan kernel. Issue GitHub #45 mencatat batas yang sama.

## 3. Move titik, garis, dan face

### Yang digeser
| Keadaan | Yang bergerak |
|---|---|
| Ada objek terpilih lewat Pilih, lalu Move, klik di mana pun | semua objek terpilih, utuh |
| Tanpa seleksi, klik sudut solid | titik itu |
| Tanpa seleksi, klik tepi atau titik tengah tepi | garis itu |
| Tanpa seleksi, klik permukaan | face itu |
| Klik grup atau komponen yang tertutup | seluruh grup atau komponen, seperti sekarang |
| Grup dibuka lewat Edit isi | titik, garis, face milik isinya |
| Mode salin (C) aktif, sebelum atau sesudah benda diangkat | seluruh objek, seperti sekarang |
| Gambar 2D: klik sudut, garis, atau region | bagian itu, tetap di bidang gambarnya |
| Permukaan terbuka (mis. terrain) | seluruh objek, seperti sekarang |

**Ini mengubah kebiasaan lama:** klik face dengan Move tanpa seleksi dulu memindah seluruh solid, sekarang memindah face itu. Untuk memindah seluruh solid: pilih dulu (Spasi, klik), lalu M. Status bar menyebut apa yang akan bergerak.

### Hasil
- Jarak ketikan, kunci sumbu, dan snap bekerja sama seperti Move sekarang. Snap ke solid yang sama boleh, kecuali ke bagian yang sedang digeser.
- Pratinjau menampilkan garis yang bergerak dan garis yang melekat, mengikuti kursor.
- Sisi yang menempel ikut. Face yang tetap datar tetap satu face. Face yang jadi tidak datar dilipat: segitiga hanya di sekitar titik yang bergerak, sisa yang datar tetap satu face. Garis lipatan tidak digabung kembali bila titik dikembalikan; undo mengembalikannya.
- Satu geseran = satu undo. Undo mengembalikan byte proyek persis.
- Cat per face, cat objek, nama, tag, dan atribut `wangungis.*` dipertahankan. Pengecualian: `wangungis.roof` dihapus, karena bentuknya bukan lagi template atap itu. `lod` dan `roof_overhang` tetap, karena klasifikasi permukaan memakainya.
- Tepi lunak dan data lengkungan dibawa selama masih cocok; Hew membuang yang tidak cocok.

### Yang ditolak, tanpa mengubah apa pun
- Hasil menembus dirinya sendiri atau terbalik.
- Titik yang digeser berada kurang dari 1 mm dari titik lain solid itu (penggabungan titik belum didukung).
- Hasil keluar dari batas tile atau proyek.
- Isi komponen yang sedang dibuka (batas Hew). Pesannya menyarankan memakai grup.
- Gambar 2D digeser sehingga garisnya menjadi titik.

### Pemeriksaan solid
Karena kernel tidak menolak solid yang bersilang, pemeriksaan ditulis di `tools/src/deform.rs`: koordinat dibulatkan ke grid 1 µm, lalu predikat orientasi 3D dihitung **eksak dengan `i128`** (rentang ±1.500 m muat). Hanya segitiga face yang berubah diuji terhadap semua segitiga lain. Tidak ada epsilon baru: datar memakai `IN_PLANE` (1e-6 m) yang ada, jarak minimum memakai `kernel::tol::IMPORT_PLANE_DIST` (1 mm).

## Pendekatan

| Pilihan | Untung | Rugi |
|---|---|---|
| **A. Bangun ulang solid di `tools` lewat `ingest` (dipilih)** | pola yang sama dengan tool Atap; tanpa fork; satu undo | id objek berubah; komponen terbuka belum bisa |
| B. Tambah operasi di fork Hew | id tetap; komponen bisa | fork harus dirawat; hulu 307 commit di depan pin |
| C. Tunggu Hew | tanpa kerja | permintaannya terbuka sejak 2026-10-31 tanpa rencana |

Toolbar: susunan sendiri di atas `dnd_*` dan `ScrollArea` egui, tanpa dependensi baru.

## Yang disetujui bersama spec ini (AGENTS.md §14)
- **API publik `tools` bertambah:** `PartRef`, `part_at`, `part_lines`, `move_part`, `transform_nodes`, `nodes_in`, `Tool::pick_box`. `Scene::group` dan `make_component` mengembalikan `NodeId` hasilnya.
- **`tools` memakai crate `tessellate` Hew** yang sudah dipin dan sudah dipakai `io`. Tidak ada paket baru di `Cargo.lock`.
- **Test Move lama yang mengeklik face untuk memindah seluruh solid** diubah menjadi memilih dulu. Tidak ada test yang dihapus, dan assert hasilnya tetap.
- Toleransi geometri, format berkas proyek, dan pin Hew **tidak** berubah.

## Kriteria selesai
- Pada lebar 500 px semua tombol bisa dijangkau dengan menggeser, dan susunan bertahan setelah aplikasi ditutup.
- Dua kotak: seret kotak, Cmd/Ctrl+G, M, klik, klik: keduanya pindah sebagai satu grup.
- Kubus dengan garis tengah di atasnya: geser garis itu naik 1 m, hasilnya rumah pelana, tertutup, lolos `val3dity`.
- Property test: geseran acak pada titik, garis, dan face menghasilkan solid tertutup yang lolos `io::val3d::check`, atau ditolak dengan byte proyek yang sama.
- Gerbang AGENTS.md §9 hijau, dan setiap PR sudah direview Gemini Neon.
