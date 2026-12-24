# Skema langganan

Status: **arah dan angka usulan disetujui pemilik** 2026-12-24. Harga, paket pelajar, dan penyedia pembayaran belum diputuskan. Dikerjakan sebagai tahap 6 di [`v05-rencana.md`](v05-rencana.md). Sebelum dikodekan, skema ini ditulis sebagai ADR baru yang mengubah sebagian [ADR-015](../adr/ADR-015-akun-lisensi.md). Ini bukan nasihat hukum.

## Yang diminta pemilik

Aplikasi gratis selama pengguna masih sedikit. Setelah pengguna banyak, aplikasi menjadi berlangganan. Pengguna yang tidak melanjutkan langganan tidak bisa masuk ke aplikasi.

## Batas yang harus diterima lebih dulu

1. **Kunci hanya berlaku di build resmi.** Kode aplikasi berlisensi AGPL-3.0 karena kernel Hew. Siapa pun boleh membuang kunci itu dan membagikan versinya sendiri secara legal, dengan nama lain. Yang dibeli pelanggan adalah build resmi, pembaruan, dan layanan di server kita. Makin banyak nilai di server, makin kuat alasan berlangganan.
2. **Syarat langganan tidak boleh melarang hak AGPL**, seperti menyalin, mengubah, atau membuat build sendiri. Rumusan syarat, termasuk AGPL §10 tentang biaya atas hak lisensi, harus diperiksa ahli hukum **sebelum tahap 6 dikodekan**. Memungut biaya hanya untuk menjalankan program AGPL di komputer sendiri berisiko; menjual layanan server dan akses ke build resmi lebih aman (asumsi). Bila hasilnya menolak, bentuk langganan dirancang ulang.
3. **Berkas pengguna tidak disandera.** Pekerjaan yang sedang terbuka saat aplikasi terkunci tetap bisa disimpan dan diekspor, seperti janji di README dan ADR-015. Selain itu aplikasi tertutup penuh.

## Tiga masa

| Masa | Kapan | Yang dialami pengguna |
|---|---|---|
| **A. Gratis** | Sekarang sampai pemilik mengaktifkan langganan | Login wajib, semua fitur terbuka |
| **B. Pengumuman** | 60 hari sebelum aktif (usulan) | Semua masih terbuka; aplikasi memberi tahu tanggal dan harga. Email tidak dipakai, karena server belum punya layanan email |
| **C. Berlangganan** | Setelah tanggal itu | Harus punya langganan aktif atau masa coba |

Perpindahan masa **tidak otomatis**. Pemilik yang menyalakannya di server. Usulan syarat sebelum masa B:

- paling sedikit 500 akun aktif dalam 30 hari terakhir. Jumlah unduhan tidak dipakai, karena satu orang bisa mengunduh berkali-kali;
- versi yang mengenal langganan sudah dirilis dan stabil, tanpa bug kehilangan data yang terbuka;
- build macOS dan Windows sudah ditandatangani dengan sertifikat, karena pelanggan membayar untuk build resmi;
- pembayaran, pengembalian dana, dan syarat layanan sudah diuji dan siap.

## Keadaan akun pada masa C

| Keadaan | Aplikasi | Berpindah bila |
|---|---|---|
| Masa coba, 14 hari untuk akun baru (usulan) | Terbuka | Membayar: aktif. Habis: berakhir |
| Aktif | Terbuka | Perpanjangan gagal: tenggang. Dibatalkan: tetap terbuka sampai akhir periode yang sudah dibayar |
| Tenggang bayar, 7 hari (usulan) | Terbuka, dengan peringatan | Dibayar: aktif. Lewat: berakhir |
| **Berakhir** | **Terkunci.** Hanya ada tombol Berlangganan, Periksa lagi, Keluar, dan kelola data akun; Simpan dan Ekspor muncul bila ada pekerjaan terbuka | Dibayar: aktif |

Setelah membayar, aplikasi terbuka lagi tanpa pasang ulang. Proyek, pengaturan, dan akun tetap ada. Aturan 2 perangkat tidak berubah.

## Cara kerja

1. Pengguna menekan **Berlangganan** dan menyetujui pengiriman data ke penyedia pembayaran. Aplikasi meminta tautan bayar sekali pakai ke server, dengan token sesi di header, bukan di URL. Server mengikat tautan itu ke akunnya, lalu browser membuka halaman penyedia. Aplikasi dan server kita tidak pernah menerima nomor kartu. Halaman kelola langganan dibuka dengan cara yang sama.
2. Penyedia mengirim kabar bertanda tangan (webhook) ke server akun `wangungis-cloud`. Server memeriksa tanda tangannya, mengabaikan kabar ganda, lalu menanyakan keadaan terbaru ke penyedia.
3. Server menerbitkan token lisensi yang sudah dipakai sejak v0.3. Masa berlakunya adalah 7 hari atau sampai hak akses berakhir, mana yang lebih dulu. Untuk langganan yang diperpanjang otomatis, hak akses berakhir setelah masa tenggang, sehingga perpanjangan yang terlambat dikabarkan tidak mengunci pelanggan. Untuk langganan yang dibatalkan dan masa coba, batasnya akhir periode itu sendiri. Bekerja luring tidak memperpanjang langganan yang sudah habis.
4. Bila hak akses berakhir, server menjawab `subscription_required` dengan kode 403, bukan 401 yang berarti sesi dicabut. Aplikasi menampilkan layar langganan, bukan layar login, dan sesi login tidak dihapus.
5. Setelah tombol **Berlangganan** ditekan, aplikasi memeriksa server tiap 10 detik selama paling lama 5 menit. Sesudah itu pengguna memakai **Periksa lagi**.

**Masa coba berulang.** Menghapus akun lalu mendaftar lagi tidak boleh memberi masa coba baru. Server menyimpan sidik satu arah berkunci (HMAC) dari id akun penyedia, hanya untuk ini, selama jangka waktu yang ditulis di pemberitahuan privasi. Dasar hukumnya ikut diperiksa ahli hukum.

Yang berubah:

| Bagian | Perubahan |
|---|---|
| `wangungis-cloud` | Tabel langganan, webhook, halaman bayar dan kelola langganan, saklar masa A/B/C; endpoint `/v2/` untuk status langganan, dengan endpoint lama tetap sama bagi versi lama |
| crate `account` | Status baru untuk langganan berakhir; login berhasil walau belum berlangganan |
| `ui` | Layar langganan, peringatan, status di Bantuan > Akun; teks di 16 bahasa |
| `wangungis-automodel`, CLI, Python, dan MCP | Build resmi meminta akun yang sama seperti aplikasi **sejak pertama kali dipaketkan (v0.5.0)**, gratis pada masa A. Tanpa ini, versi awalnya menjadi jalan masuk gratis selamanya. Build dari sumber tetap tanpa login |

**Alat tanpa jendela.** Spec v0.5.0 menetapkan cara alat baris perintah memperbarui token, karena di macOS kunci sesi terikat pada program yang membuatnya, dan cara login di server tanpa browser.

**Versi lama.** v0.3 sampai v0.5.2 tidak mengenal `subscription_required`. Bila server berhenti memberi token, versi itu tetap terkunci paling lama 7 hari kemudian, tetapi pesannya menyuruh pengguna terhubung ke internet. Karena itu dukungan langganan dirilis lebih awal dengan saklar mati, dan pengumuman masa B meminta pengguna memperbarui aplikasi.

**Bila server atau penyedia pembayaran mati**, token yang masih berlaku tetap jalan. Kegagalan jaringan tidak pernah dibaca sebagai "langganan berakhir".

## Penyedia pembayaran

Usulan: penyedia berjenis *merchant of record*, yaitu pihak yang menjadi penjual resmi dan mengurus pajak penjualan di negara pembeli. Dicek 2026-12-24:

| | Polar | Paddle | Midtrans atau Xendit |
|---|---|---|---|
| Penjual dari Indonesia | [Ada di daftar negara pencairan](https://polar.sh/docs/merchant-of-record/supported-countries) | [Tidak ada di daftar yang ditolak](https://www.paddle.com/help/start/intro-to-paddle/which-countries-are-supported-by-paddle) | Ya |
| Perorangan tanpa badan usaha | Boleh bila Stripe Connect Express mendukungnya di negara itu; belum dipastikan untuk Indonesia | Belum ditemukan | Belum diperiksa |
| Biaya dasar | [5% + $0,50](https://polar.sh/docs/merchant-of-record/fees), kartu non-AS +1,5% | [5% + $0,50](https://www.paddle.com/pricing) | Berbeda per metode bayar |
| Pajak luar negeri | Diurus penyedia | Diurus penyedia | Diurus sendiri |

Pilihan akhir ditulis di ADR setelah pemilik memastikan akunnya diterima. Biaya tetap $0,50 terasa besar pada harga bulanan yang rendah, jadi paket tahunan perlu ada.

## Data pribadi

Server menambah penyimpanan: id pelanggan di penyedia, status, dan tanggal akhir periode. Pemberitahuan privasi diperbarui sebelum data itu dikumpulkan, dan persetujuan transfer data ke penyedia di luar negeri diminta terpisah sebelum pembayaran. Ekspor data akun memuatnya. Menghapus akun membatalkan langganan lebih dulu; bila pembatalan gagal, pengguna diberi tahu dan akun belum dihapus.

## Uji

Semua uji memakai mode uji penyedia dan server uji, tanpa uang sungguhan.

- Setiap perpindahan keadaan di tabel, termasuk webhook palsu, ganda, terlambat, dan tidak berurutan.
- Jam komputer dimundurkan, luring lebih dari 7 hari, dan server mati.
- Terkunci saat ada pekerjaan belum disimpan: Simpan dan Ekspor tetap jalan.
- Bayar setelah terkunci: aplikasi terbuka lagi dalam 1 menit setelah server menerima kabar pembayaran.
- Saklar mati: perilaku sama dengan v0.4.
- Pelanggan aktif melewati tanggal perpanjangan saat webhook terlambat atau komputernya luring.
- Hapus akun lalu daftar lagi: masa coba tidak terulang.
- Semua versi resmi dari v0.3 sampai v0.5.2 terhadap server baru.

## Yang harus dilakukan pemilik

Claude tidak membuat akun dan tidak memegang kredensial.

1. Menetapkan harga, mata uang, dan paket bulanan atau tahunan.
2. Memastikan status usaha, pajak, dan izin menerima penghasilan di negara tempat tinggal.
3. Membuat akun penyedia dan memasang kuncinya sebagai secret di server.
4. Meminta pemeriksaan hukum atas model langganan, syarat layanan, dan kebijakan pengembalian dana, sebelum tahap 6 dikodekan. Biayanya belum diketahui.
5. Menyediakan sertifikat penandatanganan untuk macOS dan Windows.
6. Mendaftarkan merek WangunGIS, karena merek adalah pelindung utama build resmi.
7. Menyalakan masa B dan C.

## Keputusan pemilik

1. Syarat masa B (500 akun aktif) dan lama pengumuman (60 hari).
2. Masa coba 14 hari dan tenggang bayar 7 hari.
3. Pengguna lama: ikut membayar setelah pengumuman (usulan), atau mendapat harga khusus.
4. Pelajar dan peneliti: membayar sama, atau mendapat paket gratis. `produk.md` sekarang menjanjikan aplikasi gratis dan menyebut mahasiswa sebagai pengguna sasaran, jadi teksnya harus diubah sebelum masa B.
5. Login untuk `wangungis-automodel`, CLI, dan MCP sejak v0.5.0 (usulan), atau alat itu tetap bebas.
