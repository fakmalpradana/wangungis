# Intersect Faces: pilihan jalur

Tanggal: 2026-12-15. Konteks: M5 (tool Boolean) selesai. Pertanyaannya, bagaimana aplikasi mendapat "Intersect Faces", yaitu memotong face dua solid yang saling menembus di sepanjang garis perpotongannya tanpa menggabungkan solidnya.

## Yang ada di Hew (rev 612c1c1, dibaca dari kode)
- Tidak ada operasi Intersect Faces. Yang ada hanya `Document::boolean`, yang membuat objek baru dari dua operan dan menyembunyikan operannya.
- Di `ops.rs` ada tiga alat potong dalam satu objek:
  - `Object::split_face(face, path)`: membelah satu face menjadi dua lewat jalur yang kedua ujungnya ada di batas face dan titik tengahnya di dalam face. Ujung boleh jatuh di tengah sisi (sisi dibelah). Jalur yang berhenti di dalam face ditolak.
  - `Object::split_face_inner(face, loop)` (dan varian `_with_curve`, `_with_curves`, `_with_attrs`): mencetak loop tertutup yang sepenuhnya di dalam face menjadi sub-face, face induk mendapat lubang.
  - `Object::plan_loop_imprint(face, loop)`: hanya mengklasifikasi sebuah loop (dalam, rantai chord, atau tidak ada); tidak mengubah apa pun.
- `boolean.rs` sudah menghitung perpotongan face dengan face (`plane_line`, `line_region_intervals`, `seam_segments`, `arrange_face`) untuk dirinya sendiri, tetapi semuanya fungsi privat. Ini sebagian dibaca dari daftar fungsi dan komentar modul; isi tiap fungsi belum saya telusuri.

## Pilihan

**(a) PR ke Hew yang menyusun Intersect Faces dari alat di atas.**
Di sisi kita atau di sisi mereka, tugasnya sama: hitung segmen perpotongan tiap pasang face, sambung menjadi jalur atau loop per face, lalu panggil `split_face` atau `split_face_inner` di kedua objek. Kelebihan: hasilnya jadi milik Hew dan dirawat bersama. Kekurangan: perpotongan face dengan face harus ditulis ulang di luar `boolean.rs`, padahal kodenya sudah ada di dalam; ada dua implementasi yang bisa berbeda di kasus tepi (sebidang, menyentuh sisi). Jadwalnya juga bergantung pada pengelola Hew (asumsi: PR diterima dan ditinjau dalam hitungan minggu; belum ada bukti).

**(b) Patch kecil di fork kita.**
Hew dipin ke satu rev, jadi fork memang sudah jalur yang disebut AGENTS.md §4. Patchnya hanya membuka (menjadikan `pub`, tanpa mengubah perilaku) fungsi baca-saja yang menghasilkan segmen perpotongan satu objek terhadap objek lain, per face. Penyusunan jalur, pemilihan `split_face` atau `split_face_inner`, dan undo satu langkah kita tulis di crate `tools`, mengikuti pola `Scene::apply_roof`. Kelebihan: memakai hitungan perpotongan yang sama dengan boolean (yang sudah lolos property test volume), jadi tidak ada logika geometri kedua; perubahannya kecil dan bisa kita tarik kembali. Kekurangan: mengganti commit pin adalah titik persetujuan manusia (AGENTS.md §14), dan kita memegang fork yang harus disinkronkan (asumsi: segmen dari `seam_segments` cukup lengkap untuk dipakai langsung; perlu dicek, terutama untuk kasus sebidang dan jalur yang bercabang).

**(c) Tunda sampai setelah v0.3.**
Kelebihan: tidak ada risiko ke geometri sekarang. Kekurangan: celah fitur terhadap SketchUp tetap ada. Yang tertutup oleh Boolean (M5) adalah kebutuhan LOD3 yang utama (takik, lubang, gabungan); yang tidak tertutup adalah memotong lalu menyunting potongannya secara terpisah, misalnya menandai bidang pertemuan atap dan dinding tanpa menyatukan solid.

## Rekomendasi

Pilih **(b)**, dikerjakan sebagai spike setelah v0.3 dirilis (bukan di dalam v0.3): patch kecil yang hanya membuka fungsi baca-saja, lalu penyusunan di `tools`, dengan property test yang sama gayanya dengan `tools/tests/boolean.rs` (hasil tetap manifold, undo satu langkah, volume tidak berubah). Alasannya: perpotongan face yang benar dan presisi adalah bagian tersulit (AGENTS.md §2, "benar dan presisi sebelum cepat"), dan versi yang sudah teruji ada di dalam Hew; (a) memaksa menulis ulang bagian itu, sedangkan (c) membiarkan celah tanpa alasan teknis. Setelah spike berhasil, patch yang sama bisa diajukan ke Hew sebagai PR kecil, sehingga fork kita hilang dengan sendirinya bila diterima.

Yang belum terverifikasi dan harus dicek di awal spike: apakah `seam_segments` mengembalikan segmen yang sudah dipotong pada batas tiap face (bukan hanya garis tak hingga); bagaimana kasus dua face sebidang; dan apakah dua objek yang saling menembus tetap manifold setelah masing-masing dibelah (asumsi: ya, karena tiap objek hanya mendapat tambahan sisi kembar, seperti yang dijanjikan dokumen `split_face`).
