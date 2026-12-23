# ADR-018: `image` sebagai dependensi langsung untuk tekstur

- Status: **disetujui pemilik** 2026-12-23 (AGENTS.md §14, menambah dependensi).
- Konteks rencana: [`docs/plan/v04-lod3-spec.md`](../plan/v04-lod3-spec.md) §6 (#50).

## Konteks
Kernel Hew sudah menyimpan tekstur sebagai byte PNG atau JPEG, tanpa men-decode-nya. Aplikasi perlu membaca ukuran gambar, menolak berkas yang rusak atau terlalu besar, men-decode gambar untuk renderer, dan membuat gambar kecil di panel cat.

## Keputusan
Pakai **`image` 0.25** lewat `[workspace.dependencies]`, dengan `default-features = false` dan fitur `png` dan `jpeg` saja. Dependensi langsung dari `scene` (pembacaan dan batas, dipakai bersama oleh `tools`, `render`, dan `ui`), `render` (mip level), dan `ui` (gambar kecil).

| Kriteria | Nilai |
|---|---|
| Lisensi | MIT OR Apache-2.0, kompatibel dengan AGPL-3.0-only |
| Ukuran | sumber crate sekitar 1,6 MB; fitur `jpeg` ikut mengompilasi `zune-jpeg` dan `zune-core` ke binary. Ukuran binary tidak diukur |
| Dependensi baru | nol paket baru: `image` 0.25.10, `zune-jpeg`, dan `zune-core` sudah ada di `Cargo.lock`; lockfile hanya mendapat baris referensi |
| Aktivitas | dipelihara organisasi `image-rs`, decoder gambar Rust yang lazim dipakai (dasar: sudah ikut lewat `eframe` dan `dxf`) |

## Batas untuk input dari luar
- Format ditentukan dari isi berkas, bukan ekstensinya; hanya PNG dan JPEG.
- Berkas lebih dari 64 MB ditolak; aplikasi membaca paling banyak satu byte di atas batas itu.
- Ukuran dibaca dari header sebelum decode; sisi lebih dari 8.192 piksel atau nol ditolak.
- Alokasi decoder dibatasi 8.192 × 8.192 × 8 byte.
- Gambar di dalam berkas proyek yang tidak lolos batas tidak digambar: face tampil dengan warna materialnya, dan tidak dicoba lagi selama masih dipakai.

## Alternatif
- `png` dan `zune-jpeg` langsung: dua API, dan konversi grayscale, palet, serta 16 bit harus ditulis sendiri.
- Tanpa tekstur: #50 tidak terpenuhi.

## Konsekuensi
Gambar di atas batas GPU dikecilkan saat diunggah. Berkas proyek tetap menyimpan byte asli.
