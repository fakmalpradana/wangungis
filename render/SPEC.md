# SPEC — `render` (wangungis-render)

## Tujuan
Renderer wgpu ber-batching dengan RTC per tile (ADR-003). Satu tile kernel (satu `Document` Hew, ADR-004) menjadi satu tile render dengan dua draw call: face dan edge.

## API publik
- `TileMesh::from_document(&Document)`: menggabungkan geometri yang terlihat menjadi satu buffer face dan satu buffer edge, dengan posisi `f32` di frame tile. Vertex face berukuran 28 byte: posisi `Float32x3`, normal `Float32x3`, dan warna material `Unorm8x4`. Warna RGB berasal dari hasil tessellation Hew; model tanpa material memakai abu-abu bawaan Hew (`0xcccccc`) dan isian region sketch memakai warna bawaan yang sama. Isinya Object world, instance komponen lewat pose-nya, dan garis serta isian region sketch. Isian terlihat dari dua sisi dan menghormati lubang; segitiganya dibuat Hew lewat objek lembaran sementara. Saat grup atau komponen dibuka, node puncak di luar sesi memudar, hanya di tile sesi itu. Node yang tidak terlihat (`scene::project::node_visible`: user-hidden atau tag tersembunyi, termasuk lewat grup) dilewati.
- `TileMesh::triangle_count()` dan `TileMesh::bounds()`.
- Tekstur (#50): face bertekstur dikumpulkan per tile dan per gambar (byte yang sama = satu gambar), dengan vertex 36 byte (vertex face ditambah UV dari tessellation Hew). UV yang tidak finite menjadi 0. Gambar diulang (repeat), dengan mipmap dan filter linear; disimpan sRGB hanya bila target sRGB, sehingga gambar satu warna sama persis dengan cat warna itu. Gambar dikalikan warna material dan dilapiskan menurut alfanya di atas warna itu. Gambar yang melebihi batas GPU dikecilkan.
- `Camera { eye, target, up, projection, aspect, near, far }`, dengan `eye`/`target` dalam `f64` lokal-proyek. `projection` adalah `Projection::Perspective { fovy }` atau `Projection::Parallel { height }` (tinggi pandangan dalam meter); matriks paralel ortografik dengan kedalaman 0..1. `up` adalah arah atas layar, apa pun yang tidak searah pandangan; orbit memberi arah tepatnya sehingga pandangan tegak lurus ke bawah tidak berputar. Bila `up` searah pandangan, dipakai sumbu Y dunia.
- `eye` adalah titik acuan RTC. Pada paralel ia tetap di dekat `target` dan `near` boleh negatif, sehingga benda di belakang mata tidak terpotong dan ketelitian `f32` tetap terjaga.
- `Camera::view_proj_at_eye()`: rotasi view + proyeksi dengan mata di origin.
- `Renderer::new(&Device, TextureFormat)`. Format depth bergantung pada device: `Depth32FloatStencil8` bila fitur `DEPTH32FLOAT_STENCIL8` diaktifkan, selain itu `Depth32Float`. `depth_format()` memberi formatnya, `depth_attachment(&view)` memberi attachment yang sudah dibersihkan untuk pass `draw`, dan `can_fill()` menyatakan apakah potongan bisa diisi. Format depth 24 bit tidak dipakai karena kurang teliti untuk model kota.
- `Renderer::set_section(Option<Section>)` (`Section` dari `scene`): bidang potong dalam `f64` lokal-proyek; `normal` menunjuk ke sisi yang dibuang, sama seperti Hew. `None` atau bidang tidak aktif tidak memotong apa pun. Berlaku sejak `prepare` dan `prepare_clouds` berikutnya, tanpa mengunggah mesh. Lihat bagian Bidang potong.
- `Renderer::set_colors(ViewColors { background, line })` dan `clear_color()`: warna yang mengikuti tema. `background` adalah tujuan pudarnya face dan harus dipakai pemanggil untuk clear; `line` adalah warna garis sketsa dan garis tepi layer, yang berada di depan latar. Garis tepi solid selalu gelap (0,1) karena berada di atas face. Bawaan `ViewColors::LIGHT` sama dengan tampilan v0.4. Nilai ditulis ke target apa adanya. Berlaku sejak `prepare` berikutnya.
- `Renderer::set_face_style(FaceStyle)`: `Shaded` (face bergambar digambar dengan warna materialnya saja, sama persis dengan face tanpa gambar), `Textured` (bawaan), `XRay` (face dicampur dengan alpha tetap 0,4 tanpa menulis depth, semua tile sebelum garis mana pun, sehingga semua garis terlihat; urutan face tidak diurutkan, jadi warna face bertumpuk bisa sedikit berbeda) dan `Wireframe` (tanpa face; semua garis memakai `ViewColors::line`). Berlaku pada `draw` berikutnya tanpa membangun atau mengunggah ulang apa pun. Point cloud, layer, dan overlay tidak terpengaruh.
- `TileMesh::from_document_by_tag(&Document, Option<&TagColors>)` dan `from_parts_by_tag`: seperti `from_document` dan `from_parts`, tetapi benda yang punya tag berwarna memakai warna itu, bukan material atau gambarnya (juga pada gaya `Textured`). Yang dipakai adalah yang terdekat: tag node sendiri, lalu grup atau komponen yang membungkusnya ke arah luar; di dalam komponen urutannya tag objek di definisi, grup di definisi, instance, lalu ke luar. Di satu tingkat dipakai tag berwarna pertama menurut abjad. Grup atau komponen yang sedang terbuka tetap mewarnai isinya. Isian region sketch hanya mengikuti tag sketsa itu; garis tidak berubah. `None` atau peta kosong sama dengan tanpa warna tag. Selama grup terbuka, tile disalin sekali per pembuatan mesh.
- `TileMesh::from_parts(&Document, &objects, &sketches)`: seperti `from_document`, tetapi hanya Object world dan sketsa yang disebut, tanpa instance komponen. Id yang tidak ada atau tersembunyi tidak menambah apa pun. `TileMesh` mencatat letak segitiga, vertex bertekstur, dan garis tiap Object world dan sketsa.
- `Renderer::set_preview(&Device, &Queue, origin_f64, &TileMesh, &objects, &sketches)` menggambar mesh itu di frame `origin` sebagai pengganti Object dan sketsa yang disebut pada tile di origin itu, tanpa membangun ulang tile. `clear_preview()` mengembalikan tile utuh, dan `add_tile` pada origin itu juga menghapusnya. Satu pratinjau pada satu waktu; `has_preview()` menanyakannya. Pratinjau mengikuti gaya face dan bidang potong, punya kotak pandang sendiri sehingga tidak ikut terbuang bila melewati batas tile lama, dan tidak ikut isian potongan: isian tetap memakai tile asli sampai operasinya diterapkan. Tanpa pratinjau, draw call sama seperti sebelumnya.
- `Renderer::add_tile(&Device, &Queue, origin_f64, &TileMesh)`: mengunggah tile, menggantikan tile dengan origin yang sama. `Renderer::clear_tiles()`.
- Gambar di GPU disimpan menurut isinya: di-decode dan diunggah sekali, dipakai bersama semua tile, dan dibuang bila tidak ada tile yang memakainya. Gambar yang tidak terbaca atau melebihi batas digantikan putih 1 piksel (face tampil dengan warna material) dan tidak dicoba lagi selama dipakai. `image_count()` dan `images_decoded()` untuk memeriksanya.
- `Renderer::set_layer(&Device, id, &LayerMesh)`, `remove_layer(id)`, `clear_layers()`: batch statis poligon datar (layer footprint). `LayerMesh::new(&[LayerPolygon { outer, holes, z }])` membuat sekali garis tepi dan isian dalam `f32` relatif terhadap pusat batch (RTC); segitiga dibuat Hew per poligon lewat objek lembaran, dan poligon yang ditolak Hew hanya punya garis tepi. `triangle_count()` dan `bounds()`. Isian digambar dengan alpha blending, dua sisi, tanpa menulis depth, setelah tile dan titik; face sudah diberi depth bias ke belakang sehingga isian yang berimpit dengan face tidak berkedip.
- `Renderer::set_overlay(&Device, &[OverlayLines { color, lines }])`: garis umpan balik tool. Satu warna per grup, satu draw call per grup, selalu di atas model, posisi `f64` lokal-proyek. Garis dipotong ke batas pandang di CPU setiap frame: lavapipe kehilangan garis sepanjang 200 m atau lebih di viewport lebar (terukur di CI; penyebab pastinya asumsi: ujung hasil potongan driver terlalu jauh di luar layar).
- `Renderer::set_cloud_chunk(&Device, ChangedChunk)`, `remove_cloud(id)`, `clear_clouds()`: titik point cloud per chunk, 12 byte per titik: posisi `Unorm16x4` relatif chunk dan warna `Unorm8x4`. `Renderer::prepare_clouds(&Queue, &Camera, draws, viewport, scale, slice)` menetapkan yang digambar pada `draw` berikutnya; ukuran titik dan offset datang per `DrawChunk`, jadi tiap awan punya ukuran sendiri dan menggeser tidak mengunggah apa pun. Tiap titik satu quad (4 verteks per instance) berukuran piksel tetap, memakai depth buffer yang sama dengan solid, digambar setelah tile dan sebelum overlay. Titik di luar kotak potong dibuang di vertex shader, jadi memotong tidak mengunggah apa pun. Hal yang sama berlaku untuk kelas LAS yang disembunyikan: komponen keempat posisi berisi kelas titik (0 sampai 255), dan `DrawChunk::hidden_classes` (256 bit) dikirim lewat uniform per chunk, sehingga menyembunyikan atau menampilkan kelas tidak mengunggah ulang titik. Offset dihitung `f64` seperti RTC tile. `DrawChunk::color_mode` juga dipilih di vertex shader, jadi berganti mode tidak mengunggah ulang titik: `File` memakai warna instance; `Height` memakai gradasi biru, hijau, merah dari posisi Z pada rentang `DrawChunk::height` milik awan (offset menggeser keduanya, jadi warnanya tidak berubah; awan datar berwarna tengah gradasi); `Class` memakai `pointcloud::CLASS_COLORS`, yang dikirim lewat uniform per chunk.
- `Renderer::prepare(&mut self, &Queue, &Camera)` lalu `Renderer::draw(&mut RenderPass) -> draw_calls`. `prepare` juga mencatat tile dan layer yang tampak; `draw` melewati yang seluruhnya di luar pandangan, dan hasilnya hanya menghitung draw call yang benar-benar dikeluarkan.
- Pemotongan pandangan: kotak batas isi tile (dari `TileMesh::bounds`, digeser ke lokal proyek) dan layer diuji dengan `pointcloud::box_in_view` terhadap matriks view-proyeksi relatif ke titik acuan, bukan terhadap `Camera`, sehingga sudut pandang lain (matahari) bisa memakainya. Kotak dibuang hanya bila kedelapan sudutnya berada di luar bidang potong yang sama. Chunk point cloud sudah disaring dengan uji yang sama oleh `CloudSet::plan`. Overlay tidak disaring. `set_culling(false)` (tersembunyi dari dokumentasi) menggambar semuanya, untuk test.
- Renderer tidak tahu apa pun soal egui maupun UI.

## Invariant
- Offset tile terhadap kamera dihitung dalam `f64`. Hanya hasil kecilnya yang diubah ke `f32`.
- Render tile di origin, di 40 km, dan di UTM penuh (430000, 9150000) identik selama kamera ikut bergeser. Terukur 0,00% piksel berbeda; box di tepi tile (±1,6 km dari frame) 0,003%. Ambang: ≤ 0,1% (`tests/golden.rs`).
- Kontrol negatif: tanpa RTC, yaitu geometri `f32` di koordinat UTM, render salah (terukur 1,1–1,2% piksel berbeda, ambang > 0,5%; render tidak boleh kosong).
- Jumlah draw call (tema terang, semua gaya face selain wireframe; wireframe hanya satu per tile untuk garis) = 2 × jumlah tile yang tampak + jumlah pasangan tile tampak dan gambar + jumlah chunk titik yang digambar + 2 × jumlah layer yang tampak + jumlah grup overlay (buffer kosong dilewati). Bila ada isian potongan, ditambah satu per tile tampak yang punya solid, satu per pasangan tile dan gambar milik solid, dan satu untuk isiannya.
- Gambar dengan dan tanpa pemotongan pandangan sama persis (golden image), juga untuk tile yang hanya tersentuh tepi layar dan mata di dalam kotak tile. Uniform tiap tile terpisah: dua tile menghasilkan dua kotak di tempat yang benar.
- Bila `ViewColors::line` berbeda dari warna garis tepi solid, tile tampak yang punya garis sketsa memakai satu draw call tambahan untuk garis itu.
- Matriks view tetap finite saat kamera tegak lurus ke bawah atau mata = target.
- Pada paralel dari atas, dinding sejajar arah pandang tampak sebagai garis (`tests/golden.rs`).
- Instance dengan pose berdeterminan negatif (cermin) digambar dengan urutan segitiga dibalik, supaya culling sisi belakang tetap menyembunyikan sisi dalam.
- Face diberi depth bias agar edge koplanar tidak z-fight.
- Test GPU di-skip bila tidak ada adapter atau device (hardware lalu fallback software), kecuali `WANGUNGIS_REQUIRE_GPU` di-set. CI men-set variabel itu di ketiga OS.

## Bidang potong
- Pemotongan dilakukan di shader: fragmen face, face bertekstur, garis, dan layer yang berada di sisi terbuang dibuang (`discard`). Titik point cloud dibuang utuh di vertex shader menurut posisinya, seperti kotak potong. Overlay tool tidak dipotong. Jarak bidang dihitung dalam `f64` terhadap titik acuan RTC, baru diubah ke `f32`.
- Fragmen sampai 1 mm melewati bidang tetap digambar, supaya face yang berimpit dengan bidang tetap terlihat. Ini hanya untuk gambar, bukan toleransi geometri.
- Isian: hanya solid tertutup (`WatertightState::Watertight`) yang ikut. `TileMesh` menaruh index solid lebih dulu (juga vertex face bertekstur), sehingga gambar biasa tetap satu draw call. Stencil naik untuk face belakang dan turun untuk face depan (wrapping) pada sisi yang dipertahankan, tanpa uji depth; lalu satu persegi di bidang digambar dengan satu warna pada piksel yang stencilnya bukan nol, dengan uji dan tulis depth serta depth bias ke belakang. Solid yang tumpang tindih menghasilkan gabungannya.
- Pada pass hitung, depth vertex dipasang di tengah rentang, sehingga bidang dekat dan jauh kamera tidak membuang satu pun hitungan. Tidak perlu fitur GPU tambahan.
- Hitungan isian memakai face di seberang bidang dilihat dari mata, karena mata sendiri bisa berada di dalam solid. Face yang berimpit dengan bidang dihitung sebagai terbuang, jadi solid yang hanya menyentuh bidang dari sisi terbuang tidak diisi.
- Isian hanya digambar bila pandangan datang dari sisi yang dibuang. Dari sisi yang dipertahankan, permukaan potongan tertutup solidnya sendiri. Pada X-ray isian setengah tembus dan digambar dari kedua sisi; pada wireframe tidak ada isian.
- Tanpa bidang potong, tidak ada pass tambahan dan gambarnya sama persis. Tile dan layer yang seluruhnya di sisi terbuang tidak digambar.
- Batas sengaja (ponytail): stencil 8 bit, jadi 256 solid bertumpuk di satu titik terbaca kosong. Edge lalu memakai shader tanpa `discard`: yang bisa membuang fragmen menambah waktu GPU sekitar 30% pada kota 1 juta face (diukur di Apple Silicon; shader face tidak terpengaruh).
- Belum ada: garis tepi potongan (perlu geometri di CPU).

## Benchmark
`benches/hot_paths.rs` (#54): satu program tanpa framework, waktu diukur dengan `std::time::Instant`.

Yang diukur (semua ms, median dan p95):

| Nama | Isi |
|---|---|
| `open` | `Project::open` dari byte proyek uji (3 kali) |
| `meshes` | `TileMesh::from_document` untuk semua tile (3 kali) |
| `frame` | satu frame orbit offscreen 1920x1080 sampai GPU selesai, dengan format dan jumlah sampel (1) yang sama seperti aplikasi; 240 frame satu putaran penuh setelah pemanasan. Kamera melingkari seluruh model; unggah mesh tidak dihitung |
| `save` | `Project::save` (5 kali) |
| `las_import` | impor LAS 5 juta titik tanpa kompresi ke cache titik (3 kali) |
| `snap_first` | `Scene::snap` pertama, termasuk membangun indeks di sekitar sinar itu |
| `snap` | 1.000 sinar tetap, masing-masing dibidik paling jauh 0,5 m per sumbu dari sudut sebuah bangunan, setelah satu putaran pemanasan yang membangun indeks sel lain |

Dengan sampel sedikit, p95 sama dengan nilai terburuk.

Proyek uji: kota deterministik sekitar 1 juta face pada 3 x 3 tile 1 km (rumah pelana dan limas, prisma 8 sampai 24 sisi, semuanya solid). Disimpan di `target/bench-fixtures/`; naikkan `FIXTURE_VERSION` bila isinya diubah.

Cara menjalankan:

```
cargo bench -p wangungis-render
cargo bench -p wangungis-render --bench hot_paths -- --save sebelum.txt
cargo bench -p wangungis-render --bench hot_paths -- --against sebelum.txt --limit 15
```

- `--bench hot_paths` wajib bila memberi argumen, supaya target test lib tidak ikut menerimanya. Path dibaca relatif terhadap akar workspace.
- `--against` keluar dengan kode 1 bila median atau p95 suatu baris lebih lambat dari batas (persen, bawaan 15), atau baris baseline tidak ada.
- `WANGUNGIS_BENCH_FACES=50000` memperkecil proyek uji saat mengembangkan.
- `WANGUNGIS_BENCH_PROJECT=<path .hew>` menambah `project_open`, `project_meshes`, `project_frame`, `project_snap_first`, dan `project_snap` untuk proyek yang ada. Berkas hanya dibaca.
- Butuh GPU sungguhan; adapter software ditolak.

Angka hanya sebanding pada mesin yang sama, dalam keadaan idle dan tersambung listrik. CI tidak menjalankan benchmark: `cargo test --all-targets` menjalankan binary ini tanpa `--bench`, lalu ia langsung keluar. Pemeriksaan regresinya diuji di `tests/bench_compare.rs`.

## Non-goals (menyusul)
- Patch buffer inkremental saat satu Object diedit: sekarang tile di-upload ulang.
- Ketebalan garis overlay.
- Picking, MSAA, dan bayangan.
