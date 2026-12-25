# Sesi 2026-12-25: uji jendela tahap 1 dan pegangan bidang potong

- Tujuan: uji tahap 1 v0.5 di jendela asli macOS, perbaiki temuan.
- Lolos di jendela: tema terang/gelap (tersimpan), centang menu, perspektif/paralel, Atas/Iso, Tekstur/X-ray/Wireframe, bidang potong (taruh, geser klik, geser angka, Esc, balik, mati, hapus), Bontang 16,7 ms/frame.
- Temuan: pegangan nyaris tak terlihat di isian potongan (kontras 1,43:1, lengan 0,8 apertur, jangkauan klik 2 apertur).
- Perbaikan: warna `section` per tema, belah ketupat seukuran jangkauan klik. Test kontras dan ukuran.
- Neon: z-fighting dengan isian. Ditolak: face dan isian sudah bias ke belakang; gambar offscreen utuh.
- Belum: build baru di jendela asli (layar terkunci; dicek offscreen), tema ikuti sistem, gaya Warna, simpan-buka file dengan potongan, Windows/Linux.
- Berikut: tahap 2, mulai PR ganti pin Hew ke v1.5.2.
