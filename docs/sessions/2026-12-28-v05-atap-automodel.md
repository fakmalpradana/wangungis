# 2026-12-28 v0.5 tahap 3, PR 2: atap banyak bagian di `wangungis-automodel`

- Tujuan: `v05-city-spec.md` bagian 1, sisi alat baris perintah.
- Selesai: `RoofPrism::fit_parts`, `Scene::apply_roof_solid`, `wangungis.roof = parts`, `roofType` 1130, `--parts one`, P90 dan jumlah bagian di laporan, tinggi lantai LOD 3 dari median tinggi dinding, bukaan hanya di dinding yang menyentuh tanah.
- Bontang (1.805): kurang pas 54,1% jadi 1,9%, P90 > 1 m 46,5% jadi 6,3%, pintu 1.719 (batas 1.710), jendela 21.301 jadi 17.825. LOD 2: 15 detik.
- `ptv3` (1.880): kurang pas 39,4% jadi 6,8%, P90 > 1 m 30,3% (tanpa target).
- Tidak ada median yang naik di kedua kota. Tapak Bontang berbeda paling banyak 0,0041 m2.
- Batas yang diketahui: aturan median bisa memilih satu atap yang pas di lebih dari separuh titik tetapi jauh di sisanya. Usul syarat P90 menunggu pemilik.
- Coding: subagen Sonnet. Baca diff, ukur, gerbang: Opus. Review: Neon.
- Skill: ponytail lite (geometri), caveman untuk log, SPEC bahasa normal.
- Berikut: PR 3 (tool atap di aplikasi), brief sudah ada.
