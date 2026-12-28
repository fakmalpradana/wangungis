# SPEC — `account` (wangungis-account)

## Tujuan
Klien akun dan lisensi untuk ADR-015. Crate ini tidak punya UI dan tidak memanggil GPU. Ia memverifikasi token lisensi secara luring, menyimpan state lokal, dan bicara ke server akun (`wangungis-cloud`) sesuai `PROTOCOL.md` di repo server. Gerbang di aplikasi (kapan menampilkan layar login, kapan mengunci) ada di `ui`, bukan di sini.

## API publik
- `Config { url, keys }`:
  - `parse(url, keys_str)`: `keys_str` berformat `kid:b64url(kunci 32 byte)`, dipisah koma. URL harus `https://`; `http://` hanya untuk host `127.0.0.1`, `[::1]`, `localhost`. Ditolak: garis miring akhir, spasi, tanda kutip, karakter kontrol, userinfo (`@`), query, fragment. Salah format menghasilkan `Error::Config`.
  - `from_build()`: membaca `WANGUNGIS_ACCOUNT_URL` dan `WANGUNGIS_LICENCE_PUBKEY` lewat `option_env!`. `None` bila salah satu hilang, kosong, atau tidak valid (build dev, test, fork).
- `verify(token, keys, device_id, now) -> Result<Licence, VerifyError>`:
  - Urutan cek: bentuk (`Malformed`), `kid` (`UnknownKey`), tanda tangan (`BadSignature`), `v == 1` (`Version`), `dev` (`WrongDevice`), `now < exp` (`Expired`).
  - Tidak pernah panik untuk input apa pun (diuji dengan proptest).
- `Licence { sub, dev, plan, iat, exp }`.
- `Store`:
  - `open(dir)` (keychain di macOS/Windows, berkas `session` di OS lain) dan `open_with_file_secrets(dir)` (untuk test).
  - `device_id()`: UUID v4 huruf kecil bertanda hubung di `device_id`, dibuat sekali (`create_new`; bila sudah ada, dibaca ulang dan dinormalkan). Berkas yang ada tapi bukan UUID menghasilkan `Error::Io` (rusak), tidak pernah ditimpa.
  - `licence()`, `set_licence()`, `clear_licence()`: berkas `licence`.
  - `refresh_token()`, `set_refresh_token()`, `clear_refresh_token()`: keychain (service `wangungis`, user = device id) atau berkas `session` (mode 0600 di unix). Di macOS entri terikat pada binary yang membuatnya, jadi setelah app diperbarui entri lama tidak bisa dibaca tanpa izin pengguna atau diganti di tempat. Karena itu penghapusan memakai `/usr/bin/security` (tidak membaca isi, tidak menerima rahasia, dan galatnya dilaporkan), dan penyimpanan selalu menghapus entri lama dulu.
  - `guarded_now(sys_now)`: penjaga jam (berkas `clock`).
- `Status { SignedOut, Valid(Licence), Expired, Revoked }`.
- `status(cfg, store, sys_now) -> Status`: luring. Galat selain kedaluwarsa (tanda tangan, perangkat, kunci, versi, rusak) dibaca sebagai `SignedOut`.
- `peek_status(cfg, dir, sys_now) -> Status`: sama dengan `status`, tetapi hanya membaca, untuk program lain di komputer yang sama (`wangungis-automodel`). Tidak ada berkas atau folder yang dibuat atau ditulis (juga `device_id` dan `clock`), tanpa keychain dan tanpa jaringan. Jam yang dimundurkan tetap terbaca `Expired` menurut berkas `clock` yang ditulis aplikasi. `device_id` yang hilang atau rusak dibaca `SignedOut`.
- `refresh(cfg, store, sys_now) -> Result<Status, Error>`: `POST /licence/refresh`. Hanya 401 dengan badan JSON `{"error":"revoked"}` menghapus refresh token dan licence lalu mengembalikan `Revoked`. 401 lain (portal captive, proxy) dan status non-2xx lain menjadi `Error::Server` dan state lokal dipertahankan. Galat jaringan menjadi `Error::Network`; pemanggil mempertahankan status luring. Tanpa berkas `licence` hasilnya `SignedOut` tanpa menghubungi server, jadi token yang gagal dihapus saat keluar tidak membuat pengguna masuk lagi. Bila berkas `licence` berubah selama menunggu jawaban (keluar atau login lagi), jawaban itu diabaikan dan state lokal tidak disentuh.
- `login(cfg, store, provider, device_name, open, timeout) -> Result<Licence, Error>`: PKCE S256 lewat loopback `127.0.0.1:0` (RFC 8252). `open` menerima URL `/auth/start`; UI memakai `open_browser`. Pemanggil harus sudah menampilkan pemberitahuan privasi dan mendapat persetujuan transfer data, karena `consent_transfer: true` dikirim ke server.
- `devices`, `revoke_device`, `export` (teks JSON dari server), `delete_account` (server, lalu lokal), `logout` (hanya lokal; menjalankan kedua penghapusan lalu mengembalikan galat pertama).
- `Error { Network, Server(String), Denied, Timeout, StateMismatch, Verify(VerifyError), Io(String), Config(String) }`. `Config` ditambahkan di luar daftar awal untuk galat `Config::parse`.
- `unix_now()`, `open_browser(url)`: hanya URL `http(s)://` tanpa spasi, kutip, atau karakter kontrol (selain itu `InvalidInput`); `open`, `rundll32 url.dll,FileProtocolHandler` atau `xdg-open`, tanpa menunggu. Tanpa penanganan WSL.
- TLS: rustls dengan provider `ring` yang diberikan eksplisit ke agen `ureq`; tidak ada default global.

## Invariant
- Klien tidak memuat rahasia. Kunci publik datang dari build.
- Token diterima hanya bila lolos semua cek `verify`. Waktu yang dipakai status selalu lewat `guarded_now`.
- Penjaga jam berjangkar pada waktu LOKAL: menyimpan `sys_now` terbesar yang pernah dilihat. Bila `sys_now + 300 < terbesar`, `guarded_now` mengembalikan `u64::MAX`, jadi semua token kedaluwarsa. Penulisan berkas `clock` bersifat best effort.
- Setelah `login` atau `refresh` berhasil, berkas `clock` diset ke `sys_now` (bukan `iat`), dan token baru diverifikasi dengan `sys_now` mentah. Selisih tetap jam klien-server tidak mengunci pengguna; jam yang pernah dimajukan pulih setelah satu refresh daring.
- `login`: licence diverifikasi di memori, refresh token disimpan DULU, lalu `licence` dan `clock`. Bila salah satunya gagal disimpan, seluruh sesi lokal dihapus dan galat dikembalikan.
- Perubahan sesi lokal (`login`, `refresh`, `logout`) memakai satu mutex proses, yang tidak pernah dipegang selama panggilan jaringan.
- Berkas `licence`, `clock`, dan `session` ditulis atomik: berkas sementara di direktori yang sama (mode 0600 di unix), `sync_all`, lalu `rename`. Jadi `session` selalu 0600 juga bila sudah ada dengan mode lebih longgar.
- Semua panggilan HTTP punya batas waktu total 15 detik, tanpa redirect (3xx menjadi `Error::Server`, badan POST tidak dikirim ulang). Satu agen per panggilan, tanpa pool koneksi.
- Callback loopback: hanya `GET /callback` dengan `state` yang cocok mengakhiri penantian. Path lain dijawab 404, `state` salah atau hilang dijawab 400, dan penantian berlanjut. Respons `error` menampilkan halaman galat, bukan halaman "selesai". Batas waktu dicek tiap iterasi; membaca satu koneksi dibatasi `min(5 detik, sisa timeout)`, jadi koneksi lambat tidak menahan login melewati timeout. Port hanya di 127.0.0.1.
- PKCE: verifier 43 karakter dari dua UUID v4 (tanpa dependensi RNG baru), challenge `b64url(sha256(verifier))`. `sha2` sudah ada di pohon lewat `ed25519-dalek`.

## Non-goals
- Tidak ada UI, scheduler refresh, atau gerbang fitur. `ui` yang memanggil `refresh` saat mulai dan tiap 24 jam.
- Tidak ada pengelolaan kunci privat atau penerbitan token.
- Tidak ada sidik jari hardware.
- Tidak ada enkripsi berkas `.hew` atau penguncian data pengguna.
- `logout` tidak mencabut perangkat di server.
- Tidak ada Secret Service Linux (D-Bus).
