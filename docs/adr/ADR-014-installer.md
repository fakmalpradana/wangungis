# ADR-014: Installer distribusi

- Status: **Diterima** (pemilik memilih skrip OS langsung dan menerima batas tanda tangan ad-hoc macOS, 2026-12-08)

## Konteks
Sampai v0.2, workflow `binaries` hanya membuat arsip zip/tar berisi biner polos. Pemilik meminta installer untuk distribusi: `.dmg` berisi `.app` untuk macOS, installer NSIS `.exe` untuk Windows, dan `.deb` untuk Linux. Tidak ada budget untuk code signing berbayar (risiko R8).

## Keputusan
- **Skrip OS langsung di `packaging/`, tanpa alat Rust baru:**
  - macOS: `packaging/macos/make-dmg.sh` membangun `WangunGIS.app` (Info.plist, `icon.icns`, lisensi), menandatanganinya ad-hoc (`codesign --sign -`), lalu `hdiutil create -format UDZO` dan `hdiutil verify`. Tanpa Finder/AppleScript.
  - Windows: `packaging/windows/wangungis.nsi` (NSIS, per-user tanpa admin, Start Menu, uninstaller di HKCU), dikompilasi `makensis` di runner.
  - Linux: `packaging/linux/make-deb.sh` dengan `dpkg-deb`. `Depends` diturunkan dari `DT_NEEDED` biner, ditambah pustaka yang dimuat winit/wgpu lewat `dlopen` (Vulkan/GL, xkbcommon, Wayland, X11).
- **CI membuktikan installer:** `.dmg` diverifikasi `hdiutil` dan `codesign`; `.exe` dipasang dan dicopot secara senyap; `.deb` dipasang dengan `apt` lalu `.desktop` divalidasi. Installer dan `.sha256` masuk draft release bersama arsip.
- **Versi** dibaca dari `[workspace.package]` di `Cargo.toml`.

## Alternatif ditolak
- **cargo-packager** 0.11.8: satu konfigurasi untuk ketiga format, tetapi rilis terakhir 2025-11, dan pembuatan `.dmg`-nya memakai AppleScript Finder yang dilaporkan gagal di CI headless.
- **cargo-bundle**: tidak mendukung NSIS. **cargo-dist**: berfokus pada CLI, bukan `.app`/`.dmg` bermerek.

## Konsekuensi
- **macOS:** tanpa Apple Developer ID tidak ada notarization. `.app` ad-hoc yang diunduh dari internet bisa ditolak macOS 15+/26 sebagai "rusak" tanpa tombol "Open Anyway"; pengguna menjalankan `xattr -dr com.apple.quarantine /Applications/WangunGIS.app` sekali (`docs/user/instalasi.md`). Developer ID ($99/tahun) adalah jalan bersihnya bila kelak ada budget.
- **Windows:** installer tanpa Authenticode memicu SmartScreen. SignPath Foundation (gratis untuk open source) adalah langkah berikut.
- **Linux:** hanya `.deb` amd64. AppImage, Flatpak dan rpm belum.
- Skrip shell dan NSIS dirawat sendiri; ukurannya kecil dan diuji di CI setiap kali berkas di `packaging/` atau workflow berubah.
