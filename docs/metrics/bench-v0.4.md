# Benchmark acuan v0.4

Dicatat 2026-12-24 dengan kode v0.4.0 (`bd88a32`), Apple M4, macOS, mesin sepi, memakai baterai (mode hemat daya mati). Cara menjalankan dan arti tiap baris: `render/SPEC.md`, bagian "Benchmark".

Lima kali jalan. Tabel memuat rentang median dan p95 terbesar, dalam milidetik.

| Ukuran | 1 juta face buatan: median | p95 terbesar | Bontang: median | p95 terbesar |
|---|---|---|---|---|
| Buka proyek | 1.018–1.032 | 1.045 | 354–358 | 393 |
| Susun mesh | 527–541 | 552 | 313–326 | 337 |
| Satu frame orbit | 5,10–5,16 | 5,71 | 2,74–2,77 | 3,20 |
| Simpan | 781–795 | 817 | – | – |
| Impor LAS, 5 juta titik | 328–334 | 350 | – | – |
| Snap pertama | 34,8–35,0 | – | 40,8–42,6 | – |
| Snap berikutnya | 0,025–0,027 | 0,047 | 0,100–0,102 | 0,222 |

Bontang adalah proyek 1.805 bangunan milik pemilik, tidak ada di repo. Berkas acuan `bench-v0.4.txt` hanya memuat proyek buatan, dari jalan ketiga.

## Membaca angka frame

Angka frame hanya mencakup gambar model di luar layar, 1920 × 1080. UI egui, panel, dan jendela tidak termasuk. Di jendela asli, proyek ptv3 pernah tercatat 11–23 ms per frame, jadi kemungkinan besar waktunya habis di luar gambar model (proyek itu belum diukur di sini). Target 16,7 ms di tahap 1 karena itu harus diukur di aplikasi, bukan hanya di benchmark ini.

## Usulan ambang regresi

**15%**, untuk median dan p95, pada mesin yang sama dan sepi. Median antar-jalan di atas berbeda paling banyak sekitar 8% (snap, karena nilainya sangat kecil) dan yang lain di bawah 5%. Bila satu baris melewati batas, ulangi sekali sebelum menganggapnya regresi.

Benchmark tidak dijalankan di CI, karena mesin GitHub berbeda-beda dan tidak punya GPU yang tetap. Dijalankan sebelum merge PR yang menyentuh render, snap, atau buka dan simpan, dan pada tiap rilis.
