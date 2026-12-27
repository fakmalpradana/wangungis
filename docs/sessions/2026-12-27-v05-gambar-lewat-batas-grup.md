# 2026-12-27 v0.5 menggambar melewati batas grup (spec tahap 2, bagian 7)

- Tujuan: GH 45.
- Percobaan Hew v1.5.2: tetap terpisah = gambar luar saat grup terbuka, grup bersebelahan, anak terbuka vs gambar induk. Menyatu (salah) = akar vs gambar grup, induk terbuka vs gambar anak, komponen terbuka vs grup di dalamnya.
- Selesai: bila akan menyatu, garis baru masuk satu sketch terpisah per bidang dan lingkup, dicari di dokumen setiap kali. Hapus, salin, geser bagian, dan offset hanya menyunting sketch yang dimaksud.
- Batas tambahan di luar spec: tepi pembagi milik solid di bidang campuran tetap tidak bisa dihapus (`error.erase_across_group`); offset face di sana kehilangan kurva.
- Test lama yang mengunci penolakan diubah sesuai spec. 10.000 urutan acak lolos (release).
- Gemini Neon: 4 temuan; 3 benar dan diperbaiki dengan test, 1 tidak terbukti (tetap diberi test).
- Skill: ponytail, caveman untuk log.
