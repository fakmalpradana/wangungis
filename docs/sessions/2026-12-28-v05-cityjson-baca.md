# 2026-12-28 v0.5 tahap 3, PR 5: pembaca CityJSON

- Tujuan: `v05-city-spec.md` bagian 3, baca berkas saja (tanpa proyek, tanpa UI).
- Selesai: `io::cityjson_in`: `read_cityjson`, `CityModel`, `to_local`, pecah face tidak datar, batas ukuran, laporan yang dilewati.
- Satu tile 3D BAG (di luar repo): 3.028 bangunan, 3.029 bagian, baca 0,26 detik. 11 solid LOD 2.2 rusak dari berkasnya, disimpan mentah. 11 face dipecah.
- Bontang hasil sendiri: 1.805 bangunan terbaca semua.
- Keputusan: triangulasi memakai fungsi kernel Hew (mendukung lubang), pemeriksaan memakai `val3d`. `address` dibuang dan dihitung.
- `serde` jadi dependensi langsung `io`; sudah dipakai crate lain, tidak ada paket baru di `Cargo.lock`.
- Review Neon: 2 cacat, keduanya diperbaiki dan diuji (bagian yatim di grup yang sama tergabung; `values` data mentah tidak dicocokkan dengan face).
- Belum: penerimaan kernel untuk solid hasil baca (PR 6), ukuran berkas diperiksa sebelum dibaca (PR 7).
- Coding: subagen Sonnet. Baca diff, gerbang: Opus. Review: Neon.
- Skill: ponytail standar (I/O), caveman untuk log, SPEC bahasa normal.
