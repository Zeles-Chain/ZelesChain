# ZELES Faucet

Faucet khusus testnet untuk membagikan testnet ZEL.

Status: **belum dibangun**. Folder ini adalah penanda rencana.

Model hybrid yang terkunci:

- Pengguna umum: 10 testnet ZEL per 24 jam, cukup captcha dan alamat `zel...`.
- Developer terverifikasi GitHub: 100 testnet ZEL per 24 jam.
- Calon validator: alokasi terpisah lewat jalur kurasi, bukan faucet publik.

Token testnet tidak bernilai dan jaringan testnet dapat di-reset. Halaman
faucet dan wallet harus memberi label testnet yang jelas.

Rencana perlindungan: captcha, rate limit per alamat dan IP, cooldown 24 jam,
penolakan untuk alamat yang saldonya sudah di atas batas, anggaran harian
maksimum, akun panas bersaldo terbatas yang diisi ulang dari alokasi genesis
testnet, kunci akun faucet sebagai secret di server, antrean claim berurutan
agar nonce tidak tabrakan, dan alert saat saldo faucet menipis.
