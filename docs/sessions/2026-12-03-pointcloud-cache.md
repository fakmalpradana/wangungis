# Pembersihan cache point cloud (#47)

Tujuan: kontributor baru siapkan lingkungan Windows, kerjakan good first issue #47 (cache `~/.wangungis/cache/` tidak pernah dibersihkan).
Lingkungan: Windows 10. Pasang rustup (winget) dan VS 2022 Build Tools (workload VCTools, perlu untuk `link.exe` dan `ui/build.rs`). Gerbang penuh hijau sebelum mulai: 344 debug, 345 release.
Selesai: `pointcloud::prune_cache(dir, max_bytes, keep)` + `STALE_TEMP` (1 hari). Hapus `.wpc` tertua dulu sampai muat, plus `.wpc.*.tmp` basi. Tidak sentuh `keep`, berkas lain, subfolder, tmp baru. App pangkas ke 5 GiB saat start; mtime cache diperbarui saat dibuka ulang (urutan LRU).
Test: `pointcloud/tests/prune.rs` (6 unit + 1 proptest), `smoke::opening_a_cached_cloud_marks_its_cache_as_recently_used`. Lokal 352 debug, 353 release, 0 gagal.
Pembagian kerja: test oleh Opus dulu (TDD), implementasi oleh Sonnet effort medium, diff dan gerbang dibaca/jalan ulang oleh Opus.
Keputusan pemilik: rencana di komentar #47 disetujui (API publik baru di `pointcloud`, batas usulan 5 GB, tanpa UI/i18n).
Risiko dicatat di PR: pangkas jalan sebelum proyek dibuka (cache proyek bisa ikut hilang, biaya impor ulang); di macOS/Linux instance kedua bisa hapus cache yang dibuka instance pertama.
PR #55, commit `2e41234`. CI 6/6 hijau (rust + validate-lod, 3 OS).
Catatan: `cargo` belum di PATH sesi lama, pakai `%USERPROFILE%\.cargo\bin\cargo.exe`. `gh` belum terpasang; status CI dibaca lewat API publik. `WANGUNGIS_REQUIRE_GPU=1 cmd` tidak jalan di PowerShell: pakai `$env:WANGUNGIS_REQUIRE_GPU="1"`.
Belum: dokumen tulis "5 GB" padahal konstanta 5 GiB. Review manusia PR #55.
Langkah berikut: tunggu review/merge #55; tindak lanjut komentar review bila ada.
