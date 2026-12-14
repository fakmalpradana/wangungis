# Riset: akun, lisensi, privasi, merek (2026-12-14)

Ringkasan dari riset Gemini (agy, read-only, pencarian web), diperiksa Opus. Semua angka dicek per 2026-12-14. Klaim tanpa sumber primer ditandai "asumsi". Dipakai oleh [ADR-015](../adr/ADR-015-akun-lisensi.md).

## Free tier penyedia server
| | Supabase | Cloudflare Workers + D1 | Appwrite Cloud |
|---|---|---|---|
| Batas gratis | 50.000 MAU, 500 MB Postgres, 500 ribu pemanggilan Edge Function/bulan, maksimal 2 proyek | 100.000 request/hari, CPU 10 ms/request, tanpa batas MAU (auth dibuat sendiri) | serupa Supabase |
| Dijeda saat sepi | ya, proyek free tier dijeda bila tidak aktif | tidak | ya (asumsi) |
| Langkah berbayar pertama | $25/bulan | $5/bulan | $15–25/bulan (asumsi) |
| Kunci rahasia | secret Edge Function | `wrangler secret put` | variabel environment |

Catatan Workers:
- Impor kunci privat Ed25519 mentah terbatas. Simpan dalam format PKCS#8 atau JWK, atau tanda tangani dengan pustaka JS murni.
- Batas CPU 10 ms membuat hashing kata sandi tidak cocok, sehingga login dibuat tanpa kata sandi (OAuth).

## Alur login desktop
- RFC 8252 (Authorization Code + PKCE + browser sistem + redirect loopback `http://127.0.0.1:<port>`) adalah praktik yang dianjurkan untuk aplikasi GUI desktop: <https://www.rfc-editor.org/rfc/rfc8252>.
- RFC 8628 (device code) untuk perangkat tanpa browser. Lebih banyak langkah pengguna, jadi hanya sebagai cadangan.
- Supabase mendukung PKCE dengan loopback, tetapi pola allowlist port-nya dilaporkan tidak konsisten. Ini salah satu alasan memilih Worker sendiri.

## Crate Rust (lisensi kompatibel AGPL-3.0)
| Crate | Versi | Lisensi | Catatan |
|---|---|---|---|
| `ureq` | 3.6.0 | MIT OR Apache-2.0 | rustls, tanpa Tokio, ringan |
| `reqwest` (blocking) | 0.13.5 | MIT OR Apache-2.0 | menarik `hyper` + `tokio`, ditolak |
| `ed25519-dalek` | 3.0.0 (MSRV 1.85) | BSD-3-Clause | ringan |
| `webbrowser` | 1.2.8 | MIT OR Apache-2.0 | khusus membuka URL di browser |
| `keyring` | 3.6.3 / 4.2.0 | MIT OR Apache-2.0 | di Linux tanpa Secret Service, backend D-Bus gagal; `keyutils` tidak bertahan setelah reboot |
| `uuid` | 1.29 | MIT OR Apache-2.0 | sudah ada di pohon dependensi |

Versi dicek ulang Opus dengan `cargo search` / `cargo info`.

## UU 27/2022 PDP (untuk email, nama perangkat, last_seen)
- **Pemberitahuan privasi** saat pengumpulan: pengendali, dasar hukum, tujuan, masa simpan, hak subjek.
- **Persetujuan:** eksplisit, tidak digabung dengan syarat lain, bisa ditarik.
- **Hak subjek:** akses, salinan, koreksi, hapus, tarik persetujuan, portabilitas. Tenggat operasional 3×24 jam.
- **Transfer ke luar negeri (Pasal 56):**
  1. negara tujuan setara;
  2. bila tidak, perlindungan yang mengikat;
  3. bila tidak ada keduanya, persetujuan eksplisit.

  Server Cloudflare berada di luar Indonesia, jadi diminta persetujuan eksplisit.
- **Kebocoran data:** pemberitahuan tertulis dalam 3×24 jam ke subjek dan otoritas (Komdigi sementara Lembaga PDP belum terbentuk).
- **Sanksi:** denda administratif sampai 2% pendapatan tahunan.

## SignPath Foundation
Syarat (<https://signpath.org/terms>):
- lisensi OSI tanpa dual-licensing komersial;
- tanpa komponen proprietary, terutama dari pengelola atau pihak terafiliasinya.

Klien AGPL murni secara harfiah memenuhi syarat. Namun aplikasi yang wajib login ke server tertutup milik pemilik berisiko ditolak atau dicabut (asumsi). Ungkap arsitektur saat mendaftar.

## Merek DJKI
- **Alur:**
  1. cek PDKI;
  2. ajukan di `merek.dgip.go.id`;
  3. bayar;
  4. pemeriksaan formalitas;
  5. pengumuman 2 bulan;
  6. pemeriksaan substantif;
  7. sertifikat (perlindungan 10 tahun).
- **Biaya per kelas** (PP 30/2026, berlaku 1 Agustus 2026): UMK Rp500.000; umum Rp2.800.000.
  - Syarat UMK: NIB usaha mikro/kecil (gratis lewat OSS) atau Perseroan Perorangan.
- **Kelas:** 9 untuk perangkat lunak yang diunduh; 42 untuk SaaS/layanan cloud.
- **Lama proses:** sekitar 9–12 bulan.

## AGPL dan duplikasi
Sumber: <https://www.gnu.org/licenses/agpl-3.0.html>.
- Fork yang didistribusikan wajib menyertakan source.
- §13: versi yang dimodifikasi dan dilayani lewat jaringan wajib menawarkan source ke penggunanya.
- §3: pemeriksaan login boleh dibuang dari fork, dan larangan pengelakan tidak berlaku.
- §7(e): hak merek boleh ditolak. Fork wajib memakai nama lain.
