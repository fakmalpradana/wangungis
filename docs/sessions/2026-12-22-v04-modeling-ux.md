# 2026-12-22 v0.4 UX pemodelan

- Tujuan: empat keluhan pemilik. Toolbar terpotong, susunan toolbar, grup sulit, geser titik/garis/face. Spec dan plan: `docs/plan/v04-modeling-ux-{spec,plan}.md`.
- Selesai, menumpuk, belum merge: PR 96 (toolbar bisa digulir), 97 (kelompok tool, 1–3 baris), 98 (seleksi kotak, Cmd+G, hasil grup terpilih), 99 (geser bagian gambar 2D), 100 (geser bagian solid). Merge berurutan dari 96.
- Cara kerja: Sonnet menulis, Opus baca diff + gerbang + commit, Neon review sampai setuju. Review akhir seluruh rangkaian: 2 temuan nyata + 2 kecil diperbaiki di PR 100, 2 ditolak dengan tes. Gerbang terakhir 1947 lulus, 0 gagal.
- Keputusan: solid hasil geseran = objek baru lewat `ingest` (`replace_solid`); face tidak datar dilipat; cek silang eksak di grid 1 µm (`deform`). Klik solid dengan M = bagian; pilih dulu = utuh.
- Dibuang: cek orientasi per face di `deform` (menolak solid miring yang sah; volume positif + permukaan tertutup sudah cukup).
- Batas: tanda poligon tepi, cat sisi belakang, kaitan anotasi tidak terbawa; bagian solid di komponen terbuka, solid berongga, solid terjepit ditolak; sentuhan ±1 µm di geometri miring bisa lolos; gambar 2D belum bisa digrup.
- Belum dicoba: jendela macOS asli, menu native Cmd+G, seret toolbar dengan tangan. Terjemahan selain id/en draf mesin.
- Spec berikut: `docs/plan/v04-openings-spec.md` (jendela/pintu, #76), menunggu 6 keputusan pemilik. Belum ada kode.
- Skill: caveman + ponytail full aktif, tangga dijalankan, test tidak berkurang (1 assert usang diganti, dicatat di PR 100). Lulus.
