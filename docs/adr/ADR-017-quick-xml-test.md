# ADR-017: `quick-xml` sebagai dev-dependency untuk test CityGML

- Status: **Diterima** 2026-12-15, atas delegasi pemilik ("saya berikan akses penuh hingga jam 5 pagi").
- Konteks rencana: [`docs/plan/v03-lod2.md`](../plan/v03-lod2.md) M6.

## Konteks
Ekspor CityGML 2.0 (M6) ditulis tangan tanpa dependensi runtime. Test perlu membaca XML hasil ekspor untuk memeriksa bahwa XML-nya well-formed, bahwa setiap `xlink:href` punya `gml:id`, dan bahwa isinya sama dengan ekspor CityJSON. Membaca XML dengan potongan string di test tidak andal.

## Keputusan
Pakai **`quick-xml` 0.41** hanya sebagai `dev-dependency` crate `io`, lewat `[workspace.dependencies]`.

| Kriteria | Nilai |
|---|---|
| Lisensi | MIT |
| Ukuran binary aplikasi | nol: hanya dipakai test, tidak masuk binary rilis |
| Dependensi baru | nol paket baru: versi 0.41.0 sudah ada di `Cargo.lock` lewat dependensi lain; lockfile hanya mendapat satu baris referensi |
| Aktivitas | parser XML Rust yang paling banyak dipakai, rilis rutin |

## Alternatif
- Membaca XML dengan pencarian string di test: rapuh, tidak memeriksa well-formed.
- `roxmltree`: juga baik, tetapi menambah paket baru ke lockfile.
- Menulis XML lewat library: tidak perlu; penulis tangan kecil dan dites.

## Konsekuensi
Validasi skema XSD resmi dijalankan di CI (Python xmlschema, `scripts/validate_citygml.py`, Linux), bukan lewat crate ini.
