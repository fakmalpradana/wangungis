# Rencana v0.3 — LOD2

Status: usulan, menunggu persetujuan pemilik (2026-12-14). Jalur akun dan keamanan v0.3 dikerjakan sesi lain (crate `account/`, ADR-015) dan tidak dibahas di sini.

## Sasaran
Dari `ROADMAP.md` dan `docs/plan/roadmap.md` (#15–#16, #63, #67–#75, #86–#88):
- Template atap flat, shed, gable, hip; footprint L/T/U lewat straight skeleton; mansard dan overhang (Should).
- Semantik Ground/Wall/Roof otomatis, benar pada 100% kasus uji.
- Validasi live dengan kode error yang sama dengan val3dity.
- Boolean solid dan Intersect Faces.
- Ekspor CityGML 2.0 dan 3D Tiles 1.1.

Kriteria keluar: ekspor LOD2 lolos `val3dity` 100%, dan validasi live melaporkan kode yang sama dengan validator CLI.

## Yang sudah ada (dicek 2026-12-14, Hew rev `612c1c1`)
- `Document::boolean(BooleanOp::{Union, Subtract, Intersect}, a, b)`: boolean dua objek, satu langkah, operand disembunyikan. Cukup untuk tool boolean; tidak perlu Manifold.
- `Document::ingest(ImportScene)`: membangun objek dari poligon (dengan lubang), menghitung yang watertight. Dipakai `add_terrain`; bisa dipakai untuk solid beratap.
- Tidak ada: straight skeleton, pembuat atap, Intersect Faces gaya SketchUp (yang ada hanya `plan_loop_imprint` internal).
- Ekspor CityJSON (`io`) sudah memberi `GroundSurface`/`WallSurface`/`RoofSurface` dari normal face, tanpa menyimpannya di model (ADR-006). LOD2 tinggal memakai aturan yang sama.
- `i_overlay` sudah menjadi dependensi `io` (poligon 2D).

## Milestone (satu PR per milestone)

| # | Isi | Dependensi baru | Ukuran |
|---|---|---|---|
| M1 | Atap flat, shed, gable, hip pada footprint persegi panjang. Crate baru `lod/` (geometri murni) + `Scene::apply_roof` + tool Atap di UI. | tidak | sedang |
| M2 | Straight skeleton untuk footprint L/T/U dan poligon sederhana lain; hip dan gable di atasnya. | mungkin (ADR-016, lihat di bawah) | besar |
| M3 | Semantik: aturan klasifikasi dipindah ke satu tempat (`lod`), dipakai ekspor dan tampilan; ekspor CityJSON menulis `"lod":"2"` untuk bangunan beratap. Uji 100% kasus template. | tidak | kecil |
| M4 | Validasi live: pemeriksaan per solid dengan kode val3dity (101, 102, 104, 203, 302, 307, ...), panel di UI, test yang membandingkan dengan `val3dity` CLI di CI. | tidak | sedang |
| M5 | Tool Boolean (union, subtract, intersect) di atas `Document::boolean`. Intersect Faces: riset dulu (PR upstream Hew atau patch kecil), tidak ditulis ulang. | tidak | sedang |
| M6 | Ekspor CityGML 2.0 (LOD1 dan LOD2, semantik yang sama dengan CityJSON). | mungkin `quick-xml` (ADR) | sedang |
| M7 | Ekspor 3D Tiles 1.1 (`tileset.json` + GLB per tile, memakai penulis GLB Hew). | tidak (target) | sedang |
| M8 | Overhang dan mansard (Should). | tidak | kecil |
| — | Rilis `v0.3.0-rc.1` setelah M1–M7 dan val3dity 100%. | | |

Urutan M1 → M3 → M4 dulu, karena itu yang membuat ekspor LOD2 bisa diuji val3dity. M2 dan M5–M7 bisa paralel setelahnya.

## M1 — atap pada footprint persegi panjang (PR 1)
Perilaku:
- Pengguna memilih tool Atap, memilih jenis (flat, shed, gable, hip), lalu mengklik face atas datar sebuah solid prisma tegak yang face atasnya persegi panjang (kotak dari Rectangle + Push/Pull, atau footprint impor yang persegi).
- Ketik tinggi bubungan (dari tepi atap ke puncak), mis. `2.5`. Flat tidak butuh tinggi.
- Solid itu diganti satu solid baru: dinding sampai tepi atap, atap di atasnya. Satu shell, tertutup, satu langkah undo. Atribut `wangungis.*` objek lama dipertahankan, ditambah `wangungis.roof` = jenisnya.
- Shed: miring searah sisi pendek. Gable dan hip: bubungan sejajar sisi panjang. Hip pada persegi = piramida (bubungan runtuh menjadi titik).
- Selain itu ditolak dengan pesan dari katalog: bukan prisma tegak, face atas bukan persegi panjang, tinggi tidak positif atau tidak finite, isi grup/komponen.

Struktur:
- `lod/` (crate baru, tanpa dependensi luar): `RoofKind`, `roof_solid(rect, base_z, eave_z, kind, ridge_h) -> Result<Polyhedron, RoofError>`; `Polyhedron { positions, faces }` berlawanan jarum jam dari luar. Fungsi murni, mudah diuji.
- `tools`: `Scene::apply_roof(tile, object, kind, ridge_h)`: baca footprint dan tinggi objek, bangun polihedron, `ingest`, hapus objek lama, semua satu langkah undo. Rollback seperti `add_terrain`.
- `tools::Tool::roof` dan tombol toolbar, ikon baru (gambar sendiri, bukan aset SketchUp), teks lewat `t()` di 16 katalog.

Test:
- Property test `lod`: persegi panjang acak (posisi, ukuran, rotasi), tinggi acak, semua jenis: polihedron tertutup (setiap tepi dipakai tepat dua face berlawanan arah), volume positif sesuai rumus, semua face planar ≤ 1e-9 m, tidak ada face degenerate.
- Property test `tools`: kotak acak → atap → `health_report` solid, satu undo mengembalikan byte proyek, redo, save/open.
- Ekspor CityJSON kotak beratap lolos `cjval` dan `val3dity` (dari job `validate-lod` yang ada).

Di luar M1: footprint selain persegi panjang (M2), overhang (M8), atap pada solid hasil boolean.

## Straight skeleton (M2) — keputusan yang dibutuhkan nanti
Pilihan, dikaji dalam ADR-016 sebelum M2:
1. Crate Rust straight skeleton yang matang, bila ada (belum dicek; asumsi).
2. Port kecil algoritma Felkel–Obdržálek untuk poligon sederhana tanpa lubang, dengan predikat robust (`robust` sudah dipakai Hew? perlu dicek).
3. CGAL tidak dipakai: C++ dan lisensi GPL, bertentangan dengan stack Rust murni.
Dependensi baru apa pun butuh ADR dan persetujuan pemilik (AGENTS §14).

## Risiko
- `ingest` Hew mungkin menggabungkan face koplanar atau menolak polihedron tertentu; M1 memverifikasinya dengan property test sebelum UI.
- Mengganti objek menghilangkan cat dan tag face lama; M1 membawa atribut objek dan tag node, cat face tidak (dicatat di SPEC).
- Validasi live yang meniru val3dity bisa berbeda di kasus tepi; test M4 membandingkan langsung dengan CLI.
