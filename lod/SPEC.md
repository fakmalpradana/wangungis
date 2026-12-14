# SPEC — `lod` (wangungis-lod)

## Tujuan
Geometri murni atap LOD2: footprint di bidang XY (persegi panjang, atau poligon sederhana apa pun dengan courtyard) menjadi satu polihedron tertutup berisi dinding dan atap (flat, shed, gable, hip). Tanpa kernel dan tanpa UI. Satu-satunya dependensi luar adalah `geo-straight-skeleton` (ADR-016), untuk footprint bukan persegi panjang. `tools` yang memasukkan hasilnya ke dokumen Hew.

## API publik
- `RoofKind { Flat, Shed, Gable, Hip }`, `as_str()` ("flat", "shed", "gable", "hip"; dipakai sebagai atribut `wangungis.roof`).
- `Polyhedron { positions, faces, face_holes }`: face datar (planar), berlawanan jarum jam dari luar, manifold tertutup, tanpa titik kembar. `face_holes[i]` adalah daftar loop lubang `faces[i]` (kosong bila tanpa lubang), tiap loop berputar berlawanan dengan loop luar, seperti yang diminta `MeshRecipe.face_holes` Hew. Hanya dasar dan sisi atas courtyard yang punya lubang.
- `roof_solid(rect, base_z, eave_z, kind, ridge_h) -> Result<Polyhedron, RoofError>`: `rect` empat sudut persegi panjang (rotasi dan arah putar bebas, titik awal bebas). Dinding dari `base_z` sampai `eave_z`, atap di atasnya. `ridge_h` adalah tinggi titik tertinggi di atas tepi atap; Flat mengabaikannya.
  - Flat: kotak.
  - Shed: miring searah sisi pendek. Sisi panjang rendah tetap di `eave_z`, sisi panjang seberangnya naik `ridge_h`.
  - Gable: bubungan sejajar sisi panjang di garis tengah; dinding sisi pendek berupa satu pentagon datar sampai puncak.
  - Hip: bubungan sejajar sisi panjang, masuk setengah sisi pendek dari tiap ujung (dua trapesium, dua segitiga). Bila selisih sisi panjang dan pendek tidak lebih dari `MIN_SIDE_M`, atap menjadi piramida (empat segitiga, bubungan menjadi satu titik, tanpa titik kembar).
  - Sisi panjang sama dengan pendek: sisi pertama (setelah arah putar dijadikan berlawanan jarum jam) dianggap panjang, supaya hasilnya tetap.
- `roof_solid_polygon(rings, base_z, eave_z, kind, ridge_h) -> Result<Polyhedron, RoofError>`: `rings[0]` cincin luar, sisanya lubang (courtyard); arah putar dan titik awal bebas (dinormalkan: luar berlawanan jarum jam, lubang searah jarum jam). Hasilnya satu polihedron: dinding tegak untuk setiap sisi setiap cincin dari `base_z` sampai tepi atap, dasar (dengan lubang), dan atap. `ridge_h` sama artinya dengan `roof_solid`: tinggi titik tertinggi di atas `eave_z`, diabaikan untuk Flat. Titik kembar, titik berulang, dan titik segaris di antara dua tetangganya dibuang dari cincin lebih dulu. Cincin yang hanya satu persegi panjang tanpa lubang diserahkan ke `roof_solid`, jadi hasil M1 tidak berubah.
  - Flat: prisma; sisi atas satu face dengan lubang courtyard.
  - Hip: straight skeleton footprint (ADR-016), satu face atap per sisi. Tinggi titik `z = eave_z + waktu / waktu_maks * ridge_h`, jadi semua face sama miringnya dan titik tertinggi tepat `eave_z + ridge_h`.
  - Gable: mulai dari hip. Face segitiga di ujung bubungan dijadikan dinding pelana tegak bila memenuhi semuanya: apex adalah simpul skeleton yang dipakai tepat tiga face (segitiga itu dan dua tetangganya, keduanya lebih dari tiga sudut); busur ketiga dari apex menuju simpul skeleton lain (bubungan); apex digeser keluar sepanjang garis potong kedua bidang tetangga sampai ke bidang tegak sisi footprint segitiga itu; titik jatuhnya di dalam ruas sisi, sedikitnya `MIN_SIDE_M` dari kedua ujung; tingginya sedikitnya `MIN_SIDE_M` di atas tepi atap dan tidak melebihi `eave_z + ridge_h` (bubungan yang menanjak ke arah ujung akan melewati tinggi bubungan); dan solid hasilnya lolos validator. Dinding sisi itu menjadi pentagon dengan puncak di titik geser, face tetangga tetap planar karena titik geser ada di garis potongnya. Ujung yang tidak memenuhi syarat tetap berbentuk hip (fallback), satu per satu, jadi satu ujung yang gagal tidak membatalkan yang lain. Contoh: footprint trapesium meruncing, 2 m di satu ujung dan 10 m di ujung lain: ujung sempit menjadi pelana, ujung lebar tetap hip.
  - Shed: satu bidang naik tegak lurus sisi terpanjang cincin luar (sisi pertama bila sama panjang), rendah di tepi itu (`eave_z`) dan setinggi `eave_z + ridge_h` di titik terjauh cincin luar. Bila sisi itu bukan sisi cembung terluar, bidang dimulai dari titik cincin yang paling dekat ke bawah (tinggi minimum tetap `eave_z`). Dinding naik sampai bidang, jadi puncaknya miring; sisi atas satu face dengan lubang.
  - Footprint dinilai sederhana lewat `Skeleton::build` untuk semua jenis atap.
- `rectangle_of(ring) -> Option<[[f64; 2]; 4]>`: `ring` poligon tertutup tanpa titik akhir berulang. Titik kembar dan titik segaris dibuang; hasilnya harus tepat empat sudut, siku, sisi berhadapan sama panjang dalam `RECT_TOL_M`, dan setiap titik asli ring tetap jatuh pada garis tepi persegi panjang itu (paku dan tepi melengkung ditolak). Sudut dikembalikan dengan urutan asli ring.
- `RoofError { NotRectangle, BadHeight, NotSimple, Skeleton, Invalid }` (`Display`, `Error`, `Copy`). `NotRectangle` (hanya `roof_solid`): tidak finite, bukan persegi panjang, atau sisi lebih pendek dari `MIN_SIDE_M`. `NotSimple` (hanya `roof_solid_polygon`): cincin tidak sederhana (menyilang atau menyentuh dirinya atau cincin lain, lubang di luar cincin luar atau di dalam lubang lain, kurang dari tiga sudut, luas nol, tidak finite) atau ada sisi lebih pendek dari `MIN_SIDE_M`. `Skeleton`: skeleton gagal secara numerik pada footprint yang tampak sederhana. `Invalid`: solid hasil tidak lolos validator dan ditolak. Tidak pernah panic. `BadHeight`: tinggi tidak finite, `eave_z <= base_z`, atau `ridge_h` di bawah `MIN_SIDE_M` (1 cm) pada atap bukan Flat. Kenaikan sekecil itu memberi face atap yang hampir datar dan titik pelana yang segaris.

## Invariant (diuji di `tests/roof.rs` dan `tests/polygon.rs`, property test)
- Setiap tepi tak berarah dipakai tepat dua face, berlawanan arah.
- Setiap face planar dalam 1e-9 dari skala bentuk (normal Newell), luas tidak nol, minimal tiga titik berbeda; tidak ada titik kembar atau titik yang tidak dipakai.
- Normal menghadap keluar: volume lewat teorema divergensi positif dan sama dengan rumus analitik dalam 1e-6 relatif. Dengan luas A, tinggi dinding H, sisi panjang L dan pendek W, tinggi bubungan r: flat A·H, shed A·(H + r/2), gable A·H + L·W·r/2, hip A·H + r·W·(3L − W)/6 (piramida bila hampir persegi: A·H + A·r/3).
- Atap miring selalu punya face dengan normal ke atas.

## Validator
Setiap hasil `roof_solid_polygon` diperiksa sebelum dikembalikan: loop punya titik berbeda; setiap tepi berarah dipakai tepat sekali dan kebalikannya tepat sekali (termasuk loop lubang); setiap face planar dalam `PLANE_TOL_M` dan luas bersihnya (luar dikurangi lubang) tidak kurang dari `MIN_FACE_AREA_M2`; tidak ada titik kembar (dalam `RECT_TOL_M`) atau titik tak terpakai; volume lewat teorema divergensi positif (arah putar benar). Gagal: `RoofError::Invalid`.

## Toleransi
Dipusatkan di `lib.rs`, tidak ada epsilon lain:
- `RECT_TOL_M` = 1e-6 m: selisih sudut atau jarak titik dari garis yang masih dianggap sama (persegi panjang, titik segaris).
- `MIN_SIDE_M` = 0,01 m: sisi terpendek yang diberi atap, tinggi atap terkecil, dan batas ruas bubungan hip yang runtuh menjadi titik.
- `PLANE_TOL_M` = 1e-6 m: jarak titik face dari bidangnya yang masih dianggap planar (validator). Jauh di bawah gerbang impor Hew (1e-3 m) dan val3dity (1 cm).
- `MIN_FACE_AREA_M2` = 1e-6 m²: luas face terkecil sebuah solid atap.
Tidak ada perbandingan float dengan `==`.

## Non-goals
- Cincin yang bersentuhan di satu sudut (weakly simple) dan lubang di dalam lubang: ditolak (`NotSimple`).
- Overhang dan mansard: tahap M8.
- Material, cat face, semantik: urusan `tools` dan ekspor.

## Tes `roof_solid_polygon` (`tests/polygon.rs`)
Property test (64 kasus tiap run, 4000 kasus lolos saat diperiksa): footprint L, T, U, H, dan plus berukuran acak, diputar dan digeser acak; poligon berbentuk bintang acak dengan 5 sampai 12 sudut; persegi panjang dengan courtyard persegi panjang. Semua jenis atap, `ridge_h` acak. Yang dicek: invarian di atas; volume Flat = luas x tinggi; Shed = luas x tinggi di centroid; Hip dibandingkan dengan `luas x tinggi dinding + (ridge_h / waktu_maks) x integral luas offset(t) dt` (Simpson 200 langkah atas `Skeleton::offset`), dalam 1e-3 relatif; Gable tidak kurang dari Hip, dan bentuk L punya dua dinding pelana tegak yang mencapai tinggi bubungan. Test tangan: L hip (simpul (2,2), (8,2), (2,8) di tinggi penuh, volume 344), L gable (352), T gable (tiga dinding pelana), trapesium meruncing (satu ujung fallback ke hip), courtyard, footprint ditolak.
