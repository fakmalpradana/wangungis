# 2026-12-27 v0.5 Busur derajat (spec tahap 2, bagian 4)

- Tujuan: ukur sudut dan buat garis panduan bersudut.
- Selesai: Busur derajat (D) di menu dan toolbar; pusat, arah awal, arah akhir; ketik `30`, `30d` atau `1:12`; panah memilih bidang; satu undo.
- Keputusan: kursor bebas menempel tiap 15° dalam jarak 1,5°; tidak ada inferensi sumbu dari pusat, karena sumbu tegak bidang jatuh tepat di pusat; nilai ketik dihitung modulo 360 dan 0 diterima.
- `Vcb::Slope` terpisah dari `Vcb::Angle` supaya hanya Busur derajat yang menerima `1:12`.
- Uji: `tools/tests/protractor.rs`, 10.000 kasus acak di release.
- Batas: toolbar tidak lagi muat satu baris di jendela 1280 px, jadi bergulir.
- Skill: ponytail (memakai garis panduan dan snap yang ada, tanpa modul baru), caveman untuk log.
- Berikut: shortcut, di atas branch ini.
- Gemini Neon: 4 temuan, semuanya benar dan diperbaiki dengan test: face di bawah kursor mematikan tempelan 15° dan bisa membelokkan sudut; `45cm` diterima sebagai sudut; sisi kursor hilang di dekat 0° dan 180°.
