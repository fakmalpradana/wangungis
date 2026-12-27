# 2026-12-27 v0.5 tahap 2: uji jendela asli macOS

- Tujuan: uji-asap 69-72 + pratinjau Push/Pull, lintas grup, simpan file v0.4. Bundle uji, HOME sementara.
- Lolos: Cermin, Busur derajat, Warna tag, pratinjau (tarik, dorong, dalam grup, Esc), gambar lintas grup.
- Lolos: file v0.4 (salinan, 1.805 objek) disimpan lewat menu, cadangan `.v0.4.bak` identik, warna tag bertahan.
- Bug 1: Cmd+O saat menunggu tombol membuka panel berkas. Sebab: muda 0.22.2 macOS abaikan `set_accelerator(None)`. Kosongkan kena juga. Fix: `Text::renew`.
- Bug 2: Cmd ditekan = `SuperLeft` = "tidak bisa dipakai". Fix: tombol pengubah dilewati.
- Bug 3: kolom nama di jendela Shortcut menyempit jadi satu kata per baris. Fix: `Label::extend`.
- Pelajaran: `Bar` kosong di test, jadi bug 1 hanya terlihat di jendela asli.
- Lolos setelah fix: Cmd+O ditolak dengan pesan, Cmd+J simpan sekali, Cmd+S lama diam, Kosongkan, Shift+L di kotak teks, Kembalikan semua.
- Gate 1463/1465 OK. Neon: tidak ada temuan.
- Windows: `set_accelerator(None)` di muda benar (kode dibaca), belum diuji di mesin Windows.
