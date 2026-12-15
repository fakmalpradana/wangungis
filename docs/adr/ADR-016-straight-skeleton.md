# ADR-016: Straight skeleton untuk atap pada footprint umum

- Status: **Diterima** 2026-12-14, atas delegasi pemilik ("saya berikan full akses hingga 3 jam kedepan").
- Konteks rencana: [`docs/plan/v03-lod2.md`](../plan/v03-lod2.md) M2.

## Konteks
M1 memberi atap flat, shed, gable dan hip hanya pada footprint persegi panjang. Bangunan nyata berbentuk L, T, U, dan poligon lain, sebagian dengan courtyard. Atap hip pada footprint umum adalah straight skeleton footprint itu:
- satu face atap per sisi footprint, naik dengan kemiringan yang sama;
- tinggi titik sebanding dengan "waktu" wavefront.

Hew (rev `612c1c1`) tidak menyediakan straight skeleton.

## Keputusan
Pakai crate **`geo-straight-skeleton` = 0.1.1**, hanya di crate `lod`. Versinya dipin persis karena crate ini masih muda.

| Kriteria | Nilai |
|---|---|
| Lisensi | MIT OR Apache-2.0 |
| Dependensi runtime | tidak ada (`geo-types` opsional, tidak dipakai) |
| Ukuran | ±4.200 baris, `#![forbid(unsafe_code)]` |
| Input | poligon f64 dengan lubang, orientasi bebas |
| Output | `vertices` `[x, y, time]`, satu face per sisi input (berlawanan jarum jam), `offset(d)` |
| Error | `SkeletonError`, tidak pernah panic; hasil yang luas face-nya tidak sama dengan luas poligon ditolak (`Numerical`) |
| Verifikasi pembuat | dibandingkan dengan CGAL `Straight_skeleton_2` pada 153 input; 150 dari 150 kasus yang bisa diselesaikan CGAL cocok |
| Dicek Opus | test bawaan crate lulus (`cargo test --release`, 34 test), 2026-12-14 |

**Pemakaian di `lod`:**
- Tinggi titik atap adalah `z = eave_z + time · k`, dengan `k = ridge_h / time_max`. Jadi `ridge_h` tetap berarti "tinggi titik tertinggi di atas tepi atap", sama seperti di M1, dan semua face atap punya kemiringan yang sama.
- Gable pada footprint umum dibentuk dari hasil hip. Face segitiga di ujung bubungan diganti dinding pelana tegak, bila bentuknya memungkinkan. Bila tidak, ujung itu tetap hip.
- Setiap hasil diperiksa terhadap invariant `lod` (tertutup, planar, volume positif). Hasil yang gagal ditolak dengan error, tidak pernah dipakai.

## Alternatif ditolak
- **`straight-skeleton` 0.2.1** (GPL-2.0-or-later): bekerja pada koordinat integer, sekitar 11.000 baris, dan menarik `glam`, `num-traits` dan `serde`.
- **`surfer2` 0.1.0** (GPL-3.0-or-later): port CGAL surfer2 sebesar sekitar 12.800 baris, menarik `spade`, `slotmap` dan `robust`, dan lebih berat dari yang dibutuhkan.
- **Menulis sendiri** (Felkel–Obdržálek): algoritmanya rawan pada kejadian simultan, persis kasus yang sudah ditangani dan diuji crate terpilih (§5: pakai pustaka matang).
- **CGAL:** C++, dan paketnya GPL atau komersial.

## Konsekuensi
- **Presisi:** crate ini memakai f64 tanpa predikat eksak. AGENTS §6 meminta predikat robust untuk keputusan geometri kritis. Mitigasinya:
  - pemeriksaan luas di dalam crate;
  - validator polihedron di `lod`;
  - property test pada footprint acak.

  Hasil yang tidak lolos ditolak.
- **Pemeliharaan:** crate muda dengan satu pengelola. Pin `=0.1.1`; naik versi hanya lewat PR yang menjalankan ulang test `lod`. Bila crate ditinggalkan, kodenya kecil dan berlisensi permisif sehingga bisa di-vendor.
- **`Cargo.lock`:** +1 paket.
