# ADR-013: Menu bar native

- Status: **Diterima** (pemilik menyetujui `muda` untuk macOS dan Windows, dan menu egui untuk Linux, 2026-12-08)

## Konteks
Sampai v0.2, menu aplikasi adalah tombol egui "Berkas" di dalam jendela, ditampilkan di sebelah nama proyek. Pemilik meminta menu di menu bar seperti aplikasi lain: bar global di kiri atas layar di macOS, dan menu bar jendela di Windows. egui/eframe 0.37 tidak menyediakan menu native.

## Keputusan
- **macOS dan Windows:** crate `muda` 0.22 (tauri-apps) dengan `default-features = false`, dipasang hanya untuk dua target itu.
  - macOS: `Menu::init_for_nsapp()` dipanggil di closure pembuatan `run_native`. Spike membuktikan menu bar sistem muncul, winit tidak menggantinya, dan event klik sampai ke handler.
  - Windows: `init_for_hwnd` memakai handle dari `CreationContext` (eframe mengimplementasikan `HasWindowHandle`). Accelerator butuh `TranslateAcceleratorW` di message hook winit (`EventLoopBuilderExtWindows::with_msg_hook`).
- **Linux:** menu bar egui di bagian atas jendela, dengan struktur dan aksi yang sama. muda di Linux hanya bisa menempel ke jendela GTK (`init_for_gtk_window`, `muda-0.22.2/src/platform_impl/gtk/mod.rs:115`), sedangkan winit membuat jendela X11/Wayland tanpa GTK. Jalan lain (jendela GTK pembungkus) menambah GTK ke build dan runtime, dan tidak didukung muda.
- **Satu sumber kebenaran:** satu tabel menu di `ui/src/menu.rs` membangun menu muda dan menu egui. Semua klik menu dan shortcut ⌘/Ctrl lewat satu `App::apply(Action)`.
- **Shortcut dan text field:** di macOS, AppKit mengirim ⌘+tombol ke menu sebelum ke view, sehingga accelerator menu mencuri tombol dari text field egui. Saat text field punya fokus (`wants_keyboard_input`), aksi Undo/Redo/Cut/Copy/Paste/Select All dari menu diteruskan ke egui sebagai event input, bukan dijalankan pada proyek. Tool satu huruf (L, R, P, …) ditulis di label tanpa accelerator native, agar mengetik tetap aman.

## Lisensi dan ukuran
- `muda` 0.22.2: Apache-2.0 OR MIT. Paket baru di pohon macOS: `muda`, `crossbeam-channel`, `crossbeam-utils`, `keyboard-types`, `png`; di Windows tanpa `png`. Crate `objc2*` dan `windows-sys` sudah ada lewat winit.
- Ukuran biner rilis macOS pada aplikasi contoh: +316.416 byte (sekitar 0,31 MB).
- Semua kompatibel dengan AGPL-3.0-only.

## Alternatif ditolak
- **Menu egui di semua OS:** tanpa dependensi, tetapi tidak memenuhi permintaan menu bar sistem di macOS.
- **Binding AppKit/Win32 sendiri (`objc2-app-kit`, `windows-sys`):** muda sudah membungkus keduanya, termasuk accelerator dan item bawaan macOS.
- **Pindah ke tao (fork winit milik Tauri, berbasis GTK di Linux):** eframe memakai winit, jadi ini berarti mengganti fondasi jendela.

## Konsekuensi
- Linux tampil berbeda (menu di dalam jendela), sesuai kebiasaan banyak aplikasi Linux.
- Windows belum dijalankan di mesin pengembang. Risiko yang diketahui: area gambar bisa terpotong setinggi menu sampai jendela diubah ukurannya; diperiksa penguji beta.
- macOS menambahkan item sistem (AutoFill, Dikte, Emoji) ke menu bernama "Edit"; itu perilaku AppKit.
- Pembaruan muda mengikuti Tauri; versi dipin lewat `Cargo.lock`.
