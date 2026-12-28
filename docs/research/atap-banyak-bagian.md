# Percobaan atap banyak bagian

Tanggal: 2026-12-27 dan 2026-12-28. Percobaan kecil untuk tahap 3 v0.5 (`docs/plan/v05-rencana.md`). Branch percobaan `spike/roof-parts` tidak di-merge; hanya tulisan ini yang disimpan. Mesin: Apple M4, macOS, mode rilis.

## Kesimpulan

**Target 30% terlampaui jauh.** Pada data Bontang yang sama, atap kurang pas turun dari 54,1% menjadi 1,9%, dengan solid nyata yang semuanya lolos val3dity. Penyebab utamanya ternyata bukan hanya jumlah bagian atap: cara lama memaksa bentuk atap mengikuti garis tapak.

## Mengapa cara lama kurang pas

- Datanya bersih. Bila tiap titik dibandingkan dengan bidang dari 16 titik di sekitarnya, hanya 1 dari 1.805 bangunan yang jarak mediannya di atas 0,25 m. Jadi kesalahannya ada pada bentuk atap, bukan pada titik.
- Cara lama memakai satu tinggi tepi, kemiringan yang sama di semua sisi, dan bubungan yang letaknya ditentukan garis tapak. Atap asli sering punya bubungan yang tidak di tengah, dan tapaknya sering miring atau punya sudut kecil.
- Dengan **satu** bagian saja, tetapi letak bubungan dan kemiringan tiap sisi bebas, kurang pas sudah turun menjadi 9,8% (angka pencocokan, belum solid).

## Cara baru

1. Titik diringkas menjadi satu titik per sel (0,5 m; lebih besar pada bangunan di atas 300 m²).
2. Arah utama diambil dari sisi tapak. Semua potongan dan bubungan sejajar atau tegak lurus arah itu.
3. Tiap bagian memakai salah satu dari empat bentuk: datar, miring satu arah, pelana, atau limas. Tingginya adalah nilai terendah dari 1, 2, atau 4 bidang.
4. Bagian dibelah oleh satu garis lurus bila belahan itu mengurangi kesalahan lebih dari denda tetap. Diulang untuk tiap belahan. Garis yang jatuh dekat sudut tapak ditempelkan ke sudut itu.
5. Semua bagian disusun menjadi **satu solid tertutup**: garis tapak tidak digeser, dan dinding tegak dibuat di setiap beda tinggi antara dua bagian.

## Hasil

"Kurang pas" sama dengan uji v0.4: jarak median titik ke atap di atas 0,25 m. Median mudah terlihat baik walau seperempat atapnya salah, jadi persentil 90 (P90) juga dihitung.

| | Bontang, cara lama | Bontang, cara baru | ptv3, cara lama | ptv3, cara baru |
|---|---|---|---|---|
| Bangunan | 1.805 | 1.805 | 1.880 | 1.880 |
| **Kurang pas** | **54,1%** | **1,9%** | **39,4%** | **8,0%** |
| P90 di atas 1 m | 46,5% | 6,0% | 49,4% | 29,8% |
| Kembali ke cara lama | | 28 | | 71 |
| Dari pas menjadi kurang pas | | 0 | | 12 |
| Waktu alat, semua bangunan | 1,8 s | 11,9 s | 1,5 s | 18,1 s |

Cara lama adalah alat v0.4 tanpa koreksi agen (976 bangunan; laporan v0.4 mencatat 975 setelah koreksi). Waktu memakai 9 proses, kecuali cara lama Bontang yang memakai 8.

| Pemeriksaan solid cara baru | Hasil |
|---|---|
| val3dity, Bontang LOD 0 sampai 2 | 5.415 dari 5.415 valid |
| val3dity, ptv3 LOD 1 dan 2 | 3.760 dari 3.760 valid |
| Selisih luas lantai dasar dengan tapak, terbesar | 0,0034 m² (di bawah batas v0.4 yang terukur, 0,015 m²) |

Menurut jumlah sudut tapak, kurang pas di Bontang menjadi 1%, 2%, 2%, dan 4% (4; 5 sampai 8; 9 sampai 15; 16 atau lebih). Sebelumnya 18%, 51%, 70%, dan 74%.

### Besar denda

Denda dihitung per belahan, dalam satuan jumlah sel dikali meter. Angka di bawah adalah angka pencocokan, sebelum menjadi solid.

| Denda | Kurang pas | P90 di atas 1 m | Bagian per bangunan | Lebih dari 6 bagian |
|---|---|---|---|---|
| 5 | 0,0% | 2,1% | 3,1 | 120 bangunan |
| 10 | 0,2% | 2,7% | 2,5 | 54 |
| **20** | **0,3%** | **4,3%** | **1,9** | **19** |
| 40 | 1,3% | 9,0% | 1,5 | 5 |
| 80 | 3,5% | 14,5% | 1,2 | 1 |

Dipilih 20: hampir separuh bangunan tetap satu bagian, dan denda yang lebih kecil menambah bagian jauh lebih banyak daripada ketepatannya.

## Jendela dan pintu pada atap baru

Jendela LOD 3 turun dari 21.433 menjadi 18.109 (15%), pintu dari 1.759 menjadi 1.704. Penyebabnya diperiksa satu per satu:

| Dugaan | Hasil |
|---|---|
| Batas 60 jendela per bangunan | Bukan. Tanpa batas: 21.863 dan 18.337 |
| Tinggi lantai dihitung dari tepi atap terendah seluruh bangunan | Bukan untuk jendela. Dengan median tinggi dinding: 17.837 jendela, tetapi 1.718 pintu |
| Tinggi dinding lama salah | **Ya, sebagian.** Luas dinding terbuka turun 5,5%. Contoh: bangunan yang dulu 11,4 m di semua sisi ternyata punya sayap setinggi 4,3 m |
| Gaya bangunan berubah karena tepi atap lebih rendah | **Ya, sekitar separuh.** 226 bangunan berpindah dari ruko atau kantor ke gaya yang jendelanya lebih jarang |

Jendela memang asumsi, bukan hasil ukur, jadi jumlah lama bukan patokan kebenaran.

Sampel LOD 3 (4 × 15 bangunan, dengan kusen dan daun pintu) semuanya lolos val3dity. Seluruh kota pada LOD 3 belum diperiksa; val3dity terlalu lambat untuk itu.

## Yang belum beres


- **Bangunan yang gagal** (28 di Bontang) umumnya karena face terlalu tipis atau garis potong hampir berimpit dengan sisi tapak. Mereka kembali ke cara lama.
- **ptv3 lebih lemah** karena tapaknya ditemukan dari titik, sehingga sebagian memuat atap tetangga. 12 bangunan menjadi lebih buruk; aturan "pakai yang lebih dekat ke titik" menghilangkannya dan menurunkan kurang pas menjadi 7,4%.
- Atap lengkung, menara, dan atap yang arahnya berbeda dari tapak tetap didekati dengan bidang.
- Tepi atap kiri dan kanan bisa sedikit berbeda tinggi karena tiap sisi dicocokkan sendiri.
- Kode percobaan belum punya test dan belum memakai predikat eksak.

# Percobaan impor CityJSON

- Semua solid Bontang hasil v0.4 (1.805 LOD 1, 1.805 LOD 2, dan 24.870 LOD 3 termasuk kusen dan daun pintu) diterima kernel Hew pada kisi 0,1 mm dalam 0,7 detik.
- Pada kisi 1 mm, 7 dari 1.805 LOD 2 dan 428 dari 24.870 LOD 3 ditolak dengan "face is not planar": pembulatan menggeser sudut keluar dari bidangnya. Impor harus punya jalan untuk face seperti ini.
- `EPSG:7415` (RD New + NAP, CRS 3D BAG) sudah dikenal crate `geo`.
- Atribut per face, termasuk setelah simpan, buka, dan undo, sudah diuji di [`hew-1.5.2-spike.md`](hew-1.5.2-spike.md).

Menurut dokumentasi 3D BAG ([CityJSON](https://docs.3dbag.nl/en/delivery/cityjson/), [layer](https://docs.3dbag.nl/en/schema/layers/), [atribut](https://docs.3dbag.nl/en/schema/attributes/), dibaca 2026-12-27):

- `Building` memegang semua atribut dan LOD 0 (`MultiSurface`); `BuildingPart` memegang solid LOD 1.2, 1.3, dan 2.2. Bangunan tanpa model 3D hanya punya LOD 0.
- Permukaan punya atribut sendiri, misalnya kemiringan atap (`b3_hellingshoek`) dan arah (`b3_azimut`).
- Sebagian atribut kosong (`null`) atau berupa daftar.
- Sebagian bangunan memang tidak lolos val3dity; kode galatnya ada di atribut `b3_val3dity_lod22`.
- Lisensi CC BY 4.0, wajib menyebut sumber dan perubahan.

Satu tile diperiksa dengan izin pemilik (`9-444-728`, edisi v20250903, diunduh 2026-12-28; tidak disimpan di repo):

- CityJSON 2.0, 15,8 MB (2,3 MB terkompres), kisi 1 mm, `EPSG:7415`, sekitar 1 km × 1 km.
- 3.028 `Building` (LOD 0 `MultiSurface`) dan 3.029 `BuildingPart` (solid LOD 1.2, 1.3, dan 2.2). Satu bangunan punya dua bagian. Semua solid hanya punya satu cangkang.
- 62 atribut bangunan: angka, teks, benar/salah, dan kosong; tidak ada daftar atau objek. Atribut permukaan ada pada `RoofSurface` dan `WallSurface`.
- Kernel Hew menerima semua LOD 1.2 dan 1.3, dan 3.009 dari 3.029 LOD 2.2. Dua puluh sisanya ditolak: face tidak datar, face degenerate, atau tepi dipakai lebih dari dua face. Dua yang terakhir tidak bisa ditolong dengan membagi face, jadi disimpan sebagai data mentah.
- Pembacaan dan pemasukan ke kernel, tanpa atribut dan tanpa menggambar: di bawah 1 detik.
