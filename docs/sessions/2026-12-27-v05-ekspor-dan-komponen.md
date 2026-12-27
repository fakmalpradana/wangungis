# 2026-12-27 v0.5 ekspor anggota tersembunyi + salinan komponen (spec tahap 2, bagian 8 dan 6)

- Tujuan: sisa GH 65 dan GH 44.
- Selesai: STL/GLB/3MF hanya diberi yang terlihat (`export_occurrences`), termasuk anggota komponen dan komponen di dalam komponen. Dokumen tidak lagi dihapus-hapus di salinan.
- GH 44: render, snap, dan pick sudah benar di pin baru. Satu cacat ditemukan: salinan bangunan menampilkan LOD yang salah selama komponennya dibuka. Diperbaiki di `def_placements_shown`.
- Berubah: komponen yang sebagian anggotanya tersembunyi ditulis per solid, jadi nama di GLB/3MF adalah nama solid.
- Gemini Neon: 4 temuan. Dipakai 2 (tag tersembunyi di satu tile, komponen kosong). Ditulis sebagai batas: grup terbuka bertingkat, dan solid yang sama di LOD tersembunyi dan terlihat dalam satu definisi yang sedang dibuka.
- Skill: ponytail (kode baru lebih pendek dari penghapusan di salinan), caveman untuk log.
- Berikut: cermin, lalu GH 45.
