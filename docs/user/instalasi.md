# Instalasi WangunGIS

Unduh installer untuk sistem operasi Anda dari halaman [GitHub Releases](https://github.com/fakmalpradana/wangungis/releases). Setiap berkas punya pasangan `.sha256`. Cocokkan dulu sebelum membuka:

```bash
shasum -a 256 -c WangunGIS-<versi>-macos-arm64.dmg.sha256   # macOS
sha256sum -c wangungis_<versi>_amd64.deb.sha256             # Linux
```

Di Windows: `Get-FileHash WangunGIS-<versi>-windows-x86_64-setup.exe` lalu bandingkan dengan isi berkas `.sha256`.

Installer belum ditandatangani secara berbayar, jadi sistem operasi akan memberi peringatan. Langkah di bawah menjelaskan cara melewatinya.

## macOS (Apple Silicon)

1. Buka `WangunGIS-<versi>-macos-arm64.dmg`, lalu seret `WangunGIS.app` ke folder Applications.
2. Aplikasi ini belum dinotarisasi Apple (tidak ada Apple Developer ID berbayar). macOS 15 ke atas, termasuk macOS 26, bisa menampilkan pesan bahwa aplikasi "rusak" tanpa tombol **Open Anyway**. Jalankan sekali di Terminal:

   ```bash
   xattr -dr com.apple.quarantine /Applications/WangunGIS.app
   ```

3. Jika macOS justru menampilkan blokir biasa, buka **System Settings → Privacy & Security**, lalu klik **Open Anyway** di bagian keamanan.

## Windows (x86_64)

1. Jalankan `WangunGIS-<versi>-windows-x86_64-setup.exe`.
2. Jika muncul "Windows protected your PC" (SmartScreen), pilih **More info**, lalu **Run anyway**.
3. Installer memasang per pengguna, tanpa hak administrator, ke `%LOCALAPPDATA%\Programs\WangunGIS`, dan menambahkan pintasan di Start Menu.
4. Untuk menghapus: **Settings → Apps → WangunGIS → Uninstall**.

## Linux (Debian, Ubuntu, dan turunannya, x86_64)

```bash
sudo apt install ./wangungis_<versi>_amd64.deb
```

WangunGIS muncul di menu aplikasi. Perlu driver Vulkan (misalnya `mesa-vulkan-drivers`); dialog berkas butuh `xdg-desktop-portal` atau `zenity`. Untuk menghapus:

```bash
sudo apt remove wangungis
```

## Arsip portabel

Arsip `.tar.gz` (Linux, macOS) dan `.zip` (Windows) tetap tersedia di halaman rilis yang sama, untuk pemakaian tanpa instalasi.

## Data pengguna

Pengaturan dan data aplikasi disimpan di `~/.wangungis`. Menghapus aplikasi tidak menghapus folder ini.
