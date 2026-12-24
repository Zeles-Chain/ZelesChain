# Contoh: hello-counter

Rencana contoh smart contract pertama ZELES: counter sederhana dalam Rust
yang dikompilasi ke WASM.

Status: **belum dibangun** dan sengaja tidak dimasukkan ke Cargo workspace
sampai runtime WASM dan `zeles-contract` tersedia (Fase 3).

Contoh ini nanti menunjukkan:

- Inisialisasi contract dan penyimpanan nilai counter.
- Method `bump` untuk menambah nilai dan `value` untuk membaca.
- Event saat nilai berubah.
- Deploy dan call dari CLI `zeles`, lalu verifikasi source di explorer.
