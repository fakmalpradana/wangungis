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
- `Renderer::new(&Device, TextureFormat)`: depth `DEPTH_FORMAT` (Depth32Float).
- `Renderer::add_tile(&Device, &Queue, origin_f64, &TileMesh)`: mengunggah tile, menggantikan tile dengan origin yang sama. `Renderer::clear_tiles()`.
- Gambar di GPU disimpan menurut isinya: di-decode dan diunggah sekali, dipakai bersama semua tile, dan dibuang bila tidak ada tile yang memakainya. Gambar yang tidak terbaca atau melebihi batas digantikan putih 1 piksel (face tampil dengan warna material) dan tidak dicoba lagi selama dipakai. `image_count()` dan `images_decoded()` untuk memeriksanya.
- `Renderer::set_layer(&Device, id, &LayerMesh)`, `remove_layer(id)`, `clear_layers()`: batch statis poligon datar (layer footprint). `LayerMesh::new(&[LayerPolygon { outer, holes, z }])` membuat sekali garis tepi dan isian dalam `f32` relatif terhadap pusat batch (RTC); segitiga dibuat Hew per poligon lewat objek lembaran, dan poligon yang ditolak Hew hanya punya garis tepi. `triangle_count()` dan `bounds()`. Isian digambar dengan alpha blending, dua sisi, tanpa menulis depth, setelah tile dan titik; face sudah diberi depth bias ke belakang sehingga isian yang berimpit dengan face tidak berkedip.
- `Renderer::set_overlay(&Device, &[OverlayLines { color, lines }])`: garis umpan balik tool. Satu warna per grup, satu draw call per grup, selalu di atas model, posisi `f64` lokal-proyek. Garis dipotong ke batas pandang di CPU setiap frame: lavapipe kehilangan garis sepanjang 200 m atau lebih di viewport lebar (terukur di CI; penyebab pastinya asumsi: ujung hasil potongan driver terlalu jauh di luar layar).
- `Renderer::set_cloud_chunk(&Device, ChangedChunk)`, `remove_cloud(id)`, `clear_clouds()`: titik point cloud per chunk, 12 byte per titik: posisi `Unorm16x4` relatif chunk dan warna `Unorm8x4`. `Renderer::prepare_clouds(&Queue, &Camera, draws, viewport, scale, slice)` menetapkan yang digambar pada `draw` berikutnya; ukuran titik dan offset datang per `DrawChunk`, jadi tiap awan punya ukuran sendiri dan menggeser tidak mengunggah apa pun. Tiap titik satu quad (4 verteks per instance) berukuran piksel tetap, memakai depth buffer yang sama dengan solid, digambar setelah tile dan sebelum overlay. Titik di luar kotak potong dibuang di vertex shader, jadi memotong tidak mengunggah apa pun. Hal yang sama berlaku untuk kelas LAS yang disembunyikan: komponen keempat posisi berisi kelas titik (0 sampai 255), dan `DrawChunk::hidden_classes` (256 bit) dikirim lewat uniform per chunk, sehingga menyembunyikan atau menampilkan kelas tidak mengunggah ulang titik. Offset dihitung `f64` seperti RTC tile. `DrawChunk::color_mode` juga dipilih di vertex shader, jadi berganti mode tidak mengunggah ulang titik: `File` memakai warna instance; `Height` memakai gradasi biru, hijau, merah dari posisi Z pada rentang `DrawChunk::height` milik awan (offset menggeser keduanya, jadi warnanya tidak berubah; awan datar berwarna tengah gradasi); `Class` memakai `pointcloud::CLASS_COLORS`, yang dikirim lewat uniform per chunk.
- `Renderer::prepare(&Queue, &Camera)` lalu `Renderer::draw(&mut RenderPass) -> draw_calls`.
- Renderer tidak tahu apa pun soal egui maupun UI.

## Invariant
- Offset tile terhadap kamera dihitung dalam `f64`. Hanya hasil kecilnya yang diubah ke `f32`.
- Render tile di origin, di 40 km, dan di UTM penuh (430000, 9150000) identik selama kamera ikut bergeser. Terukur 0,00% piksel berbeda; box di tepi tile (±1,6 km dari frame) 0,003%. Ambang: ≤ 0,1% (`tests/golden.rs`).
- Kontrol negatif: tanpa RTC, yaitu geometri `f32` di koordinat UTM, render salah (terukur 1,1–1,2% piksel berbeda, ambang > 0,5%; render tidak boleh kosong).
- Jumlah draw call = 2 × jumlah tile + jumlah pasangan tile dan gambar + jumlah chunk titik yang digambar + 2 × jumlah layer + jumlah grup overlay (buffer kosong dilewati). Uniform tiap tile terpisah: dua tile menghasilkan dua kotak di tempat yang benar.
- Matriks view tetap finite saat kamera tegak lurus ke bawah atau mata = target.
- Pada paralel dari atas, dinding sejajar arah pandang tampak sebagai garis (`tests/golden.rs`).
- Instance dengan pose berdeterminan negatif (cermin) digambar dengan urutan segitiga dibalik, supaya culling sisi belakang tetap menyembunyikan sisi dalam.
- Face diberi depth bias agar edge koplanar tidak z-fight.
- Test GPU di-skip bila tidak ada adapter atau device (hardware lalu fallback software), kecuali `WANGUNGIS_REQUIRE_GPU` di-set. CI men-set variabel itu di ketiga OS.

## Non-goals (menyusul)
- Patch buffer inkremental saat satu Object diedit: sekarang tile di-upload ulang.
- Ketebalan garis overlay.
- Picking, MSAA, dan bayangan.
