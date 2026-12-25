# Percobaan pin Hew v1.5.2

Tanggal: 2026-12-24. Tahap 0.3 di `docs/plan/v05-rencana.md`. Branch percobaan `spike/hew-1.5.2` tidak di-merge; hanya tulisan ini yang disimpan.

- Pin sekarang: `612c1c1` (v1.3.1). Pin yang dicoba: `9aa3e7f00206dc703e3ced5b6d1dfdfe5a7649c9` (v1.5.2).
- Mesin: Apple M4, macOS.

## Kesimpulan

**Lolos, dengan satu akibat.** Berkas lama terbuka tanpa perubahan isi, dan semua test yang gagal bisa dijelaskan. Akibatnya: berkas yang disimpan v0.5 **tidak bisa dibuka v0.4**.

**Keputusan pemilik, 2026-12-25: pin diganti ke v1.5.2 di awal tahap 2**, lewat PR sendiri. Aplikasi menyimpan cadangan berkas lama sebelum menimpanya dengan format baru, dan catatan rilis menyebutkannya. Yang belum diperiksa: susunan satu tile 3D BAG asli (lihat bagian terakhir).

## Yang didapat

| Hal | Hasil |
|---|---|
| Cermin (`flip_nodes`) | Dicoba pada 5.372 solid Bontang dan 5.031 solid ptv3. Tidak ada yang ditolak atau rusak. Perubahan volume relatif paling besar 1,0e-11. Setelah dua kali cermin, titik bergeser paling jauh 8,3e-13 m |
| Atribut per face | Tetap ada setelah simpan dan buka, geser, Push/Pull, cermin, dan undo (6 dari 6 face). Setelah union, face dari solid yang punya atribut tetap membawanya |
| Boolean jauh dari pusat | Boolean pada solid berputar 10 km dari pusat sekarang berhasil; di v1.3.1 ditolak. Batas `KERNEL_FRAME_BOUND_M` bisa ditinjau lagi, tetapi tidak perlu diubah untuk v0.5 |
| `hlr` dan `pdfwrite` | API publiknya sama dengan v1.3.1. Test bawaan Hew lolos di v1.5.2 |
| Scene | Ada dua isian baru, `transition_s` dan `delay_s` |
| Bidang potong | `SectionPlaneState` tidak berubah |

## Berkas

Diuji dengan salinan tiga proyek asli: dua proyek ptv3 dan satu proyek Bontang.

| Pemeriksaan | Hasil |
|---|---|
| Berkas v0.4 dibuka v1.5.2 | Tidak ada perbedaan pada jumlah solid dan face, volume, warna, tag, atribut, dan posisi |
| Simpan ulang dua kali | Byte sama |
| Berkas v1.5.2 dibuka v0.4 | **Ditolak semua**: `UnsupportedVersion { found: 33 }` |
| Ukuran berkas | Sekitar 3% lebih besar |
| Waktu buka | 9 sampai 13% lebih lama (sekali jalan, jadi hanya perkiraan) |

Hew menyatakan mulai v1.5.1 versi lama bisa membuka berkas dari versi yang lebih baru. Bila benar, masalah ini terjadi sekali saja. Pernyataan itu belum kami uji.

## Yang harus diubah di kode kita

Perubahan supaya kode bisa dibangun: 17 berkas, sekitar 63 baris ditambah dan 26 dihapus. Isinya hampir seluruhnya isian struct baru dan argumen tambahan (`InsertOptions`, `delete_selection`, `ImportScene.geo`, `DefRecipe.locked`, `CompoundMeta.coalesce`, `Material.pbr`, `Snap.pierced_face`, `Snap.meeting_line`, `LinkPolicy`, argumen `cages` pada ekspor mesh, dan jenis `SurfaceRef` baru).

Seluruh test mode rilis: 1.313 lolos, 5 gagal. Tidak ada kegagalan yang menunjukkan geometri salah.

| Test gagal | Sebab | Yang perlu dilakukan |
|---|---|---|
| Label jenis snap | Ada jenis baru, `OnIntersectionLine` | Tambah label dan warna, serta kunci teks di 16 bahasa |
| `far_rotated_boolean_is_refused` | Boolean itu sekarang berhasil | Ganti test menjadi pemeriksaan bahwa hasilnya benar |
| Dua test atribut atap | Hasil boolean sekarang mewarisi atribut | Hapus `roof` dan `roof_overhang` secara eksplisit |
| Subtract tanpa irisan | Sekarang ditolak dengan `NothingRemoved` | Tambah pesan sendiri |

Test yang berubah isinya memerlukan persetujuan pemilik di PR penggantian pin (AGENTS.md §14).

## Perlu diperhatikan

- Komponen yang tinggal satu salinan menjadi objek biasa di v1.5.2. Test komponen kita lolos, tetapi perilaku ini perlu dicoba di aplikasi.
- Hew sekarang punya georeferensi sendiri (`GeoReference`). Kita tetap memakai atribut `wangungis.*` supaya tidak ada dua sumber CRS.

## Belum diperiksa

Susunan tile 3D BAG asli (beberapa LOD dan `BuildingPart`) terhadap grup bangunan kita. Tidak ada berkas 3D BAG di repo, dan mengunduhnya perlu izin pemilik. Hal ini memengaruhi impor CityJSON di tahap 3, bukan keputusan pin.
