# Rencana kerja v0.4 bagian 1 — toolbar, grouping, Move titik/garis/face

> **Untuk agen pelaksana:** pakai superpowers:subagent-driven-development, satu tugas per subagen Sonnet (effort medium). Langkah memakai checkbox `- [ ]`.

Status: **usulan, menunggu persetujuan pemilik** (2026-12-21).

**Goal:** toolbar yang bisa digeser dan disusun, grouping yang mudah, dan Move pada titik, garis, dan face.

**Architecture:** toolbar menjadi modul UI sendiri dengan model susunan murni yang bisa dites tanpa GPU. Seleksi kotak dan Move bagian ditambahkan di `tools`; UI hanya meneruskan input. Solid yang berubah bentuk dibangun ulang lewat `Document::ingest`, pola yang sama dengan `Scene::apply_roof`, setelah lolos pemeriksaan eksak kita sendiri.

**Tech Stack:** Rust 2024, egui/eframe 0.37, crate Hew `kernel`/`inference`/`tessellate` rev `612c1c1`, `proptest`.

**Spec:** [`v04-modeling-ux-spec.md`](v04-modeling-ux-spec.md)

## Global Constraints
- Tidak ada paket baru di `Cargo.lock`, pin Hew tidak berubah, format berkas proyek tidak berubah.
- Tidak ada toleransi baru: `IN_PLANE` (1e-6 m), `kernel::tol::IMPORT_PLANE_DIST` (1e-3 m), grid pemeriksaan 1 µm dengan `i128`.
- Penolakan tidak mengubah apa pun: byte proyek sama, tidak ada langkah undo, redo tidak disentuh.
- Satu gestur = satu langkah undo proyek.
- Teks UI lewat `t()`/`tf()`; kunci baru masuk ke-16 katalog `i18n/locales/*.json` memakai istilah `i18n/GLOSSARY.md`.
- Test tidak dihapus atau dilemahkan. Test Move lama boleh memilih dulu sebelum memindah; assert hasil tetap.
- SPEC.md modul dan `CHANGELOG.md` diubah di PR yang sama dengan perilakunya.
- Subagen tidak menulis ke git.

## Review Focus
1. Berkas `~/.wangungis/toolbar` rusak atau dari versi lain: semua tombol tetap ada. → Task 2
2. Menyeret kotak atau pegangan toolbar lalu melepas di luar window: tidak ada seleksi atau susunan yang tersangkut. → Task 2 dan 4
3. Move face pada dinding berlubang (hasil Push/Pull tembus): lubang tetap, atau ditolak utuh. → Task 6
4. Move pada solid ber-cat dan beratribut di dalam grup yang terbuka: cat, atribut, dan keanggotaan grup tetap. → Task 7
5. Undo saat bagian sedang digeser: gestur batal, tidak ada id basi yang dipakai. → Task 8

---

## PR dan urutan

| PR | Branch | Tugas | Basis |
|---|---|---|---|
| 1 | `fix/ui-toolbar-overflow` | 1 | `main` |
| 2 | `feat/ui-toolbar-layout` | 2 | PR 1 |
| 3 | `feat/tools-grouping` | 3, 4 | PR 2 |
| 4 | `feat/tools-move-sketch-parts` | 5 | PR 3 |
| 5 | `feat/tools-move-solid-parts` | 6, 7, 8 | PR 4 |

PR bertumpuk karena semuanya menyentuh `ui/src/main.rs` dan katalog bahasa. PR 1 berdiri sendiri supaya bisa ikut `v0.3.0-rc.2`.

---

### Task 1: Toolbar bisa digeser

**Files:** Create `ui/src/toolbar.rs`. Modify `ui/src/main.rs` (`icon_button`, panel `"toolbar"`), `ui/SPEC.md`, `CHANGELOG.md`. Test `ui/src/smoke.rs`.

**Interfaces — Produces:**
```rust
pub enum Group { Select, Draw, Modify, Building, Cloud, History, Group, View }
impl Group { pub const ALL: [Group; 8]; pub fn id(self) -> &'static str; }
/// Indeks ke TOOLS untuk grup ini, dalam urutan spec.
pub fn tools_of(g: Group) -> Vec<usize>;
impl App { fn toolbar(&mut self, ui: &mut egui::Ui); fn toolbar_group(&mut self, ui: &mut egui::Ui, g: Group); }
```
`TOOLS` tidak diubah urutannya: menu dan `Action::Tool(i)` memakainya.

- [ ] Test unit `every_tool_is_in_exactly_one_group`: gabungan `tools_of` atas `Group::ALL` = `0..TOOLS.len()`, tanpa duplikat.
- [ ] Smoke test `a_narrow_window_scrolls_the_toolbar`: layar 500×600; tombol Iso awalnya di luar layar; setelah event roda vertikal di atas toolbar beberapa kali, rect Iso seluruhnya di dalam layar dan kliknya mengubah kamera. Pada 1280×800 ulangi untuk tombol terakhir. Toolbar tetap setinggi satu baris.
- [ ] Jalankan `WANGUNGIS_REQUIRE_GPU=1 cargo test -p wangungis toolbar`: gagal.
- [ ] Implementasi: satu baris `ui.horizontal` di dalam `egui::ScrollArea::horizontal()` dengan `always_scroll_the_only_direction = true` hanya di `Ui` itu. Isi tombol dipindah dari `shell` tanpa mengubah aksinya, dengan urutan kategori dari spec.
- [ ] Test lulus; SPEC dan CHANGELOG; gerbang; PR 1.

### Task 2: Susunan toolbar

**Files:** Modify `ui/src/toolbar.rs`, `ui/src/main.rs` (field `toolbar: Layout`, `toolbar_file: Option<PathBuf>` dari `user_file("toolbar")`), `ui/src/menu.rs` (`Action::ResetToolbar` di Tampilan), 16 katalog, `ui/SPEC.md`, `CHANGELOG.md`.

**Interfaces — Produces:**
```rust
pub const MAX_ROWS: usize = 3;
#[derive(Clone, Debug, PartialEq)] pub struct Layout { rows: Vec<Vec<Group>> }
impl Default for Layout { /* satu baris, Group::ALL */ }
impl Layout {
    pub fn parse(text: &str) -> Self;
    pub fn to_text(&self) -> String;
    pub fn rows(&self) -> &[Vec<Group>];
    /// `at` dihitung sebelum `g` diambil dari tempat lamanya. `row == rows().len()` = baris baru.
    /// Baris kosong dibuang. Di luar batas atau melebihi MAX_ROWS: tidak berubah.
    pub fn move_to(&mut self, g: Group, row: usize, at: usize);
}
```
Kunci i18n: `toolbar.group_select`, `_draw`, `_modify`, `_building`, `_cloud`, `_history`, `_group`, `_view` (tooltip pegangan), `toolbar.to_row` (`{0}`), `toolbar.new_row`, `toolbar.reset`, `error.toolbar_not_saved` (`{0}`).

- [ ] Test unit:
  - `parse("")` dan `parse("xx yy")` = `Default`.
  - `parse("view draw draw\nxx cloud")`: baris 0 = View, Draw; baris 1 = Cloud, lalu Select, Modify, Building, History, Group.
  - Lima baris masukan menghasilkan 3 baris.
  - Property test: teks acak apa pun memberi tiap grup tepat satu kali dan 1–3 baris; `parse(to_text(x)) == x`; `move_to` acak menjaga hal yang sama.
  - `move_to(Draw, 0, 0)` dari bawaan: Draw, Select, Modify, ...; `move_to(Select, 0, 2)`: Draw, Select, Modify, ...
- [ ] Smoke test `a_toolbar_group_moves_to_a_new_row`: seret pegangan Tampilan ke area baris baru; `rows().len() == 2`, berkas sementara berisi susunan itu, dan `App` baru yang membacanya memakai dua baris. Menu Reset mengembalikan satu baris.
- [ ] Smoke test `a_toolbar_drag_dropped_outside_changes_nothing`: lepas di atas viewport dan di luar layar; susunan sama dan tidak ada payload tersisa di frame berikutnya.
- [ ] Implementasi: pegangan 8×30 px bersense drag dengan `dnd_set_drag_payload(Group)`; titik jatuh dihitung dari tengah tiap grup di baris; menu klik kanan dari spec. Tiap baris punya `ScrollArea` dengan id sendiri. Tulis berkas dengan pola `set_unit`.
- [ ] Test lulus; gerbang; tiga gambar `WANGUNGIS_UI_SHOT` (1280, 500, tiga baris) dilihat sendiri; PR 2.

### Task 3: Seleksi dan grup di `tools`

**Files:** Modify `tools/src/lib.rs`, `tools/src/tool.rs`, `tools/SPEC.md`, 16 katalog. Test `tools/tests/select.rs` (baru).

**Interfaces — Produces:**
```rust
/// Setengah ruang: titik di bidang dan normal ke arah dalam, lokal proyek.
pub type HalfSpace = (Point3, Vec3);
impl Scene {
    /// Node dalam lingkup dan terlihat. `crossing`: cukup satu tepi yang masuk; jika tidak, semua titik di dalam.
    pub fn nodes_in(&self, volume: &[HalfSpace], crossing: bool) -> BTreeMap<TileKey, Vec<NodeId>>;
    pub fn group(&mut self, tile: TileKey, nodes: &[NodeId]) -> Result<NodeId, EditError>;
    pub fn make_component(&mut self, tile: TileKey, nodes: &[NodeId]) -> Result<NodeId, EditError>;
}
impl Tool {
    /// Hanya untuk Select. `true`: objek di tile lain tidak ikut.
    pub fn pick_box(&mut self, scene: &Scene, volume: &[HalfSpace], crossing: bool, add: bool) -> bool;
}
```
Kunci: `error.pick_one_tile`, `error.group_drawing`, `status.box_one_tile`.

- [ ] Test:
  - `window_takes_only_what_is_inside`: dua kotak, volume memuat satu penuh dan memotong yang lain: window 1, crossing 2.
  - `a_long_edge_through_the_box_counts_as_crossing`: tepi menembus volume tanpa titik ujung di dalamnya.
  - `hidden_and_out_of_scope_nodes_are_left_out`: tag tersembunyi, node tersembunyi, dan luar sesi grup.
  - `a_box_over_two_tiles_takes_the_fuller_one`: 2 dan 1 objek; hasil 2, nilai balik `true`; seri memakai kunci terkecil; `add` mempertahankan tile lama.
  - `shift_click_in_another_tile_keeps_the_selection`: `Err(Unsupported("error.pick_one_tile"))`, `picked_nodes()` tetap.
  - `a_new_group_is_returned`: id = satu-satunya node puncak; satu undo.
- [ ] Implementasi: potong ruas garis terhadap setengah ruang (Cyrus–Beck). Titik dan tepi diambil langsung, bukan lewat `movable_lines`, yang memotong di 5.000 garis. Kotak yang seluruhnya di tengah satu face tanpa menyentuh tepi tidak memilih apa pun; beri komentar `ponytail:`.
- [ ] Test lulus; SPEC diperbarui.

### Task 4: Grouping di UI

**Files:** Modify `ui/src/main.rs` (`pointer_input`, `on_picked`), `ui/src/menu.rs`, `ui/src/camera.rs`, `ui/src/smoke.rs`, `ui/SPEC.md`, `CHANGELOG.md`, 16 katalog.

**Interfaces — Consumes:** Task 3. **Produces:** `Orbit::box_volume(&self, a: egui::Pos2, b: egui::Pos2, size: egui::Vec2) -> [HalfSpace; 5]` (empat sisi dan bidang mata; posisi relatif terhadap viewport); `Action::{Group, MakeComponent, Dissolve}`.

- [ ] Test unit `box_volume_holds_the_rays_inside_it`: titik di sinar dalam kotak lolos semua setengah ruang, titik di sinar luar dan di belakang mata tidak; urutan sudut a/b tidak berpengaruh.
- [ ] Smoke test `box_select_group_and_move`: dua kotak, seret kiri ke kanan, Cmd+G; satu grup dan `picked_nodes()` berisi grup itu; Cmd+Shift+G mengembalikan dua objek.
- [ ] Smoke test `box_direction_and_modifiers`: kanan ke kiri mengambil yang tersentuh; Shift menambah; Alt+seret mengorbit dan tidak memilih; Esc saat menyeret dan lepas di luar window membatalkan tanpa mengubah seleksi.
- [ ] Smoke test `grouping_a_drawing_says_why`: region terpilih, klik Grup; `error` = `t("error.group_drawing")`.
- [ ] Implementasi: kotak digambar painter egui (garis penuh untuk window, putus-putus untuk crossing). `on_picked` menerima `Option<NodeId>` untuk dipilih setelah edit lewat `Tool::pick_node`.
- [ ] Gerbang; PR 3.

### Task 5: Move pada gambar 2D

**Files:** Create `tools/src/part.rs`. Modify `tools/src/lib.rs`, `tools/src/tool.rs` (`State::Move`, `Moving`, `carry_selection`), `ui/src/main.rs` (`switch_tool`), SPEC, CHANGELOG, katalog. Test `tools/tests/parts.rs` (baru).

**Interfaces — Produces:**
```rust
#[derive(Debug, Clone, PartialEq)]
pub enum PartOwner { Solid(ObjectId), Sketch(SketchId) }
#[derive(Debug, Clone, PartialEq)]
pub enum PartKind { Point, Edge, Face }
/// Titik lokal tile, bukan id: id berubah setelah edit.
#[derive(Debug, Clone, PartialEq)]
pub struct PartRef { pub tile: TileKey, pub owner: PartOwner, pub kind: PartKind, pub points: Vec<Point3> }
impl Scene {
    pub fn part_at(&self, hit: &Hit) -> Option<PartRef>;
    /// Garis bagian itu dan garis yang melekat, setelah digeser `delta`; lokal proyek.
    pub fn part_lines(&self, p: &PartRef, delta: Vec3) -> Vec<(Point3, Point3)>;
    pub fn move_part(&mut self, p: &PartRef, delta: Vec3) -> Result<(), EditError>;
    pub fn transform_nodes(&mut self, tile: TileKey, nodes: &[NodeId], t: &Transform) -> Result<(), EditError>;
}
```
Di `tool.rs`: `enum Grab { Whole(Movable), Nodes(TileKey, Vec<NodeId>), Part(PartRef) }` menggantikan `Moving.what`. `Moving` menyimpan `Hit` awal supaya `ToggleCopy` bisa mengganti `Part` menjadi `Whole`. Kunci: `error.part_off_plane`, `tool.hint.move_point`, `tool.hint.move_edge`, `tool.hint.move_face`, `tool.hint.move_picked`.

- [ ] Test (persegi 4×3 di tanah):
  - `a_corner_moves_and_its_lines_follow`: sudut (4,3) digeser (1,1,0): satu region, luas 15,5 m²; satu undo mengembalikan byte.
  - `an_edge_moves_with_its_neighbours`: sisi x=4 digeser (2,0,0): luas 18.
  - `an_edge_moved_by_its_own_length`: sisi bawah digeser (4,0,0) tidak gagal karena keadaan antara.
  - `a_region_moves_but_its_neighbour_only_stretches`: dua persegi berbagi sisi.
  - `a_drawing_part_stays_on_its_plane`: delta ber-z diproyeksikan ke bidang; delta murni z ditolak `error.part_off_plane`.
  - `a_line_shrunk_to_a_point_is_refused`: byte sama.
  - `picked_solids_move_together`: dua node terpilih di Select, ganti ke Move, satu langkah undo.
  - `copy_mode_takes_the_whole_thing`: C sebelum dan sesudah mengangkat.
- [ ] Implementasi: titik lewat `Document::move_sketch_vertex`; region yang mencakup satu island penuh lewat `transform_sketch_island`; garis dan region lain lewat satu `run_draft` yang menghapus semua garis pada titik bagian itu, lalu `add_segment` dengan ujung baru. `part_at` untuk solid mengembalikan `None` sampai Task 8, jadi Move solid belum berubah di PR ini.
- [ ] Gerbang; PR 4.

### Task 6: Inti perubahan bentuk solid

**Files:** Create `tools/src/deform.rs`. Modify `tools/Cargo.toml` (`tessellate.workspace = true`). Test di berkas yang sama.

**Interfaces — Produces:**
```rust
pub(crate) struct Mesh {
    pub positions: Vec<Point3>,
    pub faces: Vec<Vec<usize>>,
    pub holes: Vec<Vec<Vec<usize>>>,
    /// Face asal tiap face.
    pub from: Vec<FaceId>,
}
pub(crate) enum DeformError { Collapsed, Crossing, Failed }
/// Menggeser titik `moved` sejauh `delta`, melipat face yang tidak lagi datar, lalu memeriksa hasilnya.
pub(crate) fn deform(object: &kernel::Object, moved: &BTreeSet<VertexId>, delta: Vec3) -> Result<Mesh, DeformError>;
```

Algoritma yang mengikat:
1. **Datar?** Semua titik face, lubang ikut, dalam `IN_PLANE` dari satu bidang: face tetap utuh.
2. **Lipat.** Bila tepat satu titik face bergerak, sudutnya cembung, dan segitiga (sebelum, titik, sesudah) pada bentuk lama tidak memuat titik lain face itu: potong segitiga itu saja, sisanya tetap satu face. Selain itu, ambil segitiga face itu dari bentuk **sebelum** digeser (`tessellate::export_triangles_with_faces(object, 0)`), cocokkan posisi persis ke titik. Segitiga tanpa titik bergerak digabung lagi: buang pasangan tepi berlawanan, telusuri tepi sisanya; loop terluas jadi batas luar, sisanya lubang. Bila satu titik punya lebih dari satu tepi keluar, biarkan segitiga.
3. **Runtuh.** Titik bergerak kurang dari `IMPORT_PLANE_DIST` dari titik lain: `Collapsed`.
4. **Bersilang.** Semua titik ke grid 1 µm `i64`; segitiga hasil dari lipatan, atau triangulasi ulang untuk face datar. Tiap segitiga face yang berubah diuji ke semua segitiga lain, disaring kotak batas: `orient3d` eksak `i128`, dan `orient2d` eksak bila sebidang. Berbagi satu tepi boleh kecuali sebidang dan saling menutup. Berbagi satu titik boleh kecuali bertemu di luar titik itu. Selain itu, sentuhan apa pun: `Crossing`, kecuali pasangan itu sudah bersentuhan sebelum digeser.
5. **Terbalik.** Volume bertanda eksak ≤ 0: `Crossing`.

- [ ] Test unit pada kubus 4×3×2 (dibangun dengan `Object::from_polygons`):
  - Titik atas naik 1: 7 face, volume 26. Tepi atas sisi 3 m naik 1: 6 face, volume 30. Face atas naik 1: 6 face, volume 36.
  - Titik atas naik 1 pada solid dengan face atas segi enam: face atas menjadi satu segitiga dan satu segi lima, bukan empat segitiga.
  - Face atas turun 2: `Collapsed`. Turun 3: `Crossing`. Satu tepi tegak digeser menembus dinding seberang: `Crossing`.
  - Dinding dengan lubang tembus: digeser searah normalnya 0,5 lubang tetap tembus; titik sudutnya digeser keluar bidang menghasilkan `Mesh` tertutup atau penolakan, tidak pernah panic.
  - NaN dan tak hingga: `Failed`.
- [ ] Property test `accepted_meshes_are_closed_and_correct` (kotak, prisma L, atap gable dan hip; bagian dan delta acak ±5 m): hasil `Ok` lolos `Object` tertutup dan `wangungis_io::val3d::check` tanpa issue; pemeriksa bersilang dibandingkan dengan versi pembanding `f64` sampling sinar yang ditulis di test.
- [ ] Test lulus. Neon mereview tugas ini tersendiri sebelum Task 7.

### Task 7: `Scene::move_part` untuk solid

**Files:** Modify `tools/src/part.rs`, `tools/src/lib.rs`, SPEC, katalog. Test `tools/tests/parts.rs`.

**Interfaces — Consumes:** `deform`. **Produces:** `fn replace_solid(&mut self, key: TileKey, old: ObjectId, scene: ImportScene, paint: &dyn Fn(&kernel::Object, FaceId) -> FaceMaterial) -> Result<ObjectId, EditError>`, diambil dari badan `apply_roof` (yang lalu memakainya). Kunci: `error.move_crossing`, `error.move_collapsed`, `error.move_in_component`.

- [ ] Test:
  - `a_box_top_line_raised_makes_a_gable`: kotak dengan garis tengah di face atas, garis naik 1 m: satu solid tertutup; ekspor CityJSON lolos `val3d::check`.
  - `one_undo_brings_back_the_bytes`: undo, redo, undo; simpan dan buka lagi.
  - `paint_name_tags_and_attributes_survive`: face yang dilipat memberi catnya ke semua potongannya; `wangungis.roof` hilang; `lod` dan `roof_overhang` tetap.
  - `inside_an_open_group`: hasil tetap anggota setelah `leave()`. `inside_an_open_component`: `error.move_in_component`, byte sama.
  - `refusals_change_nothing`: crossing, collapsed, luar tile, luar proyek; redo yang ada tetap ada.
  - Property test: 256 geseran acak berantai pada satu solid, lalu undo semua: byte awal.
- [ ] Implementasi: `ingest`, cat per face dicocokkan lewat himpunan posisi batas luar, `delete_selection` objek lama, semua dihitung sebagai satu langkah lewat `record_steps`, rollback seperti `apply_roof`.
- [ ] Test `tools/tests/roof.rs` tetap lulus tanpa diubah.

### Task 8: Move solid di tool dan UI

**Files:** Modify `tools/src/part.rs` (`part_at`), `tools/src/tool.rs`, `tools/tests/tools.rs`, `ui/src/smoke.rs`, SPEC `tools` dan `ui`, `CHANGELOG.md`, `docs/user/`, `docs/plan/feature-matrix.md`.

**Interfaces — Consumes:** Task 5 dan 7. `part_at`: Endpoint = Point, Midpoint/OnEdge = Edge, OnFace = Face; `None` bila `source.instance` ada, objek di luar lingkup, atau solid tidak tertutup.

- [ ] Test `move_picks_the_part_under_the_cursor`: sudut, tepi, face, grup tertutup (utuh), terrain (utuh), masing-masing dengan `preview().lines` yang benar.
- [ ] Test `a_part_never_snaps_to_itself` dan `undo_during_a_part_move_drops_the_gesture`.
- [ ] Test Move lama yang gagal: tambahkan `carry_selection` atau klik Select sebelum Move; assert tidak diubah. Daftar test yang diubah ditulis di badan PR.
- [ ] Smoke test `move_an_edge_through_the_app`: kotak, M, klik tepi, panah atas, `1`, Enter; tinggi bertambah 1 m; Cmd+Z mengembalikan.
- [ ] Gerbang; gambar hasil dilihat sendiri; PR 5.

---

## Cara kerja otomatis malam ini

**Mulai** setelah pemilik menyetujui, **berhenti** 06.00 waktu laptop (GMT). Tidak ada tugas baru yang dimulai setelah 05.15; sisa waktu untuk gerbang, log sesi, dan laporan.

Untuk setiap tugas:
1. **Opus** membuat branch dan brief (tugas, bagian spec, SPEC modul, Global Constraints).
2. **Sonnet** (`model: sonnet`, `effort: medium`) menulis test dan kode, tanpa menulis ke git.
3. **Opus** membaca diff dan menjalankan gerbang AGENTS.md §9 sendiri, debug dan release.
4. **Gemini Neon (High)** mereview diff secara read-only, sesuai `CLAUDE.md`. Diff dikirim ke layanan Gemini, seperti review PR sebelumnya.
5. **Opus** memutuskan tiap temuan. Yang valid diperbaiki Sonnet dengan test regresi. Setelah itu Neon mereview sekali lagi. Temuan high atau medium yang belum beres menahan PR.
6. **Opus** commit, push branch, dan membuka PR. CI dicek sekali per PR saat tugas berikutnya selesai.

Aturan berhenti:
- Gagal pada masalah yang sama tiga kali: tugas ditandai tertahan beserta buktinya, lalu lanjut hanya ke tugas yang tidak bergantung padanya.
- Butuh dependensi, toleransi, format berkas, pin Hew, atau penghapusan test di luar spec: berhenti di tugas itu dan tulis pertanyaannya.
- Neon tidak bisa dipakai (kuota atau login): kerja lanjut, PR dibuka sebagai **draft** bertanda "belum direview silang".
- Semua selesai sebelum 05.15: tulis spec jendela/pintu sebagai komponen berlubang (dokumen saja, tanpa kode).

**Yang tidak dilakukan:** merge ke `main`, tag atau rilis, menghapus branch, force push, menyentuh `~/.wangungis` pemilik.

**Laporan pagi:** status tiap PR, hasil gerbang dan CI, ringkasan temuan Neon, yang tertahan, dan daftar uji singkat untuk dicoba 3D engineer. Log sesi di `docs/sessions/`.

Laptop harus tetap menyala dan tersambung listrik dengan aplikasi Claude terbuka; `caffeinate` dipakai supaya tidak tidur.
