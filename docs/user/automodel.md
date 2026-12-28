# wangungis-automodel

Alat baris perintah yang membuat bangunan LOD1, LOD2, dan LOD3 dari point cloud yang sudah diklasifikasi, tanpa membuka jendela aplikasi. Jendela dan pintu pada LOD3 adalah perkiraan dari gaya fasad, bukan hasil ukur.

## Masukan

Berkas LAS atau LAZ yang:

- sudah diklasifikasi: kelas 6 untuk bangunan (wajib), kelas 2 (tanah) atau 11 (jalan) untuk tanah;
- memakai CRS terproyeksi bersatuan meter (misalnya UTM) yang tercatat di berkas sebagai kode EPSG.

## Di mana alatnya

- Arsip portabel (`.tar.gz` untuk Linux dan macOS, `.zip` untuk Windows): berkas `wangungis-automodel` di samping `wangungis`. Di macOS, hapus dulu tanda karantina: `xattr -d com.apple.quarantine wangungis-automodel`.
- Paket `.deb`: terpasang sebagai perintah `wangungis-automodel`.
- `.dmg` dan installer Windows belum memuatnya. Pakai arsip portabel.

## Masuk sekali

Build resmi hanya jalan bila pengguna komputer itu sudah masuk di aplikasi WangunGIS. Buka aplikasi, masuk, lalu jalankan alat ini. Alat hanya membaca lisensi yang disimpan aplikasi, tanpa internet. Bila lisensinya kedaluwarsa, buka aplikasi lagi saat tersambung ke internet. `--help` dan `--version` selalu jalan.

## Contoh lengkap

Ganti `survei.las` dengan berkas Anda. `kerja` adalah folder kerja yang dibuat alat, dan `hasil` adalah nama berkas keluaran tanpa ekstensi. Di Windows atau dari folder arsip, tulis jalur ke alatnya (misalnya `.\wangungis-automodel.exe` atau `./wangungis-automodel`).

```bash
wangungis-automodel segment survei.las kerja   # temukan bangunan
wangungis-automodel lod 1 kerja all            # balok
wangungis-automodel lod 2 kerja all            # atap
wangungis-automodel lod 3 kerja all            # jendela dan pintu
wangungis-automodel assemble kerja hasil       # satu proyek
```

Untuk memeriksa dan memperbaiki hasil sebelum `assemble`, ada `show`, `reshape`, `drop`, dan `keep`. `segment --footprints <berkas>` memakai tapak dari GeoJSON atau Shapefile. Semua pilihan ada di `wangungis-automodel --help`.

## Keluaran

| Berkas | Isi |
|---|---|
| `hasil.hew` | Proyek, dibuka di WangunGIS |
| `hasil.hew.pointcloud.json` | Tautan proyek ke point cloud |
| `hasil.city.json` | Bangunan dalam format CityJSON |
| `hasil.summary.json` | Ringkasan: jumlah bangunan, jendela, pintu, masalah |

Dengan `--footprints` ada tambahan `hasil.lod0.geojson` dan `hasil.hew.footprints.json`.

## Batas

- Komputer tanpa layar, seperti server, belum bisa memakai build resmi, karena masuk hanya lewat aplikasi.
- Build dari sumber tanpa pengaturan akun tidak meminta masuk: `cargo build --release -p wangungis-automodel --locked`.
