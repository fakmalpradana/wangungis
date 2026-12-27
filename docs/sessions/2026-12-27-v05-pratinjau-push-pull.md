# 2026-12-27 v0.5 pratinjau solid Push/Pull (spec tahap 2, bagian 5)

- Tujuan: GH 42.
- Selesai: hasil Push/Pull digambar sebagai solid saat menarik, termasuk tekan ke dalam, tembus, banyak face, dan solid baru; bentuk asli dilewati per objek tanpa membangun ulang tile.
- Keputusan: tiap hitungan memakai salinan tile baru yang disiapkan di thread lain, karena undo Hew memberi id region baru dan hasilnya bisa berbeda dari klik.
- Uji: 6.400 kasus acak di release (lebih dari 10.000 tarikan diterima), golden image dibandingkan dengan hasil klik.
- Batas: isian potongan baru dihitung setelah klik; tarikan yang satu hitungannya lebih dari 8 ms kembali ke garis.
- Ukur (salinan Bontang, M4 senggang, 107 tarikan, 6.420 frame, batas waktu dimatikan): 98,5% frame ≤ 16,7 ms, median 4,2 ms, p95 8,2 ms. Dengan batas 8 ms, solid tampil di 94,2% frame; 3,8% jarak yang ditolak, sekitar 2% kembali ke garis (boolean Hew saat tekan tembus bangunan rumit). Saat mesin sibuk 88,5% ≤ 16,7 ms.
- Gemini Neon: 4 temuan. 2 dipakai (salinan sia-sia setelah batas waktu, kalimat dokumen `add_tile`). 1 tidak bisa terjadi (jarak NaN ditolak Hew dan parser). 1 keliru: Push/Pull Hew menggeser titik tepat sejauh jarak, tidak lebih.
- Skill: ponytail (operasi klik dipakai ulang, tanpa dependensi baru), caveman untuk log.
