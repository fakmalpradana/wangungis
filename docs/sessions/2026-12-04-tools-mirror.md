# 2026-12-04 — tools: mirror (#51)

- Tujuan: #51 Mirror, jalur (b) = instance komponen saja. Komentar ke pemilik soal jalur (a)/(b) sudah didraf; jawaban belum ada.
- Temuan: Hew rev `612c1c1` tolak refleksi pada objek/sketch (`Object::apply_transform` → `TransformError::Reflection`, kernel/src/ops.rs). Instance boleh: refleksi di pose, winding diurus saat gambar. `reverse_all_faces` ada di `Object` tapi tidak lewat `Document` (tanpa undo).
- Selesai: `Scene::mirror(&Movable, Axis)` (pakai `transform`, satu undo, non-instance → `Unsupported("error.mirror_instances_only")`), `Tool::mirror` (klik → panah → klik), 4 kunci i18n x16 katalog, SPEC tools.
- Test: 4 di scene.rs (tolak objek/grup/sketch, 3 sumbu + undo/redo, save/open, proptest ±5 km), 3 di tools.rs, `hovering_never_edits` + mirror.
- Gerbang lokal Windows: fmt, clippy `--locked`, test workspace debug + release dengan `WANGUNGIS_REQUIRE_GPU=1`: hijau.
- Ponytail: reuse `transform`/`movable_center`/pola Scale; tanpa dep baru. Skill caveman/ponytail tidak terpasang di sesi ini (Protokol §7 tidak bisa dijalankan).
- Delegasi: kode oleh subagen Sonnet; Opus baca diff, perbaiki doc comment tergeser + test objek basi.
- Keputusan: CHANGELOG ditunda ke PR UI (tool belum terjangkau pengguna).
- Belum: review silang (§8.6), PR, CI 3 OS, wiring toolbar/menu `ui`.
- Berikut: tunggu jawaban pemilik di #51; jalur (a) = PR Hew mirror undoable + naik pin (izin §14).
- PR #56 dibuka. Review silang: subagen Claude (agy-delegate tidak terpasang di Windows; pengganti sementara §12). Temuan: render tidak membalik winding pose cermin (inside-out), test tidak cek sumbu. Keduanya diperbaiki + test render terbukti gagal tanpa fix.
- Komentar jalur (a)/(b) di #51 belum terkirim per 2026-12-04.
