# 2026-12-04 — pointcloud: filter kelas LAS (#46)

- Tujuan: #46, tampil/sembunyi titik per kelas LAS per awan. Branch `feat/pointcloud-class-filter` dari main `a0adde8`. Klaim + minta izin API/format cache: komentar di #46 (belum dijawab pemilik).
- pointcloud: kelas di `CloudPoint.pos[3]` (slot kosong, ukuran titik tetap), magic `WPCLOUD2` → cache lama ditolak, UI impor ulang otomatis. `CloudInfo.classes` (jumlah per kelas). `set_class_visible`/`class_visible`, mask `[u32; 8]` di `Cloud` + `DrawChunk`. `pick` lewati kelas tersembunyi. `SavedCloud.hidden_classes` (serde default).
- render: mask di `CloudUniform` (WGSL `array<vec4<u32>, 2>`), shader buang titik kelas tersembunyi seperti kotak potong. Tanpa unggah ulang.
- ui: panel "Kelas" per awan (centang + jumlah, tampilkan/sembunyikan semua), nama ASPRS 0–18 via i18n x16 katalog, GLOSSARY + "kelas (LAS)". Pulih saat buka di `place_cloud`; LAS hilang tetap simpan kelasnya. CHANGELOG 1 baris.
- Test: pointcloud `tests/classes.rs` (7, termasuk proptest + format lama 3 dengan flag), golden `a_hidden_class_does_not_show` (terbukti gagal tanpa shader), smoke `hidden_las_classes_survive_save_and_reopen` (klik widget asli).
- Gerbang lokal Windows hijau: fmt, clippy, `WANGUNGIS_REQUIRE_GPU=1` test debug 361 + release 362, 0 gagal.
- Uji jendela asli (HOME sementara di scratchpad): impor 190k titik 3 kelas, cache v1 → impor ulang, centang/lepas, sembunyikan/tampilkan semua, Ctrl+S → `hidden_classes: [6]`, buka ulang → pulih, tidak "belum disimpan".
- Review silang: subagen Claude (pengganti sementara §12, agy tidak ada di Windows). Tidak ada cacat wajib. Ditindak: test format lama, batas `bounds()` dicatat di SPEC.
- Keputusan: titik tersembunyi tetap dihitung `draw_budget` dan `bounds()` (ponytail, dicatat SPEC). `apply_saved_classes` dihapus (tak terpakai). Satu PR untuk semua langkah.
- Belum ditangani (sebut di PR): CRS tidak cocok saat buka → awan + kelasnya tidak tersimpan (bug lama); dua versi app bersamaan di Windows bisa saling timpa cache; LAS hilang + simpan → `path` di `.pointcloud.json` jadi absolut (bug lama di main, `ui/src/main.rs` `clouds_missing.push` pakai `job.queued.source`), putus bila folder proyek dipindah. Ketiganya kandidat issue terpisah.
- Delegasi: kode pointcloud + ui oleh subagen Sonnet; render, refactor `class_hidden`, test format lama oleh Opus. Skill caveman/ponytail tidak terpasang sesi ini.
- 2026-12-15: merge main (v0.2.0-rc.1). Main sudah pakai `WPCLOUD2` untuk reproyeksi → kita naik ke `WPCLOUD3` (cache v2 main tanpa kelas akan terbaca kelas 0). Test tolak v1 + v2. Konflik: GLOSSARY, SPEC non-goals, loop impor (xy reproyeksi + kelas), `cloud_failed` bawa `hidden_classes`.
- Berikut: PR #46; tunggu jawaban pemilik soal API + format cache.
