# 2026-12-23 Bontang: tapak + point cloud jadi LOD0–3

- Tujuan: model kota dari tapak GeoJSON dan point cloud terklasifikasi, aturan tetap (tapak DAN titik kelas 6), tanpa celah dan tumpang tindih, laporan evaluasi, layer LOD0 di app, skill dengan/tanpa tapak.
- Hasil: 1.805 bangunan dari 2.133 tapak, 328 dilewati. `footprints.py check` 0 salah. val3dity 53.393/53.393 geometri; kode 601 pada 1.751 bangunan tanpa toleransi, sampel 300/300 valid dengan `--overlap_tol 0.001`, cjval valid. Laporan: `data/bontang-lod/bontang-evaluasi.md` (di luar git).
- Kode: `automodel segment --footprints`, `io::cityjson::export_cityjson_lod0_report`, `render` layer, `ui/src/layers.rs`.
- Keputusan: ambang aturan 10 titik dan 10% luas; celah < 0,5 m ditutup di berkas tapak, bukan di alat; daftar layer di `<proyek>.hew.footprints.json`, format native tetap.
- Gagal dulu: cek segitiga tipis menolak ratusan atap baik. Sekarang meniru Delaunay, batas 10 satuan grid. Batas 3 dan 5 memberi 3 dan 1 bangunan tidak valid.
- Review Neon untuk cek itu: sisa temuan hanya alarm palsu pada kasus buatan, O(n³) per face, dan face dinding tidak diperiksa. Dibiarkan: 0 tidak valid di 1.805 bangunan. Jalan naik: triangulasi CDT sungguhan.
- Uji jendela asli: proyek terbuka dengan awan dan layer; tampil, sembunyi, dan zoom layer lolos. Dialog impor tidak diuji (panel OS).
- Batas: 975 atap (54%) kurang pas, umumnya beberapa atap dalam satu tapak.
- Menunggu pemilik: merge PR tapak, API publik baru di io dan render, ambang aturan, tag.
- Berikut: pecah tapak menjadi bagian atap.
- Skill: caveman + ponytail full aktif, test tidak berkurang.

Sesi lanjut (ekspor):
- Warna hilang di 3D Tiles: palet kosong dipakai saat tesselasi. Kini material proyek, warna per titik, satu primitive per tile. Diperiksa dari isi GLB, belum di Cesium.
- File > Ekspor membuka jendela 7 format dulu; panel macOS tidak menampilkan daftar jenis berkas.
- STL/GLB/3MF tidak lagi memuat objek tersembunyi (LOD 1 dan 2 di dalam LOD 3). Sisa: anggota tersembunyi di dalam komponen.
