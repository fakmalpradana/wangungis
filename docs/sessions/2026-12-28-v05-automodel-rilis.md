# 2026-12-28 v0.5 tahap 3, PR 8: `wangungis-automodel` di paket rilis

- Tujuan: `v05-city-spec.md` bagian 4.
- Selesai: binary di arsip tiga OS dan `.deb`, cek lisensi luring (hanya build resmi), `--version`, panduan `docs/user/automodel.md`, `packaging/check-automodel.sh` di workflow `binaries`.
- `account::peek_status` baru (API publik, belum ada di daftar spec): `status` yang lama menulis `clock` dan bisa membuat `device_id`, padahal alat hanya boleh membaca.
- Contoh kecil berjalan sebagai test `automodel/tests/segment.rs`, bukan langkah workflow.
- Belum diuji: workflow `binaries` di tiga OS, isi `Depends` di `.deb`, dan lisensi asli dari aplikasi.
- Coding: subagen Sonnet. Baca diff, gerbang: Opus. Review: Neon.
- Skill: ponytail standar, caveman untuk log, SPEC dan panduan bahasa normal.
