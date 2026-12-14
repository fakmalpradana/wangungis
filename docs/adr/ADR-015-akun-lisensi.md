# ADR-015: Akun, batas perangkat, dan token lisensi (open-core)

- Status: **Diterima** 2026-12-14. Arah dipilih pemilik: open-core, 2 perangkat, free tier terkelola, tenggang luring 7 hari. Rincian teknis diputuskan agen atas delegasi pemilik 2026-12-14 ("untuk decision putuskan yang terbaik").
- Riset: [`docs/research/akun-lisensi.md`](../research/akun-lisensi.md).

## Konteks
Pemilik ingin aplikasi gratis di awal, tetapi wajib login dengan akun dan terhubung ke internet. Setelah fitur kaya dan pengguna banyak, aplikasi menjadi berbayar. Satu akun dibatasi jumlah perangkatnya, dan aplikasi perlu terlindung dari duplikasi oleh agen AI lain.

Fakta yang mengikat:
- Klien memakai kernel Hew yang AGPL-3.0-only (ADR-005), dan ada kontributor lain. Klien tetap AGPL.
- AGPL §3 menyatakan kode berlisensi ini bukan "effective technological measure". Artinya siapa pun boleh membuang pemeriksaan login dari fork-nya, secara legal.
- AGPL §7(e) mengizinkan kita menolak memberi hak merek, sehingga fork wajib berganti nama.

## Keputusan
**Model open-core:**
- Klien desktop (repo ini) tetap AGPL-3.0-only dan tidak memuat rahasia apa pun.
- Server akun berada di repo privat terpisah, `wangungis-cloud`. Kodenya milik pemilik, bukan turunan kode AGPL.
- Fitur berbayar nanti juga hidup di server: sinkronisasi, pemrosesan berat, data.

**Server:**
- **Platform:** Cloudflare Workers + D1.
  - Tidak pernah dijeda saat sepi. Supabase free tier menjeda proyek yang tidak aktif.
  - Free tier: 100.000 request/hari.
  - Langkah berbayar pertama $5/bulan.
- **Login:** OAuth Google dan GitHub, ditangani Worker sendiri.
  - Tanpa kata sandi, jadi tidak ada hashing password di batas CPU 10 ms Workers, dan tidak ada kebocoran kata sandi.
  - Email ajaib (magic link) menyusul bila diminta pengguna.

**Alur login desktop (RFC 8252):**
1. Aplikasi membuka port loopback `127.0.0.1:0`, lalu membuka browser sistem ke `GET /auth/start` dengan parameter `provider`, `redirect_uri=http://127.0.0.1:<port>/callback`, `code_challenge` (PKCE S256) dan `state`.
2. Worker menjalankan OAuth ke penyedia, lalu mengalihkan ke loopback dengan kode sekali pakai (berlaku 60 detik).
3. Aplikasi memanggil `POST /auth/token` dengan kode, `code_verifier`, `device_id` dan nama perangkat. Hasilnya `refresh_token` dan token lisensi.

**Batas perangkat:**
- Satu akun maksimal **2 perangkat aktif**.
- Registrasi perangkat ketiga mencabut perangkat dengan `last_seen` paling lama, dalam satu transaksi D1. Refresh token perangkat yang dicabut ikut dihapus.
- `device_id` adalah UUID acak yang disimpan di `~/.wangungis/device_id`. Tidak ada sidik jari hardware, demi privasi.

**Token lisensi:**
- Format: `base64url(payload JSON) "." base64url(tanda tangan Ed25519 atas byte payload)`.
- Payload: `{"v":1,"kid":..,"sub":..,"dev":..,"plan":"free","iat":..,"exp":..}`, dengan `exp = iat + 7 hari`.
- Klien memverifikasi secara luring dengan kunci publik yang disematkan saat build. `kid` memungkinkan rotasi kunci.
- Kunci privat hanya ada sebagai secret Worker.

**Refresh:**
- `POST /licence/refresh` dengan refresh token dijalankan saat aplikasi mulai dan tiap 24 jam, di thread latar.
- Gagal jaringan tidak mengganggu selama token belum kedaluwarsa. Perangkat yang dicabut menerima `revoked`.

**Penjaga jam:**
- Klien menyimpan waktu terbesar yang pernah dilihat.
- Jam sistem yang mundur lebih dari 5 menit dianggap kedaluwarsa, sehingga aplikasi wajib refresh daring.

**Penyimpanan:**
- Refresh token disimpan di keychain OS: macOS Keychain dan Windows Credential Manager, lewat `keyring`.
- Di Linux disimpan di `~/.wangungis/session` dengan mode `0600`. Secret Service lewat D-Bus tidak selalu ada dan menambah dependensi C.
- Token lisensi tidak rahasia, karena sudah ditandatangani. Ia disimpan di `~/.wangungis/licence`.

**Gerbang di klien:**
- **Kapan aktif:** hanya bila build memuat konfigurasi akun lewat `WANGUNGIS_ACCOUNT_URL` dan `WANGUNGIS_LICENCE_PUBKEY` saat kompilasi. Workflow `binaries` mengisinya dari GitHub repository variables dan gagal pada tag bila kosong.
- **Build tanpa konfigurasi** (dev, test, fork) berjalan tanpa login dan menampilkan "layanan akun tidak dikonfigurasi" di Bantuan → Akun.
- **Data pengguna tidak pernah disandera:** saat terkunci, proyek yang terbuka tetap bisa disimpan dan diekspor. Berkas `.hew` tidak pernah dienkripsi atau dikunci.

**Privasi (UU 27/2022 PDP):**
- Data yang disimpan hanya:
  - id akun dari penyedia;
  - email;
  - nama perangkat;
  - `device_id`;
  - `created_at` / `last_seen`.
- **Persetujuan:** layar login menampilkan pemberitahuan privasi, termasuk persetujuan eksplisit atas transfer data ke luar Indonesia (Pasal 56). Persetujuan ini terpisah, tidak digabung dengan syarat lain.
- **Hak pengguna:** endpoint `GET /account/export` dan `POST /account/delete`, juga tersedia di menu Bantuan → Akun.
- **Prosedur kebocoran:** pemberitahuan 3×24 jam, didokumentasikan di repo server.

**Anti-duplikasi:**
- `TRADEMARK.md`: nama dan logo hanya untuk build resmi.
- Pendaftaran merek DJKI kelas 9 (lalu 42) oleh pemilik.
- Pemindaian rahasia `gitleaks` di CI.
- Unduhan resmi hanya dari GitHub Releases, dengan `.sha256`.

## Dependensi baru (klien, crate `account`)
| Crate | Versi | Lisensi | Alasan |
|---|---|---|---|
| `ureq` (`rustls-no-provider`, tanpa gzip) | 3 | MIT OR Apache-2.0 | HTTP sinkron kecil tanpa Tokio |
| `rustls` (`ring`, `std`, `tls12`) | 0.23 | Apache-2.0 OR ISC OR MIT | TLS dengan provider `ring`; `aws-lc-rs` bawaan `ureq` butuh cmake/C dan berisiko di runner Windows |
| `ed25519-dalek` | 3 | BSD-3-Clause | verifikasi token luring |
| `base64` | 0.22+ | MIT OR Apache-2.0 | format token |
| `keyring` | 3 (`apple-native`, `windows-native`) | MIT OR Apache-2.0 | keychain OS, hanya macOS/Windows |

Browser sistem dibuka lewat `std::process::Command` (`open`, `rundll32 url.dll,FileProtocolHandler`, `xdg-open`); crate `webbrowser` ditolak karena menarik `url` dan seluruh ICU. `sha2` untuk PKCE adalah paket yang sama yang sudah ditarik `ed25519-dalek`. `uuid` dan `serde_json` sudah ada di pohon dependensi. `reqwest` ditolak karena menarik `hyper` dan `tokio`. `keyring` 4 ditolak karena backend-nya dipecah ke crate store terpisah, sedangkan versi 3 cukup untuk dua OS.

## Konsekuensi
- **Batas jujur:** login hanya menghalangi pengguna biasa. Fork boleh membuangnya secara legal, dan itu tidak dicegah. Yang dilindungi adalah merek, build resmi, dan layanan server.
- **Titik gagal baru:** server mati berarti tidak bisa login baru, tetapi pengguna yang sudah login tetap jalan sampai 7 hari.
- **Biaya:** free tier Cloudflare dapat berubah. Saat pengguna banyak, biaya mulai $5/bulan.
- **SignPath Foundation:** syaratnya melarang komponen proprietary dari pihak terafiliasi. Aplikasi yang wajib login ke server tertutup milik pemilik berisiko ditolak (asumsi, diuji saat mendaftar dengan arsitektur diungkap terbuka). Rencana cadangan: sertifikat code signing sendiri setelah ada pendapatan.
- **Langkah pemilik** (agen tidak membuat akun dan tidak memegang kredensial):
  - membuat akun Cloudflare;
  - membuat aplikasi OAuth Google dan GitHub;
  - `wrangler secret put` untuk kunci privat dan secret OAuth;
  - mengisi repository variables;
  - mendaftarkan merek.

## Alternatif ditolak
- **Klien proprietary:** butuh lisensi komersial Hew atau mengganti kernel, persetujuan kontributor, dan sertifikat berbayar.
- **Supabase Auth:** proyek free tier dijeda saat tidak aktif, dan langkah berbayarnya $25/bulan.
- **Appwrite Cloud:** alasan serupa.
- **Device Authorization Grant (RFC 8628):** lebih banyak langkah bagi pengguna. Disimpan sebagai cadangan bila port loopback diblokir.
- **Sidik jari hardware:** lebih sulit dipalsukan, tetapi data pribadi tambahan dan rapuh saat hardware berganti.

Ini bukan nasihat hukum.
