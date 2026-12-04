# 2026-12-04 — tools: mirror (#51)

- Tujuan: #51 Mirror, jalur (b) = instance komponen saja. PR #56.
- Temuan: Hew rev `612c1c1` tolak refleksi pada objek/sketch (`Object::apply_transform` → `TransformError::Reflection`, kernel/src/ops.rs). Instance boleh: refleksi di pose. `reverse_all_faces` ada di `Object` tapi tidak lewat `Document` (tanpa undo).
- Selesai: `Scene::mirror(&Movable, Axis)` (pakai `transform`, satu undo, non-instance → `Unsupported("error.mirror_instances_only")`), `Tool::mirror` (klik → panah → klik), 4 kunci i18n x16 katalog, SPEC tools + render.
- Test: scene.rs (tolak objek/grup/sketch, 3 sumbu + `reflects_only` + undo/redo, save/open, proptest ±5 km), tools.rs (3 alur tool, `hovering_never_edits` + mirror), render (`mirrored_instance_keeps_faces_outward`).
- Review silang: subagen Claude, pengganti sementara §12 (agy-delegate tidak ada di Windows). Temuan nyata: render tidak balik winding pose cermin (inside-out), test tidak cek sumbu. Diperbaiki (1a1fd0a, 03a3b81); test render terbukti gagal tanpa fix. Hasil dikomentari di #56.
- Gerbang lokal Windows (debug + release, `WANGUNGIS_REQUIRE_GPU=1`) hijau; CI 3 OS hijau di 03a3b81.
- Keputusan: jalur (b) dulu, dikomentari di #51. CHANGELOG ditunda ke PR UI (tool belum terjangkau pengguna). Explode/edit di tempat komponen cermin ditolak Hew: dicatat di SPEC.
- Ponytail: reuse `transform`/`movable_center`/pola Scale/pola winding `io`; tanpa dep baru. Skill caveman/ponytail tidak terpasang di sesi ini (Protokol §7 tidak bisa dijalankan).
- Delegasi: kode oleh subagen Sonnet; Opus baca diff, jalankan gerbang, perbaiki doc comment tergeser + test objek basi.
- Lingkungan: `gh` 2.106.1 dipasang via winget, login `gh auth login`. Git Bash perlu `export PATH="$HOME/.cargo/bin:$PATH"` untuk cargo.
- Berikut: tunggu review/merge #56 dan jawaban pemilik soal jalur (a) (PR Hew mirror undoable + naik pin, izin §14). Lalu PR UI: toolbar/menu Mirror + CHANGELOG + pesan i18n untuk penolakan explode.
