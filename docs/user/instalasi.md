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

## Alat baris perintah `wangungis-automodel`

Membuat bangunan LOD1, LOD2, dan LOD3 dari point cloud terklasifikasi. Ada di arsip portabel ketiga sistem operasi dan di paket `.deb`; `.dmg` dan installer Windows belum memuatnya. Lihat [panduan automodel](automodel.md).

## Akun

Build resmi meminta masuk dengan akun Google atau GitHub saat pertama dibuka, dan butuh internet saat masuk. Akun dipakai untuk membatasi satu akun pada 2 perangkat dan untuk layanan online berikutnya. Setelah masuk, aplikasi tetap jalan tanpa internet sampai 7 hari; sambungkan ke internet sebelum itu agar masuknya diperpanjang otomatis. Proyekmu tidak pernah dikunci: saat terkunci pun **Simpan** dan **Ekspor** tetap bekerja. Yang kami simpan hanya email, nama perangkat, id perangkat, dan waktu masuk, di server di luar Indonesia, dengan persetujuanmu di layar masuk. Ekspor atau hapus datamu lewat **Bantuan > Akun**. Build tanpa pengaturan akun (misalnya hasil kompilasi sendiri) tidak memakai login.

## Data pengguna

Pengaturan dan data aplikasi disimpan di `~/.wangungis` (termasuk lisensi masuk; token penyegarannya ada di Keychain macOS atau Credential Manager Windows, atau berkas `session` di Linux). Menghapus aplikasi tidak menghapus folder ini.
