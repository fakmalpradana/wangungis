# 2026-12-23 semua bangunan dari point cloud

- Tujuan: modelkan semua bangunan `data/ptv3.las` sampai LOD3 dengan warna dari titik, dikerjakan agen Haiku/Sonnet, lalu evaluasi.
- Selesai: PR 118 (atap, kusen, ekspor), PR 119 (zoom ke pilihan), crate `automodel` (binary `wangungis-automodel`).
- Hasil: 1.822 bangunan, tapak 309.871 m², 1.387 berbukaan, 36.107/36.107 solid valid. Angka lengkap: `data/ptv3-semua-evaluasi.md` (lokal, tidak di repo).
- Keputusan: alat membuat geometri, agen menilai dan mengoreksi per kelompok. Satu agen per bangunan terlalu mahal untuk 1.822 bangunan.
- Gagal lalu dibetulkan: agen LOD1 membuang 7 objek besar yang sebenarnya bangunan; brief memakai indeks kelompok yang ambigu, tiga agen melihat petak yang salah.
- Batas: 725 atap meleset di atas 0,25 m (atap majemuk dalam satu garis); jendela dan pintu asumsi; titik gelap di timur laut berlubang.
- val3dity seluruh kota dengan `--overlap_tol` terlalu lambat; sampel acak 300 bangunan berkode 601 valid semua dengan toleransi 1 mm.
- Uji jendela asli macOS: berkas kota terbuka (1.822 objek, 11–23 ms per frame); pilih, Iso, lalu zoom ke pilihan membingkai bangunan.
- Kota dibuat sebelum perbaikan review Neon; versi akhir alat menemukan 1.880 garis, bukan 1.834.
- Berikut: pecah garis bangunan beratap majemuk; merge menunggu pemilik.
- Skill: caveman + ponytail full aktif, test tidak berkurang.
