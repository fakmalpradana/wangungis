# Rencana kerja v0.4 bagian 2 — jendela dan pintu

> **Untuk agen pelaksana:** pakai superpowers:subagent-driven-development, satu tugas per subagen Sonnet (effort medium). Langkah memakai checkbox `- [ ]`.

Status: **disetujui pemilik** (2026-12-22).

**Goal:** jendela dan pintu dibuat dengan satu klik pada dinding, bisa digeser, disalin, dan dihapus, lalu diekspor sebagai LOD3 bersemantik.

**Architecture:** ceruk dihitung oleh fungsi murni pada `Mesh` (modul `opening` di samping `deform`), lalu solid diganti lewat `Scene::replace_solid` yang sudah ada. Arti face disimpan sebagai material bernama tetap; `lod` yang memegang nama itu, sehingga `tools`, `io`, dan `ui` memakai satu aturan. Tool Jendela dan Pintu memakai satu state yang sama.

**Tech Stack:** Rust 2024, egui/eframe 0.37, crate Hew `kernel`/`inference`/`tessellate` rev `612c1c1`, `proptest`.

**Spec:** [`v04-openings-spec.md`](v04-openings-spec.md)

## Global Constraints
- Tidak ada paket baru di `Cargo.lock`, pin Hew tidak berubah, format berkas proyek tidak berubah.
- Tidak ada toleransi baru: `lod::MIN_SIDE_M` (1 cm), `lod::WALL_MAX_Z`, `IN_PLANE` (1 µm), grid pemeriksaan 1 µm dengan `i128`.
- Penolakan tidak mengubah apa pun: byte proyek sama, tidak ada langkah undo, redo tidak disentuh.
- Satu bukaan dibuat, digeser, diubah ukurannya, atau dihapus = satu langkah undo.
- Ukuran awal: jendela 1,2 × 1,2 m, ambang 0,9 m, kedalaman 0,10 m; pintu 0,9 × 2,1 m, ambang 0, kedalaman 0,10 m.
- Nama material tetap: `wangungis:window`, `wangungis:door`, `wangungis:wall`.
- Teks UI lewat `t()`/`tf()`; kunci baru masuk ke-16 katalog `i18n/locales/*.json` memakai istilah `i18n/GLOSSARY.md`.
- Test tidak dihapus atau dilemahkan.
- SPEC.md modul dan `CHANGELOG.md` diubah di PR yang sama dengan perilakunya.
- Subagen tidak menulis ke git.

## Review Focus
1. Kotak yang digambar tangan (tanpa `wangungis.class`) dengan jendela: diekspor sebagai `Building` LOD3, bukan `GenericCityObject` tanpa semantik. → Task 4
2. Bangunan beratap gable (`wangungis.roof`) diberi jendela: atribut atap tetap, `roofType` tetap diekspor. → Task 3 dan 4
3. Bangunan dengan bukaan diputar, dicerminkan, atau menjadi komponen yang ditempatkan miring: label tetap di face yang benar dan arah lubang benar. → Task 4
4. Push/Pull atau Boolean pada bangunan yang punya bukaan: label `Window` tidak menyebar ke face baru yang bukan jendela. → Task 1
5. Undo saat bukaan sedang terpilih atau sedang digeser: pilihan dilepas, tidak ada id basi yang dipakai. → Task 7

---

## PR dan urutan

| PR | Branch | Tugas | Basis |
|---|---|---|---|
| 1 | `feat/tools-openings` | 1, 2, 3 | `main` |
| 2 | `feat/io-lod3` | 4, 5 | PR 1 |
| 3 | `feat/ui-opening-tools` | 6 | PR 2 |
| 4 | `feat/ui-opening-select` | 7, 8 | PR 3 |

PR 1 dan 2 tidak terlihat pengguna. Setelah PR 3, jendela sudah bisa dibuat dan diekspor.

---

### Task 1: Label face

**Files:** Modify `lod/src/semantics.rs`, `tools/src/lib.rs` (`Scene::paint`), `lod/SPEC.md`, `tools/SPEC.md`. Test `lod/src/semantics.rs`, `tools/tests/tools.rs`.

**Interfaces — Produces:**
```rust
pub enum Surface { Ground, OuterCeiling, Roof, Wall, Window, Door } // urutan ini
impl Surface {
    /// Nama material yang menandai jenis ini. `None` untuk Ground, OuterCeiling, dan Roof.
    pub fn label(self) -> Option<&'static str>;
    /// Persis sama, huruf besar-kecil dibedakan.
    pub fn from_label(name: &str) -> Option<Surface>;
}
```
`cityjson_type()` memberi `"Window"` dan `"Door"`. `classify` tidak pernah mengembalikan keduanya. Pencocokan `match` yang ada di `io` dan `ui` dilengkapi agar kompilasi lulus; perilakunya diisi di Task 4 dan 5.

- [ ] Test `labels_round_trip`: `from_label(k.label())` = `k` untuk Wall, Window, Door; `"Wangungis:window"`, `""`, dan `"window"` memberi `None`.
- [ ] Test `painting_a_labelled_face_keeps_its_label`: face bermaterial `wangungis:window` dicat merah: material barunya bernama `wangungis:window` dan merah. Hapus cat (`None`): kembali ke warna bawaan label, nama tetap. Undo dan redo benar.
- [ ] Test `a_plain_face_never_takes_a_label_by_color`: palet sudah memuat `wangungis:window` berwarna X; dinding biasa dicat warna X: materialnya bukan material berlabel.
- [ ] Test `other_edits_do_not_spread_a_label` (Review Focus 4): solid dengan satu face berlabel; Push/Pull dinding di sebelahnya, Push/Pull face berlabel itu sendiri, dan Boolean gabung: jumlah face berlabel `Window` tidak bertambah. Bila Hew ternyata menyebarkannya, berhenti dan laporkan; jangan menambal di luar tugas ini.
- [ ] Jalankan `cargo test -p wangungis-lod -p wangungis-tools`: gagal.
- [ ] Implementasi. Warna bawaan: Window `#9FC5E8`, Door `#8B5E3C`, Wall `tessellate::DEFAULT_MATERIAL_RGBA`. `paint` mencari material dengan nama **dan** warna sama untuk face berlabel; untuk face lain, material berlabel dilewati.
- [ ] Test lulus; SPEC.

### Task 2: Inti ceruk

**Files:** Create `tools/src/opening.rs`. Modify `tools/src/deform.rs`. Test di `tools/src/opening.rs`.

**Interfaces — Produces:**
```rust
/// Rangka dinding: `u` mendatar, `z` tegak, `inward` ke dalam solid.
pub(crate) struct Wall { pub origin: Point3, pub u: Vec3, pub inward: Vec3 }
/// Persegi pada dinding, dalam meter pada rangka itu; `z` absolut di tile.
#[derive(Clone, Copy)]
pub(crate) struct Recess { pub u0: f64, pub u1: f64, pub z0: f64, pub z1: f64, pub depth: f64, pub notch: bool }
pub(crate) enum RecessError { NotAWall, Outside, TooClose, TooSmall, Base, NotAnOpening, Failed }
/// Solid sebagai poligon, tanpa ubahan. Diambil dari awal `deform`.
pub(crate) fn mesh_from(object: &kernel::Object) -> Result<Mesh, DeformError>;
/// Satu cangkang, tertutup, tidak bersilang, volume positif. Diambil dari akhir `deform`.
pub(crate) fn check(mesh: &Mesh) -> Result<(), DeformError>;
pub(crate) fn wall(mesh: &Mesh, face: usize) -> Result<Wall, RecessError>;
/// Face baru ditambahkan di akhir `mesh`: face belakang dulu, lalu sisi-sisinya.
pub(crate) fn cut(mesh: &Mesh, face: usize, r: &Recess) -> Result<Mesh, RecessError>;
/// Ceruk yang face belakangnya `back`: face dinding dan ukurannya.
pub(crate) fn find(mesh: &Mesh, back: usize) -> Option<(usize, Recess)>;
/// Kebalikan `cut`.
pub(crate) fn fill(mesh: &Mesh, back: usize) -> Result<Mesh, RecessError>;
```

Aturan yang mengikat:
1. **`notch`** benar hanya bila ambang tepat 0. Kalau salah, dinding mendapat lubang empat sisi. Kalau benar, tepi bawah dinding diputus dan face bawah dicoak sedalam ceruk. Tepi bawah di bawah bukaan harus satu tepi mendatar yang bertemu satu face mendatar menghadap ke bawah; selain itu `Base`.
2. **Jarak ke face lain.** Balok ceruk dilebarkan 1 cm ke semua arah, kecuali ke luar dinding dan, untuk `notch`, ke bawah: dua arah itu hanya dilebarkan `IN_PLANE`, supaya pembulatan pada dinding yang diputar tidak melewatkan face yang menempel. Bila balok itu menyentuh segitiga face lain mana pun (uji sumbu pemisah segitiga–kotak di rangka dinding), `TooClose`. Dinding itu sendiri dikecualikan, dan untuk `notch` juga face bawahnya. Aturan ini mencakup sudut, atap miring, dinding seberang, dan ceruk lain.
3. **Di dalam dinding.** Persegi harus seluruhnya di dalam batas luar dinding dan di luar lubangnya; selain itu `Outside`. Jarak 2D persegi ke setiap tepi dinding, termasuk tepi lubangnya, paling sedikit 1 cm; selain itu `TooClose`. Tepi bawah yang diputus `notch` dikecualikan.
4. **Pemeriksaan akhir** selalu lewat `check`, walaupun aturan 2 dan 3 lolos.
5. **Tegak.** Semua titik dinding harus dalam `IN_PLANE` dari satu bidang tegak. `WALL_MAX_Z` saja tidak cukup: pada dinding setinggi 10 m ia membolehkan simpangan 10 µm.
6. **`find`** hanya mengenali ceruk yang masuk ke dalam solid: normal face belakang searah normal dinding dan kedalamannya sedikitnya 1 cm ke arah `inward`. Batas depannya harus lubang dinding, atau potongan tepi bawah untuk `notch`. Ambang yang berjarak paling jauh `IN_PLANE` dari titik terendah dinding dibaca sebagai `notch`.
7. **`fill`** membuang titik yang ditambahkan `cut`, sehingga dinding dan face bawah kembali ke daftar titik semula.

- [ ] Test unit pada kotak 10×8×6:
  - Jendela bawaan di tengah dinding: 11 face (6 + 5), dinding punya satu lubang, volume 480 − 0,144.
  - Pintu bawaan: 10 face (6 + 4), dinding 8 titik, face bawah 8 titik, volume 480 − 0,189.
  - Dua pintu dan empat jendela pada satu dinding: satu cangkang tertutup.
  - Jendela pada dinding gable (segi lima) tepat di bawah lereng: diterima pada jarak 2 cm, `TooClose` pada 5 mm.
  - Kedalaman 7,995 pada kotak sedalam 8: `TooClose`. Lebar 5 mm: `TooSmall`. Atap: `NotAWall`.
  - Ambang 0 pada dinding yang berdiri di atas teras: `Base`.
  - Prisma L yang diputar 37°, jendela 5 mm dari sudut dalam: `TooClose`. Hal yang sama untuk dua dinding sebidang yang dipisah garis, 5 mm dari garisnya.
  - Pintu 5 mm dari dinding lantai bawah yang menempel di sisi bawah bagian menjorok: `TooClose`.
  - Face belakang yang ditarik keluar melewati bidang dinding: `find` memberi `None`.
  - NaN dan tak hingga: `Failed`.
- [ ] Test `fill_undoes_cut`: himpunan titik dan jumlah face sama persis dengan semula, untuk jendela, pintu, dan ceruk di tengah dari tiga ceruk.
- [ ] Property test `random_recesses_are_valid_or_refused`: kotak, prisma L, dan gable yang diputar sembarang sudut terhadap z; ukuran dan letak acak. `Ok` lolos `wangungis_io::val3d::check` tanpa issue dan volumenya berkurang sebesar lebar × tinggi × kedalaman (toleransi relatif 1e-9); `find` mengembalikan ukuran yang sama dalam `IN_PLANE`; `fill` mengembalikan volume awal.
- [ ] Jalankan `cargo test -p wangungis-tools opening`: gagal. Implementasi. Lulus.
- [ ] Test `deform` yang ada tetap lulus tanpa diubah.
- [ ] Neon mereview tugas ini tersendiri sebelum Task 3.

### Task 3: API `Scene`

**Files:** Modify `tools/src/opening.rs`, `tools/src/part.rs` (`move_scene` dan `repaint` dipakai bersama), `tools/src/lib.rs`, `tools/SPEC.md`, 16 katalog. Test: create `tools/tests/openings.rs`.

**Interfaces — Consumes:** Task 1 dan 2, `Scene::replace_solid`. **Produces:**
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum OpeningKind { Window, Door }
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpeningSpec { pub kind: OpeningKind, pub width: f64, pub height: f64, pub sill: f64, pub depth: f64, pub color: Option<Rgba8> }
impl OpeningSpec { pub fn new(kind: OpeningKind) -> Self; } // ukuran awal, tanpa warna
/// Berlaku sampai solidnya berubah. `at`: tengah bukaan pada bidang dinding, lokal tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpeningRef { pub tile: TileKey, pub object: ObjectId, pub back: FaceId, pub wall: FaceId, pub at: Point3, pub spec: OpeningSpec }
impl Scene {
    /// Tengah mendatar mengikuti `at`; tingginya dari `spec.sill`.
    pub fn add_opening(&mut self, tile: TileKey, object: ObjectId, wall: FaceId, at: Point3, spec: OpeningSpec) -> Result<OpeningRef, EditError>;
    /// Beberapa bukaan sama pada satu dinding, dalam SATU langkah undo; satu ditolak = semua ditolak.
    /// Ambang tiap bukaan dihitung dari `at[i].z` seperti `move_opening`, bukan dari `spec.sill`.
    pub(crate) fn add_openings(&mut self, tile: TileKey, object: ObjectId, wall: FaceId, at: &[Point3], spec: OpeningSpec) -> Result<Vec<OpeningRef>, EditError>;
    /// Dinding yang sama. Ambang ikut `at.z`; sejauh paling banyak `IN_PLANE` dari titik terendah dinding dianggap tepat 0.
    pub fn move_opening(&mut self, o: &OpeningRef, at: Point3) -> Result<OpeningRef, EditError>;
    pub fn remove_opening(&mut self, o: &OpeningRef) -> Result<(), EditError>;
    pub fn opening_at(&self, hit: &FaceHit) -> Option<OpeningRef>;
}
```
Kunci baru: `error.opening_wall`, `error.opening_outside`, `error.opening_close`, `error.opening_small`, `error.opening_base`, `error.opening_changed`, `error.opening_in_component`, `error.roof_has_openings`.

- [ ] Test:
  - `a_house_with_four_windows_and_a_door`: satu solid tertutup; volume tepat; hapus kelimanya: jumlah face dan volume seperti kotak awal.
  - `one_undo_per_opening`: tambah, geser, hapus masing-masing satu langkah; undo memberi byte proyek yang sama (palet material dikecualikan, karena Hew tidak membatalkan penambahan palet).
  - `looks_and_attributes_survive`: cat dinding, nama, tag, atribut termasuk `wangungis.roof` (Review Focus 2), dan bukaan lain tetap. Sisi ceruk memakai warna dinding.
  - `labels_survive`: pindah, putar, salin, grup, komponen, simpan dan buka: `opening_at` tetap mengenali. Skala tidak seragam tetap dikenali; ceruk yang dimiringkan tidak.
  - `inside_an_open_group`: berhasil dan tetap anggota. `inside_an_open_component`: `error.opening_in_component`.
  - `a_changed_opening_is_refused`: face belakang digeser miring dengan `move_part`: `opening_at` = `None`; `remove_opening` dan `move_opening` dengan ref yang menunjuk objek dan face **baru**: `error.opening_changed`, byte sama. Ref lama yang basi diuji terpisah.
  - `a_curved_wall_is_refused`: sisi silinder dan prisma bertepi halus: `error.opening_wall`; tanda lengkungnya tetap. Pemeriksaan di `Scene`, karena `Mesh` tidak membawa tanda itu.
  - `a_door_slides_on_a_raised_wall`: bangunan dengan dasar di z = 0,2 dan z = 0,3; pintu digeser 1 m mendatar: diterima dan tetap `notch`.
  - `a_batch_is_one_step`: tiga bukaan lewat `add_openings`, satu undo; satu tidak muat: byte sama dan redo tetap.
  - `refusals_change_nothing`: tiap `RecessError`, luar tile, ref basi; redo yang ada tetap ada.
  - `the_roof_tool_says_why`: `apply_roof` pada bangunan dengan bukaan: `error.roof_has_openings`; test atap yang ada lulus tanpa diubah.
- [ ] Property test `random_edits_keep_the_solid_valid`: 64 langkah acak tambah, geser, hapus, `move_part`; solid selalu lolos `val3d::check`; undo semua mengembalikan geometri awal.
- [ ] Implementasi. `add_opening` menghitung z tengah dari `spec.sill`, lalu memanggil `add_openings` dengan satu titik. `move_opening` = `fill` lalu `cut` pada `Mesh` yang sama, dengan satu `replace_solid`. Penghapusan atribut `roof` di `move_scene` menjadi pilihan pemanggil.
- [ ] Gerbang; PR 1.

### Task 4: Ekspor CityJSON LOD3 dan Info entitas

**Files:** Modify `io/src/cityjson.rs`, `ui/src/footprint.rs` (`surface_counts`), `io/SPEC.md`, `ui/SPEC.md`, 16 katalog. Test `io/tests/cityjson.rs`.

**Interfaces — Consumes:** `Surface::from_label`, `Scene::add_opening`. **Produces:** `PObject.kinds[n]` memuat `Window` atau `Door`; `PObject.lod` = 3 dan `PObject.building` = `true` bila ada. `Raw` mendapat label per face, sejajar dengan `faces`.

- [ ] Test `openings_make_a_lod3_building`: rumah 4 jendela 1 pintu di kotak **tanpa** `class`: `"Building"`, `"lod": "3"`, 4 permukaan `Window`, 1 `Door`, semuanya ber-`parent` ke `WallSurface` yang `children`-nya memuat mereka. Semua sisi ceruk `WallSurface`; tidak ada `RoofSurface` selain atap, tidak ada `GroundSurface` selain face bawah.
- [ ] Test `neighbours_keep_their_lod`: bangunan LOD1, LOD2, dan generik di berkas yang sama byte-identik dengan keluaran sebelum PR ini.
- [ ] Test `a_gable_house_with_a_window_keeps_its_roof_type`.
- [ ] Test `posed_openings`: diputar, dicerminkan, dan sebagai instance komponen (Review Focus 3).
- [ ] Test `overhang_and_openings`: atap bertritisan: sisi bawah tritisan tetap `OuterCeilingSurface`, sisi atas ceruk tetap `WallSurface`.
- [ ] Tambahkan dua contoh di `samples()`: `lod3-house` (kotak, 4 jendela, 1 pintu) dan `lod3-gable`. Jalankan `cjval` dan `val3dity` lewat `scripts/validate_lod.py --generated`: lulus.
- [ ] Implementasi: label mengalahkan `classify`; satu entri `surfaces` per face `Window`/`Door`, satu per jenis untuk lainnya. Bila tidak ada face `Wall`, `parent` tidak ditulis.
- [ ] Info entitas menampilkan jumlah jendela dan pintu bila ada; bila tidak, barisnya seperti sekarang.

### Task 5: Ekspor CityGML LOD3

**Files:** Modify `io/src/citygml.rs`, `io/SPEC.md`, `CHANGELOG.md`. Test `io/tests/citygml.rs` dan test unit di berkas.

- [ ] Test `lod3_order_and_openings`: `bldg:boundedBy` sebelum `bldg:lod3Solid`; `WallSurface` memuat `lod3MultiSurface` lalu 5 `bldg:opening`; setiap `xlink:href` di `lod3Solid` menunjuk satu poligon yang ada, dan setiap poligon ditunjuk tepat sekali; geometri sama dengan CityJSON.
- [ ] Test `without_a_wall_face`: bukaan tetap ditulis di dalam `WallSurface` tanpa `lod3MultiSurface`.
- [ ] Test LOD1 dan LOD2 yang ada tetap lulus. `an_unknown_lod_is_written_as_lod_1` memakai LOD 3 sebagai contoh tidak dikenal; nilai 3 dikeluarkan dari daftarnya, 0 dan 9 tetap. Perubahan ini ditulis di badan PR.
- [ ] Implementasi: `building_lod2` menjadi fungsi berparameter LOD.
- [ ] `python scripts/validate_citygml.py` pada contoh Task 4: lulus.
- [ ] Gerbang; PR 2.

### Task 6: Tool Jendela dan Pintu

**Files:** Modify `tools/src/tool.rs`, `tools/src/vcb.rs`, `ui/src/main.rs` (`TOOLS` 19 → 21, ditambah di akhir), `ui/src/toolbar.rs` (`Group::Building`), `ui/src/icons.rs`, SPEC `tools` dan `ui`, 16 katalog, `CHANGELOG.md`, `docs/user/uji-asap.md`. Test `tools/tests/openings.rs`, `ui/src/smoke.rs`.

**Interfaces — Produces:**
```rust
/// 2 sampai 4 panjang dipisah `;` atau `x`: lebar, tinggi, ambang, kedalaman.
pub fn parse_opening(text: &str, bare: Unit) -> Option<Vec<f64>>; // vcb.rs
impl Tool { pub fn window(aperture: f64) -> Self; pub fn door(aperture: f64) -> Self; }
```

- [ ] Test:
  - `hover_shows_the_opening`: `preview().lines` memuat empat garis persegi pada bidang dinding; di atas atap atau di luar dinding tidak ada garis, dan `hint()` menyebut alasannya.
  - `clicks_make_a_row_of_windows`: tiga klik, tiga jendela, tiga langkah undo.
  - `typing_resizes_the_last_one`: setelah klik, `1,5;1,2;0,9;0,15` mengubah bukaan itu; satu undo menghapusnya. Tidak muat: ditolak, bukaan dan undo tetap. Sebelum klik pertama: berlaku untuk bukaan berikutnya. `Esc` mengakhiri hubungan dengan bukaan terakhir.
  - `the_size_is_remembered`: ganti tool lalu kembali; ukuran terakhir tetap, jendela dan pintu terpisah.
  - `it_snaps`: tengah dinding, sisi tegak bukaan lain, dan titik yang ada, semuanya mendatar saja. Tinggi selalu dari ambang yang diketik, jadi pintu tidak terangkat saat kursor melewati ambang jendela.
  - `undo_between_click_and_typing`: ketikan tidak menyentuh bukaan yang sudah tidak ada.
- [ ] Smoke test `a_window_through_the_app`: kotak, tool Jendela dari toolbar, klik dinding, ketik ukuran, Enter; ekspor CityJSON memuat satu `Window`.
- [ ] Implementasi. Mengubah ukuran memakai pola `respace_copy`: undo, buat lagi, redo bila gagal. Ukuran disimpan di `App` selama aplikasi terbuka. Dua ikon digambar sendiri.
- [ ] Langkah baru di `uji-asap.md`; gerbang; gambar hasil dilihat sendiri; PR 3.

### Task 7: Pilih, hapus, geser, salin

**Files:** Modify `tools/src/tool.rs` (`State::Select`, `State::Move`), `ui/src/main.rs` (`delete_picked`, Info entitas), SPEC, 16 katalog. Test `tools/tests/openings.rs`, `ui/src/smoke.rs`.

**Interfaces — Produces:** `Tool::selected_opening(&self) -> Option<OpeningRef>`; `carry_selection` membawanya ke Move.

- [ ] Test:
  - `the_back_face_selects_the_opening`: klik face belakang memilih bukaan (garis luarnya ceruk); klik sisi ceruk atau dinding memilih solid. Shift+klik pada bukaan memilih solid, supaya seleksi banyak tidak berubah.
  - `delete_closes_the_wall` dan `move_slides_on_the_wall`: geser bebas pada bidang dinding, gerak ke arah normal diabaikan; ketik jarak; snap ke ambang dan sisi bukaan lain; ditolak bila keluar atau terlalu dekat.
  - `c_copies_the_opening`: ukuran dan warna sama, dinding yang sama, mendatar maupun tegak (jendela lantai 1 disalin naik 3 m); `3x` membuat deret lewat `add_openings`, lalu `4x` menggantikannya; masing-masing tetap satu langkah undo. Deret yang tidak muat ditolak utuh dan salinan pertama tetap ada.
  - `undo_drops_a_stale_opening` (Review Focus 5): undo saat terpilih dan saat digeser.
  - `move_without_a_selection_still_takes_the_face`: M langsung pada face belakang tetap menggeser face, seperti PR 100.
- [ ] Smoke test `delete_a_window_through_the_app` dengan tombol Delete.
- [ ] Info entitas untuk bukaan terpilih: jenis, lebar, tinggi, ambang, kedalaman (baca saja).

### Task 8: Penutup

**Files:** Modify `docs/user/uji-asap.md`, `docs/plan/feature-matrix.md` (#76), `docs/plan/roadmap.md`, `README.md` bila menyebut batas LOD, `CHANGELOG.md`; create log sesi.

- [ ] `uji-asap.md`: rumah 1 pintu 4 jendela dari nol sampai ekspor; bagian "yang diketahui belum ada" tidak lagi menyebut "hanya LOD1 dan LOD2".
- [ ] `/ponytail-review` atas seluruh rangkaian; Neon mereview seluruh diff `main..PR 4`.
- [ ] Gerbang; PR 4.

---

## Cara kerja
Untuk setiap tugas:
1. **Opus** membuat branch dan brief (tugas, bagian spec, SPEC modul, Global Constraints).
2. **Sonnet** (`effort: medium`) menulis test dan kode, tanpa menulis ke git.
3. **Opus** membaca diff dan menjalankan gerbang AGENTS.md §9 sendiri. Debug dan release dijalankan bersamaan.
4. **Gemini Neon (High)** mereview diff secara read-only, sesuai `CLAUDE.md`.
5. **Opus** memutuskan tiap temuan. Yang valid diperbaiki dengan test regresi, lalu direview sekali lagi. Temuan high atau medium yang belum beres menahan PR.
6. **Opus** commit, push branch, dan membuka PR. CI dicek sekali per PR.

Aturan berhenti:
- Gagal pada masalah yang sama tiga kali: tugas ditandai tertahan beserta buktinya, lalu lanjut hanya ke tugas yang tidak bergantung padanya.
- Butuh dependensi, toleransi, format berkas, pin Hew, API publik, atau penghapusan test di luar rencana ini: berhenti di tugas itu dan tulis pertanyaannya.

**Yang tidak dilakukan tanpa izin:** merge ke `main`, tag atau rilis, menghapus branch, force push, menyentuh `~/.wangungis` pemilik.
