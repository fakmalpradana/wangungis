# Spec v0.4 bagian 2 — jendela dan pintu

Status: **disetujui pemilik** (2026-12-22), keenam keputusan sesuai usulan. Belum ada kode. Rencana kerja: [`v04-openings-plan.md`](v04-openings-plan.md). Matrix #76; template fasad (#77), balkon (#78), library komponen (#79), dan multi-LOD (#80) mendapat spec sendiri.

## Tujuan
Pengguna menaruh jendela atau pintu pada dinding dengan satu klik, ukurannya presisi, dan ekspor LOD3 menandainya sebagai `Window` atau `Door`.

1. Dinding benar-benar berlubang (ceruk), bukan gambar yang ditempel.
2. Ukuran, tinggi ambang, dan kedalaman bisa diketik.
3. Jendela bisa digeser, disalin, dan dihapus; dinding menutup kembali saat jendela dihapus.
4. Solid bangunan tetap satu dan tertutup, lolos val3dity.

**Di luar lingkup:** kusen dan daun yang bisa dibuka; bukaan pada atap miring dan dinding lengkung; bukaan yang memotong sudut bangunan; ruang dalam (interior); impor LOD3.

## Temuan (dicek pada kode, Hew rev `612c1c1`)

| Temuan | Akibat |
|---|---|
| Hew tidak punya komponen yang memotong permukaan tempat ia ditempel | pemotongan ditulis di `tools`, bukan disetel di kernel |
| Hew tidak menyimpan atribut per face (`EntityRef` tidak punya varian face) | label Window/Door per face perlu tempat lain |
| Hew menyimpan material per face, dan `move_part` membawanya ke semua potongan lipatan | material bisa menjadi pembawa label |
| `Scene::paint` mencocokkan material hanya menurut warna, bukan nama | warna yang sama dengan label akan memakai material label; ini harus diubah bila label memakai material |
| `Scene::boolean` menolak bila grup atau komponen terbuka | jendela di dalam grup terbuka butuh jalur lain |
| `replace_solid` (dibuat untuk Move bagian solid) bekerja di dalam grup terbuka, satu langkah undo, dan membawa cat, nama, tag, dan atribut | dipakai lagi untuk bukaan |
| Jenis permukaan ditentukan dari normal (`lod::classify`): tanpa label, ambang jendela terbaca `Roof` dan sisi atas ceruk terbaca `Ground` | sisi ceruk juga perlu label |
| Face Hew bisa punya lubang, jadi dinding dengan beberapa jendela tetap satu face | jarak dan tengah dinding dihitung pada satu face |
| Hanya solid dengan `wangungis.class` = `Building` yang diekspor sebagai bangunan bersemantik; atribut itu datang dari impor footprint, dan belum bisa diisi di aplikasi | kotak yang digambar tangan akan kehilangan label jendelanya, jadi aturan ekspor ikut diubah |
| Alat Atap hanya menerima prisma dengan satu face atas dan satu face bawah (`prism_of`) | bangunan yang sudah punya bukaan ditolak alat Atap; atap dibuat dulu, baru bukaan |
| Ekspor CityJSON dan CityGML baru mengenal Ground, OuterCeiling, Roof, dan Wall, sampai LOD2 | perlu dua jenis permukaan baru dan LOD3 |

## Bentuk
Bangunan di WangunGIS adalah massa padat tanpa ruang dalam. Jadi jendela adalah **ceruk persegi** pada dinding, dengan face belakang berlabel `Window` atau `Door` dan sisi ceruk berlabel `Wall`.

Bentuk ditentukan oleh ambang, bukan oleh tool:
- **Ambang di atas 0:** empat sisi, dan dinding mendapat satu lubang.
- **Ambang tepat 0** (bawaan pintu): tiga sisi. Tepi bawah dinding terputus, dan face bawah bangunan ikut tercoak sedalam ceruk supaya solid tetap tertutup.

"Dinding" berarti satu face Hew yang datar dan tegak (`lod::WALL_MAX_Z`), dan tidak ditandai sebagai bagian permukaan lengkung. Dinding yang sudah dibelah garis dihitung sebagai dua dinding.

Ukuran awal (bisa diketik dan diingat selama aplikasi terbuka):

| | Lebar | Tinggi | Ambang | Kedalaman |
|---|---|---|---|---|
| Jendela | 1,2 m | 1,2 m | 0,9 m | 0,10 m |
| Pintu | 0,9 m | 2,1 m | 0 | 0,10 m |

Ukuran ini usulan, bukan standar yang dikutip.

## Perilaku
- **Dua tool**, Jendela dan Pintu, di kelompok Bangunan pada toolbar.
- Kursor di atas dinding tegak menampilkan garis bukaan pada ukuran sekarang. Tengah bukaan mengikuti kursor secara mendatar; tingginya mengikuti ambang, yang diukur dari titik terendah face dinding. Tengah dinding adalah tengah rentang mendatar face itu. Snap mendatar ke tengah dinding, ke sisi bukaan lain pada dinding yang sama, dan ke titik yang ada. Snap ke ambang bukaan lain berlaku saat bukaan digeser atau disalin.
- **Klik** membuat bukaan. Tool tetap aktif, jadi beberapa jendela dibuat beruntun.
- **Mengetik** `1,5;1,2` mengubah lebar dan tinggi; `1,5;1,2;0,9` juga ambang; `1,5;1,2;0,9;0,15` juga kedalaman. Berlaku untuk bukaan yang baru dibuat bila belum ada klik lain, selain itu untuk bukaan berikutnya. Yang diam adalah tengah dan ambangnya. Ukuran yang tidak muat ditolak dan bukaan tetap seperti semula.
- **Pilih** pada face belakang memilih bukaan itu: Delete menutup dinding kembali, Pindah menggesernya di dinding yang sama, C menyalinnya di dinding yang sama. Klik di tempat lain, termasuk sisi ceruk, memilih bangunan seperti sekarang.
- Bukaan dikenali bila face belakang berlabel, berbentuk persegi, dan semua sisinya tegak lurus serta berakhir di satu face dinding (untuk ambang 0, juga di satu face bawah). Bila dinding di sekitarnya sudah diubah sehingga syarat itu tidak terpenuhi, Delete dan Pindah ditolak dengan pesan.
- Move titik, garis, dan face tetap bekerja pada bangunan yang punya bukaan. Bila bentuknya tidak lagi ceruk persegi, face belakang tetap berlabel, tetapi tidak lagi bisa dipilih sebagai satu bukaan.
- Satu bukaan dibuat, digeser, atau dihapus = satu langkah undo. Ukuran yang diketik sesudah klik menggantikan langkah yang sama, jadi satu undo menghapus bukaan itu.

### Yang ditolak, tanpa mengubah apa pun
- Lebar, tinggi, atau kedalaman kurang dari 1 cm (`lod::MIN_SIDE_M`).
- Bukaan keluar dari tepi dinding, atau berjarak kurang dari 1 cm dari tepi dinding atau bukaan lain. Pengecualian: ambang tepat 0.
- Ceruk berjarak kurang dari 1 cm dari face lain mana pun pada solid: dinding seberang, dinding samping di dekat sudut, atap miring di atasnya, atau ceruk lain.
- Alat Atap pada bangunan yang sudah punya bukaan.
- Ambang 0 bila tepi bawah dinding di bawah bukaan tidak mendatar, terdiri dari beberapa tepi, atau tidak bertemu satu face bawah yang mendatar (misalnya dinding lantai atas yang berdiri di teras).
- Dinding miring atau lengkung, dan solid yang tidak tertutup.
- Di dalam komponen yang terbuka (batas Hew yang sama dengan Move bagian solid).

## Pendekatan

### Cara melubangi
| Pilihan | Untung | Rugi |
|---|---|---|
| **A. Bangun ulang solid lewat `replace_solid` (disarankan)** | jalur yang sudah diuji; bisa di grup terbuka; satu undo; bukan boolean umum, jadi hasilnya dapat dihitung persis | hanya ceruk persegi pada face datar |
| B. Boolean Hew dengan balok | bentuk bebas | ditolak saat grup terbuka; cat dan label face hasil perlu dicocokkan lagi |
| C. Gambar persegi di dinding lalu Push/Pull ke dalam | sudah bisa dilakukan pengguna hari ini | beberapa langkah undo; tool tetap harus mencari face hasilnya |

Pilihan A menambah satu fungsi murni di samping `deform`: masukan solid, face dinding, dan ukuran bukaan; keluaran `Mesh`. Fungsi ini internal, bukan API publik. Pemeriksaan bersilang dan tertutup memakai kode `deform` yang sama.

### Tempat label Window/Door
| Pilihan | Untung | Rugi |
|---|---|---|
| **A. Material per face dengan nama tetap, mis. `wangungis:window` (disarankan)** | ikut tersimpan, tersalin, dan bertahan saat face dilipat; tanpa ubahan format | mengecat ulang face itu menghapus label, kecuali tool Cat dibuat menjaga label; pencocokan material harus ikut nama |
| B. Atribut objek berisi posisi bukaan | tidak tergantung cat | posisi basi setiap kali objek dipindah, diputar, atau diskala lewat jalur mana pun |
| C. Atribut per face di Hew | paling bersih | butuh perubahan hulu dan pin baru |

Dengan A ada tiga nama: `wangungis:window`, `wangungis:door`, dan `wangungis:wall` (sisi ceruk). Tool Cat pada face berlabel membuat material dengan nama yang sama dan warna baru, sehingga jendela bisa diberi warna lain tanpa kehilangan arti. Hapus cat mengembalikan warna bawaan label. Palet Hew tidak mewajibkan nama unik; sudah diuji bahwa dua material bernama sama dengan warna berbeda tetap terpisah setelah simpan dan buka.

### Komponen
Matrix #76 menyebut "sebagai komponen". Usulan: bagian ini hanya mengerjakan **bukaan** pada dinding. Komponen kusen (instance yang ditempatkan di ceruk) dikerjakan bersama library komponen (#79), karena di Hew sebuah instance tidak bisa memotong dinding, sehingga keduanya tetap dua hal terpisah.

## Ekspor
- `lod::Surface` bertambah `Window` dan `Door`; keduanya hanya datang dari label. Face berlabel `wangungis:wall` selalu `Wall`; face lain tetap ditentukan dari normal.
- Solid dengan sedikitnya satu face `Window` atau `Door` diekspor sebagai LOD3, dan selalu sebagai `Building` walaupun tidak punya `wangungis.class`. Solid lain tetap seperti sekarang.
- Satu bukaan = satu permukaan `Window` atau `Door` sendiri, supaya jumlah jendela bisa dihitung dari berkas.
- CityJSON 2.0: permukaan `Window` dan `Door` menjadi anak `WallSurface` lewat `parent`/`children`.
- CityGML 2.0: `bldg:opening` di dalam `bldg:WallSurface`, dengan geometri di `lod3MultiSurface`. Face belakang ceruk hanya ditulis di bukaannya; `lod3Solid` menunjuk semua poligon, termasuk face itu. Urutan elemen menurut skema: `boundedBy` **sebelum** `lod3Solid`, kebalikan dari `lod2Solid`.
- Kedua bentuk sudah dicoba dengan berkas buatan tangan (kotak 4×3×3 m, satu jendela, satu pintu): CityJSON lolos `cjval` 0.10.0 dan `val3dity`, CityGML lolos `scripts/validate_citygml.py`. Teks standar OGC 12-019 tentang pengulangan geometri bukaan belum dibaca; skema tidak mengaturnya.
- 3D Tiles dan ekspor mesh tidak berubah; bukaan ikut sebagai geometri biasa.

## Keputusan pemilik (2026-12-22)
1. Bentuk ceruk pada massa padat, tanpa ruang dalam: **ya**.
2. Label lewat material bernama tetap, dan pencocokan di `Scene::paint` ikut nama: **ya**.
3. Bangunan dengan bukaan otomatis diekspor sebagai LOD3: **ya**.
4. Kusen ditunda ke #79: **ya**.
5. Ukuran awal di tabel di atas: **ya**.
6. API publik `Scene::add_opening`, `move_opening`, `remove_opening`, `opening_at`, dan `lod::Surface::{Window, Door}`: **ya**.

### Ditambahkan setelah persetujuan
Ditemukan saat menyusun rencana; disetujui bersama rencana kerja.
- Solid dengan bukaan selalu diekspor sebagai `Building`.
- API publik pendukung: tipe `OpeningKind`, `OpeningSpec`, `OpeningRef` di `tools`, serta `lod::Surface::{label, from_label}`.
- Atap dibuat sebelum bukaan. Alat Atap menolak bangunan yang sudah punya bukaan dengan pesan yang menyebut alasannya.

Tidak ada dependensi baru, toleransi baru, atau pin Hew baru yang diusulkan. Pemeriksaan di atas memakai `lod::MIN_SIDE_M` (1 cm), `lod::WALL_MAX_Z`, dan `IN_PLANE` di `tools` (1 µm).

## Kriteria selesai
- Kotak 10×8×6 m dengan 4 jendela dan 1 pintu: satu solid tertutup, volumenya berkurang tepat sebesar volume ceruk, ekspor CityJSON lolos `cjval` (skema) dan `val3dity` (geometri). CityGML lolos `scripts/validate_citygml.py` (skema, job Linux di CI).
- Hapus semua bukaan: jumlah face dan volume kembali seperti kotak awal.
- Property test: bukaan acak pada dinding acak menghasilkan solid tertutup yang lolos `io::val3d::check`, atau ditolak dengan byte proyek yang sama.
- Label bertahan setelah pindah, putar, salin, grup, simpan dan buka, serta undo.
- Tidak ada face ambang atau sisi ceruk yang diekspor sebagai `Roof` atau `Ground`.
- Metrik "rumah LOD2 oleh pemula" di [`produk.md`](produk.md) menyebut 1 pintu dan 4 jendela; tugas itu bisa dikerjakan tanpa Push/Pull manual.
- Gerbang AGENTS.md §9 hijau, dan setiap PR sudah direview Gemini Neon.
