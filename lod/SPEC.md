# SPEC — `lod` (wangungis-lod)

## Tujuan
Geometri murni atap LOD2: persegi panjang di bidang XY menjadi satu polihedron tertutup berisi dinding dan atap (flat, shed, gable, hip). Tanpa kernel, tanpa UI, tanpa dependensi luar. `tools` yang memasukkan hasilnya ke dokumen Hew.

## API publik
- `RoofKind { Flat, Shed, Gable, Hip }`, `as_str()` ("flat", "shed", "gable", "hip"; dipakai sebagai atribut `wangungis.roof`).
- `Polyhedron { positions, faces }`: face datar (planar), berlawanan jarum jam dari luar, manifold tertutup, tanpa titik kembar.
- `roof_solid(rect, base_z, eave_z, kind, ridge_h) -> Result<Polyhedron, RoofError>`: `rect` empat sudut persegi panjang (rotasi dan arah putar bebas, titik awal bebas). Dinding dari `base_z` sampai `eave_z`, atap di atasnya. `ridge_h` adalah tinggi titik tertinggi di atas tepi atap; Flat mengabaikannya.
  - Flat: kotak.
  - Shed: miring searah sisi pendek. Sisi panjang rendah tetap di `eave_z`, sisi panjang seberangnya naik `ridge_h`.
  - Gable: bubungan sejajar sisi panjang di garis tengah; dinding sisi pendek berupa satu pentagon datar sampai puncak.
  - Hip: bubungan sejajar sisi panjang, masuk setengah sisi pendek dari tiap ujung (dua trapesium, dua segitiga). Bila selisih sisi panjang dan pendek tidak lebih dari `MIN_SIDE_M`, atap menjadi piramida (empat segitiga, bubungan menjadi satu titik, tanpa titik kembar).
  - Sisi panjang sama dengan pendek: sisi pertama (setelah arah putar dijadikan berlawanan jarum jam) dianggap panjang, supaya hasilnya tetap.
- `rectangle_of(ring) -> Option<[[f64; 2]; 4]>`: `ring` poligon tertutup tanpa titik akhir berulang. Titik kembar dan titik segaris dibuang; hasilnya harus tepat empat sudut, siku, sisi berhadapan sama panjang dalam `RECT_TOL_M`, dan setiap titik asli ring tetap jatuh pada garis tepi persegi panjang itu (paku dan tepi melengkung ditolak). Sudut dikembalikan dengan urutan asli ring.
- `RoofError { NotRectangle, BadHeight }` (`Display`, `Error`). `NotRectangle`: tidak finite, bukan persegi panjang, atau sisi lebih pendek dari `MIN_SIDE_M`. `BadHeight`: tinggi tidak finite, `eave_z <= base_z`, atau `ridge_h` di bawah `MIN_SIDE_M` (1 cm) pada atap bukan Flat. Kenaikan sekecil itu memberi face atap yang hampir datar dan titik pelana yang segaris.

## Invariant (diuji di `tests/roof.rs`, property test)
- Setiap tepi tak berarah dipakai tepat dua face, berlawanan arah.
- Setiap face planar dalam 1e-9 dari skala bentuk (normal Newell), luas tidak nol, minimal tiga titik berbeda; tidak ada titik kembar atau titik yang tidak dipakai.
- Normal menghadap keluar: volume lewat teorema divergensi positif dan sama dengan rumus analitik dalam 1e-6 relatif. Dengan luas A, tinggi dinding H, sisi panjang L dan pendek W, tinggi bubungan r: flat A·H, shed A·(H + r/2), gable A·H + L·W·r/2, hip A·H + r·W·(3L − W)/6 (piramida bila hampir persegi: A·H + A·r/3).
- Atap miring selalu punya face dengan normal ke atas.

## Toleransi
Dipusatkan di `lib.rs`, tidak ada epsilon lain:
- `RECT_TOL_M` = 1e-6 m: selisih sudut atau jarak titik dari garis yang masih dianggap sama (persegi panjang, titik segaris).
- `MIN_SIDE_M` = 0,01 m: sisi terpendek yang diberi atap, tinggi atap terkecil, dan batas ruas bubungan hip yang runtuh menjadi titik.
Tidak ada perbandingan float dengan `==`.

## Non-goals
- Footprint bukan persegi panjang (L, T, U, poligon umum): lewat straight skeleton, tahap M2.
- Overhang dan mansard: tahap M8.
- Material, cat face, semantik: urusan `tools` dan ekspor.
