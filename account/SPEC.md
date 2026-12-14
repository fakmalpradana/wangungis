# SPEC — `account` (wangungis-account)

## Tujuan
Klien akun dan lisensi untuk ADR-015. Crate ini tidak punya UI dan tidak memanggil GPU. Ia memverifikasi token lisensi secara luring, menyimpan state lokal, dan bicara ke server akun (`wangungis-cloud`) sesuai `PROTOCOL.md` di repo server. Gerbang di aplikasi (kapan menampilkan layar login, kapan mengunci) ada di `ui`, bukan di sini.

## API publik
- `Config { url, keys }`:
  - `parse(url, keys_str)`: `keys_str` berformat `kid:b64url(kunci 32 byte)`, dipisah koma. URL tanpa garis miring akhir. Salah format menghasilkan `Error::Config`.
  - `from_build()`: membaca `WANGUNGIS_ACCOUNT_URL` dan `WANGUNGIS_LICENCE_PUBKEY` lewat `option_env!`. `None` bila salah satu hilang, kosong, atau tidak valid (build dev, test, fork).
- `verify(token, keys, device_id, now) -> Result<Licence, VerifyError>`:
  - Urutan cek: bentuk (`Malformed`), `kid` (`UnknownKey`), tanda tangan (`BadSignature`), `v == 1` (`Version`), `dev` (`WrongDevice`), `now < exp` (`Expired`).
  - Tidak pernah panik untuk input apa pun (diuji dengan proptest).
- `Licence { sub, dev, plan, iat, exp }`.
- `Store`:
  - `open(dir)` (keychain di macOS/Windows, berkas `session` di OS lain) dan `open_with_file_secrets(dir)` (untuk test).
  - `device_id()`: UUID v4 di `device_id`, dibuat sekali.
  - `licence()`, `set_licence()`, `clear_licence()`: berkas `licence`.
  - `refresh_token()`, `set_refresh_token()`, `clear_refresh_token()`: keychain (service `wangungis`, user = device id) atau berkas `session` (mode 0600 di unix).
  - `guarded_now(sys_now)`: penjaga jam (berkas `clock`).
- `Status { SignedOut, Valid(Licence), Expired, Revoked }`.
- `status(cfg, store, sys_now) -> Status`: luring. Galat selain kedaluwarsa (tanda tangan, perangkat, kunci, versi, rusak) dibaca sebagai `SignedOut`.
- `refresh(cfg, store, sys_now) -> Result<Status, Error>`: `POST /licence/refresh`. 401 menghapus refresh token dan licence lalu mengembalikan `Revoked`. Galat jaringan menjadi `Error::Network`; pemanggil mempertahankan status luring.
- `login(cfg, store, provider, device_name, open, timeout) -> Result<Licence, Error>`: PKCE S256 lewat loopback `127.0.0.1:0` (RFC 8252). `open` menerima URL `/auth/start`; UI memakai `open_browser`. Pemanggil harus sudah menampilkan pemberitahuan privasi dan mendapat persetujuan transfer data, karena `consent_transfer: true` dikirim ke server.
- `devices`, `revoke_device`, `export` (teks JSON dari server), `delete_account` (server, lalu lokal), `logout` (hanya lokal).
- `Error { Network, Server(String), Denied, Timeout, StateMismatch, Verify(VerifyError), Io(String), Config(String) }`. `Config` ditambahkan di luar daftar awal untuk galat `Config::parse`.
- `unix_now()`, `open_browser(url)`: `open`, `rundll32 url.dll,FileProtocolHandler` atau `xdg-open`, tanpa menunggu. Tanpa penanganan WSL.
- TLS: rustls dengan provider `ring` yang diberikan eksplisit ke agen `ureq`; tidak ada default global.

## Invariant
- Klien tidak memuat rahasia. Kunci publik datang dari build.
- Token diterima hanya bila lolos semua cek `verify`. Waktu yang dipakai status selalu lewat `guarded_now`.
- Penjaga jam: menyimpan waktu terbesar yang pernah dilihat. Bila `sys_now + 300 < terbesar`, `guarded_now` mengembalikan `u64::MAX`, jadi semua token kedaluwarsa. Penulisan berkas `clock` bersifat best effort.
- Setelah `login` atau `refresh` berhasil, berkas `clock` diset ke `iat` token baru (waktu server). Token baru diverifikasi dengan jam sistem mentah, supaya satu refresh daring memulihkan penjaga setelah jam pernah dimajukan.
- `device_id` tidak pernah berubah selama berkas ada. Berkas kosong atau rusak dibuat ulang.
- Berkas `session` selalu 0600 di unix, juga bila sudah ada dengan mode lebih longgar.
- Semua panggilan HTTP punya batas waktu total 15 detik. Satu agen per panggilan, tanpa pool koneksi.
- Callback loopback: hanya `GET /callback` yang diproses; path lain dijawab 404 dan ditunggu terus. `state` yang tidak sama menghentikan login (`StateMismatch`). Port hanya di 127.0.0.1.
- PKCE: verifier 43 karakter dari dua UUID v4 (tanpa dependensi RNG baru), challenge `b64url(sha256(verifier))`. `sha2` sudah ada di pohon lewat `ed25519-dalek`.

## Non-goals
- Tidak ada UI, scheduler refresh, atau gerbang fitur. `ui` yang memanggil `refresh` saat mulai dan tiap 24 jam.
- Tidak ada pengelolaan kunci privat atau penerbitan token.
- Tidak ada sidik jari hardware.
- Tidak ada enkripsi berkas `.hew` atau penguncian data pengguna.
- `logout` tidak mencabut perangkat di server.
- Tidak ada Secret Service Linux (D-Bus).
