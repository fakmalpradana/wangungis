# ADR-009: Impor point cloud

- Status: **Accepted** 2026-11-05 (disetujui pemilik lewat rencana)

## Keputusan
- Impor LAS memakai crate `las` 0.11, berlisensi MIT dan ditulis dalam Rust murni.
- WangunGIS menulis cache sendiri: grid persegi pada bidang XY, posisi `u16` relatif terhadap batas chunk, warna RGBA, dan tabel JSON di akhir berkas.
- Titik setiap chunk diacak secara deterministik. Viewer dapat membaca prefix kecil sebagai sampel yang tersebar tanpa membangun tingkat octree terpisah.

## Alternatif ditolak
- **PDAL**: dukungan format dan pemrosesannya luas, tetapi ia berbasis C++ dan berat untuk dikirim konsisten di macOS, Windows, dan Linux. ADR-007 sudah memilih crate native sampai v0.5; PDAL tetap dapat diakses kemudian melalui proses Python.
- **Octree**: beberapa tingkat data dan indeks menambah ukuran cache serta kerumitan impor. Grid yang diacak dan dibaca sebagai prefix jauh lebih kecil untuk kebutuhan tampilan awal.

## Konsekuensi dan batas
- Cache cepat dibaca per area dan tingkat detail tanpa dependensi runtime tambahan.
- LAZ belum didukung. Impor tidak mereproyeksi koordinat dan tidak menyimpan klasifikasi.
- Batas grid berasal dari header LAS. Satu pencilan yang sangat jauh di dalam batas header dapat membuat grid terlalu kasar untuk kumpulan titik utama.

## Amandemen 2026-12-23: LAZ (#64)

- Status: **menunggu persetujuan pemilik** (dependensi baru, AGENTS.md §14). PR-nya tidak di-merge sebelum disetujui.

### Keputusan
- Fitur `laz` crate `las` 0.11.2 diaktifkan. `.laz` memakai jalur, batas, dan cache yang sama dengan `.las`.
- `wangungis-pointcloud` juga menyebut `laz` langsung, hanya untuk memeriksa ukuran di berkas sebelum `laz` mengalokasikannya (`pointcloud/src/laz.rs`).

### Paket yang masuk
`cargo tree` dan `Cargo.lock` bertambah tepat satu paket:

| Paket | Versi | Lisensi |
|---|---|---|
| `laz` | 0.13.0 | Apache-2.0 |

Rust murni, sumber terbuka, kompatibel dengan AGPL-3.0. Dependensinya (`byteorder`, `num-traits`) sudah ada di pohon. Versi 0.13 karena itu yang diminta `las` 0.11.2 (0.14 ada, tetapi tidak cocok).

### Ukuran
Binary rilis macOS arm64: 53.479.840 menjadi 53.673.328 byte (+193 KB).

### Alternatif ditolak
- LASzip (C++) atau LAStools: bukan Rust, sebagian berlisensi lain, dan memerlukan toolchain C++ di tiga OS.
- `laz-parallel` (menambah `rayon`): impor 5 juta titik sudah 1,1 s (LAS 0,23 s), jadi belum perlu.

### Konsekuensi
- `laz` 0.13.0 mempercayai ukuran dari berkas: jumlah chunk dipakai sebagai kapasitas `Vec`, dan ukuran lapisan sebagai panjang buffer (diamati: 3,6 GB untuk berkas beberapa KB). Pemeriksaan di `laz.rs` menolaknya lebih dulu. Menaikkan versi `laz` perlu meninjau pemeriksaan ini.
- Pada byte terkompresi yang rusak, `laz` dapat panik di build debug (`decoders.rs:284`, `las/point6.rs:799`, `las/gps.rs:1092`: assert dan overflow). Di build release tidak ditemukan panik pada 3.000 berkas rusak acak. Panik yang lolos ditahan `catch_unwind` yang sudah ada dan menjadi galat.
- Bagian "Konsekuensi dan batas" di atas menulis LAZ belum didukung; amandemen ini menggantikannya.
