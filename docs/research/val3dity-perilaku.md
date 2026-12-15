# Perilaku val3dity 2.7.0 (diuji 2026-12-14)

Diuji langsung dengan CLI `val3dity 2.7.0` (Homebrew) pada berkas CityJSON kecil buatan sendiri, grid 1 mm, kubus 1 m. Ini pengamatan, bukan dokumentasi resmi.

| Kasus | Hasil val3dity |
|---|---|
| Kubus benar | valid |
| Satu titik berulang berurutan di face atas | `102` pada face itu saja |
| Satu face (atas) dibalik | `303` (dua face) dan `307` (dua face lain); id face yang dilaporkan bukan hanya face yang dibalik |
| Face dibalik + ring 2 titik di face lain | hanya `101`; pemeriksaan shell tidak dijalankan bila ada error ring/poligon |
| Satu face hilang | `302` tanpa id face |
| Satu sudut face atas diangkat d mm (sisi dipecah segitiga) | valid sampai d = 39; `203` mulai d = 40, info "distance to fitted plane: 0.010004 (tolerance=0.01)" |

Kesimpulan untuk M4:
- Hierarkis: error tingkat ring/poligon (1xx, 2xx) menghentikan pemeriksaan tingkat shell (3xx) untuk primitif itu.
- `203` memakai jarak maksimum titik ke bidang hasil fitting kuadrat terkecil (bidang ortogonal, mis. PCA), bukan bidang Newell lewat titik pertama. Batasnya `> 0.01` m.
- Untuk face terbalik, val3dity bisa memberi `303` dan `307` sekaligus, dengan id face yang tidak mudah ditiru. Perbandingan dengan CLI sebaiknya pada tingkat himpunan kode per solid, bukan id face.
- Default: `snap_tol 0.001`, `planarity_d2p_tol 0.01`, `planarity_n_tol 20°`, `overlap_tol 0`.

## Fixture M4 (diuji 2026-12-14, val3dity 2.7.0)
Sebelas fixture di `tests/fixtures/lod/invalid` (kubus 10 m, grid 1 mm) lolos `scripts/validate_lod.py`; tiap berkas dilaporkan val3dity dengan tepat satu kode, yaitu kode pada nama berkas:
- `101` ring dua titik; `102` indeks titik berulang berurutan; `104` ring dasi kupu-kupu (4,6,5,7); `203` tutup pelana, sudut berseberangan +15 mm dan -15 mm (sisi tetap datar karena hanya z yang berubah); `206` lubang jauh di luar ring luar; `208` lubang searah ring luar; `301` tiga segitiga; `302` satu face hilang; `303` dua kubus berbagi satu rusuk tegak (14 simpul, satu shell); `305` dua kubus terpisah dalam satu shell.
- Kejutan: fixture `307` yang ada (satu face dibalik) dilaporkan hanya `307`, bukan `303` + `307`, jadi perilaku itu bergantung pada letak face yang dibalik. Pemeriksa kita memberi `307` untuk fixture itu juga.
- Lubang di luar ring luar (206) dan lubang searah (208) dilaporkan val3dity tanpa kode shell tambahan, sesuai hierarki.
- Pemeriksa `check` tidak diadu dengan val3dity pada ambang `203` tepat 10 mm: val3dity melaporkan 10,004 mm untuk sudut terangkat 40 mm, sedangkan kuadrat terkecil ortogonal murni memberi sedikit di bawah 10 mm. Selisih beberapa mikrometer di batas dianggap tidak penting.
- `201`: prisma U (ring luar cekung, delapan simpul) dengan satu lubang persegi panjang yang jembatani takik; tepi lubang memotong dua tepi takik, semua simpul lubang di dalam kedua lengan. val3dity melaporkan tepat `201`, tanpa `206`.
- Dua kubus yang hanya bersentuhan di satu simpul (satu shell, 15 simpul) dilaporkan val3dity hanya `303`, bukan `305`. Pemeriksa kita berhenti pada kode shell pertama menurut urutan 301, 302, 303, 305, 307 dan memberi hasil yang sama.
- Lubang segitiga yang titik-titiknya semua di batas ring luar U (dua sudut atas takik dan satu titik di lantai takik), tepi atasnya melintang di atas takik terbuka: val3dity melaporkan tepat `206`, bukan `201`. Pemeriksa kita memberi `206` dengan menguji titik tengah tiap tepi lubang selain simpulnya.
- Kubus dengan penyok piramida ke dalam pada tutup atas, lubang segitiganya menyentuh tepi atas depan di satu simpul `v` (apeks di dalam solid): val3dity menyatakan valid. Pemeriksa kita juga: di `v` tutup atas punya dua sektor yang tersambung ke dinding penyok dan muka depan, satu kipas.
- Terowongan segitiga yang mulutnya menyentuh tepi bawah depan di `v` dan keluar di tepi bawah belakang (tepi terowongan `v`-`v'` terletak pada bidang muka bawah): val3dity melaporkan `303`. Secara kombinatorik simpul `v` satu kipas bagi kita, jadi pemeriksa kita tidak melaporkan apa pun; cacat sebenarnya adalah geometri (tepi terowongan di bidang muka bawah), yang termasuk 306 dan di luar cakupan. Tes lamanya diganti dengan dua tes sintetis yang menguji apa yang diklaimnya.
- Lubang yang tepinya lewat tepat melalui dua simpul takik ring luar cekung (luar (0,0),(12,0),(12,12),(9,10),(8,8),(7,10),(0,12), lubang (1,10),(11,10),(6,2), dalam mm x 1000): val3dity melaporkan `201` saja. Kita juga: tepi dipotong pada simpul yang dilaluinya, dan ring yang dilewati dengan dua tepi di dua sisi dihitung memotong; saat ada 201, 206 tidak dilaporkan.
- Lubang di dalam lubang lain (luar persegi 0..10 m, lubang (2,2)-(8,8) dan (4,4)-(6,6)): val3dity melaporkan `207` saja; fixture `207-nested-holes`. Dua lubang yang tepi satunya menembus isi yang lain dan hanya bertemu di simpul bersama (berlian (5,2),(2,5),(5,8),(8,5) dan segitiga (2,5),(5,9),(8,5)): `201` saja.
- Ring lawan ring (2026-12-15, val3dity 2.7.0, prisma dengan satu face atas berlubang): lubang `(25,5),(20,10),(15,18),(10,10),(5,5)` pada luar U (takik di x 10..20, lantai y = 10) menyentuh dua sudut lantai takik lalu masuk ke takik: `201`. Lubang `(2,2),(4,7),(7,4)` di dalam lubang `(2,2),(2,8),(8,8),(8,2)` dan menyentuhnya di satu simpul: `207`. Palang `(8,22),(8,24),(32,24),(32,22)` melintasi takik lubang berbentuk U: `201` saja, tanpa `207`. Lubang yang menjorok keluar dari luar dengan lubang lain di dalamnya: `201` saja (206 dan 207 tidak ikut). Dua lubang yang berbagi satu tepi utuh: `201`.
