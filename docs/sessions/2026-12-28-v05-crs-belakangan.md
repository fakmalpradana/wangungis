# 2026-12-28 v0.5 tahap 3, PR 4: CRS pada proyek berisi

- Tujuan: `v05-city-spec.md` bagian 3 (GH 60).
- Selesai: `Project::set_origin`, `Scene::set_origin`. Origin ditulis ke salinan tile saat simpan; undo tidak disentuh.
- Selesai: jendela CRS bisa pasang, ganti, hapus pada proyek berisi, sampai disimpan atau data diimpor.
- Selesai: undo impor footprint/DEM pertama mencabut CRS-nya, redo mengembalikan. Setelah undo, proyek dianggap kosong lagi; impor baru membuang redo lama supaya bangunan tidak kembali di tempat salah.
- Keputusan: point cloud memaksa EPSG dan titik nolnya sendiri, supaya tidak pindah saat dibuka lagi.
- Neon 2 putaran, 5 temuan nyata diperbaiki: jawaban jendela basi, awan hilang, antrean awan macet, redo saat jendela bertanya, impor awan setelah simpan+undo. Awan beda CRS: tidak mungkin, awan kedua dikonversi. `Project::origin` tetap pub.
- Batas: awan tanpa EPSG tidak membatasi pilihan CRS. Setelah pemulihan autosave, CRS hanya tampil.
- Test lama "CRS hanya untuk proyek kosong" diganti: perilaku itu yang diubah spec.
- Coding: subagen Sonnet; undo impor pertama, baca diff, gerbang: Opus. Review: Neon.
- Skill: ponytail full (cara bidang potong dipakai ulang, tanpa dependensi), caveman untuk log.
- Berikut: PR 2 (automodel) setelah PR 1.
