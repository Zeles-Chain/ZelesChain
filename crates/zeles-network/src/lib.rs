//! Jaringan peer-to-peer ZELES (Fase 5: terautentikasi + terenkripsi).
//!
//! Transport TCP dengan handshake dan enkripsi sesi:
//!
//! 1. Kedua pihak bertukar hello berisi chain ID, alamat node, public key
//!    ML-DSA-44, kunci ephemeral X25519, nonce acak, dan alamat listen.
//! 2. Masing-masing menandatangani transkrip handshake dengan kunci
//!    ML-DSA-44-nya. Alamat harus cocok dengan derivasi public key dan
//!    harus ada di allowlist peer operator; selain itu koneksi ditutup
//!    sebelum pesan apa pun diterima.
//! 3. Kunci sesi diturunkan dari shared secret X25519 lewat HKDF-SHA256
//!    dengan salt hash transkrip; arah initiator→responder dan
//!    responder→initiator memakai kunci berbeda.
//! 4. Setiap pesan JSON dienkripsi ChaCha20-Poly1305 dengan nonce
//!    counter monoton per arah dan AAD counter+arah, dibingkai
//!    panjang u32 big-endian. Frame yang diubah, di-replay, atau
//!    urutannya salah gagal verifikasi dan koneksi ditutup.
//!
//! Discovery lingkaran kecil: daftar peer statis dari operator plus
//! peer exchange terbatas — peer terautentikasi membagikan daftar
//! listen/alamat yang ia kenal, dan node hanya menghubungi alamat yang
//! identitasnya ada di allowlist. Struktur ini disiapkan untuk diganti
//! discovery yang lebih besar nanti tanpa mengubah pesan consensus.
//!
//! Batasan jujur: ini fondasi transport aman untuk lingkaran kecil,
//! belum diaudit, belum ada NAT traversal, dan perlindungan DoS hanya
//! timeout handshake, batas ukuran frame, dan allowlist.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use x25519_dalek::{PublicKey as X25519Public, StaticSecret};
use zeles_crypto::KeypairZeles;
use zeles_types::{
    hex_decode, hex_encode, sha3_256, Block, DoubleSignEvidence, Proposal, TransferTx, Vote,
};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Batas ukuran satu pesan P2P (plaintext). Block dengan banyak transaksi
/// ML-DSA bisa beberapa MB; 16 MiB cukup untuk lingkaran kecil.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(90);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_DOMAIN: &[u8] = b"ZELES-P2P-HANDSHAKE-v1";

/// Pesan antar node ZELES (di dalam sesi terenkripsi).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        chain_id: String,
        height: u64,
        validator: Option<String>,
        listen: String,
    },
    /// Peer exchange terbatas: peer yang dikenal pengirim.
    Peers {
        peers: Vec<PeerInfo>,
    },
    Tx {
        tx: TransferTx,
    },
    Proposal {
        proposal: Proposal,
    },
    Vote {
        vote: Vote,
    },
    FinalBlock {
        block: Block,
    },
    Evidence {
        evidence: DoubleSignEvidence,
    },
    SyncRequest {
        from_height: u64,
    },
    SyncResponse {
        blocks: Vec<Block>,
    },
}

/// Satu peer yang dibagikan lewat peer exchange.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerInfo {
    pub listen: String,
    pub address: String,
}

/// Konfigurasi jaringan aman satu node.
pub struct NetworkConfig {
    /// Identitas node (validator memakai kunci validatornya; full node
    /// memakai kunci node sendiri).
    pub identity: Arc<KeypairZeles>,
    /// Alamat `zel...` peer yang boleh terhubung. Kosong = tolak semua.
    pub allowed_peers: HashSet<String>,
    pub chain_id: String,
    pub validator: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Hello {
    version: u32,
    chain_id: String,
    address: String,
    public_key: String,
    ephemeral: String,
    nonce: String,
    listen: String,
    validator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
}

fn hello_transcript(client: &Hello, server: &Hello) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(HANDSHAKE_DOMAIN);
    for hello in [client, server] {
        for field in [
            hello.chain_id.as_str(),
            hello.address.as_str(),
            hello.public_key.as_str(),
            hello.ephemeral.as_str(),
            hello.nonce.as_str(),
            hello.listen.as_str(),
            hello.validator.as_deref().unwrap_or(""),
        ] {
            out.extend_from_slice(&(field.len() as u32).to_be_bytes());
            out.extend_from_slice(field.as_bytes());
        }
    }
    out
}

fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes)
        .map_err(|e| std::io::Error::other(format!("entropi sistem gagal: {e}")))?;
    Ok(bytes)
}

fn write_line(stream: &mut TcpStream, line: &str) -> std::io::Result<()> {
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

fn read_line(stream: &mut TcpStream, max: usize) -> std::io::Result<String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if stream.read(&mut byte)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "koneksi ditutup saat handshake",
            ));
        }
        if byte[0] == b'\n' {
            break;
        }
        buf.push(byte[0]);
        if buf.len() > max {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "baris handshake terlalu besar",
            ));
        }
    }
    String::from_utf8(buf)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "handshake bukan UTF-8"))
}

/// Sesi terenkripsi satu arah kirim + satu arah terima.
struct Session {
    send_key: [u8; 32],
    recv_key: [u8; 32],
    send_counter: u64,
    recv_counter: u64,
    send_label: &'static [u8],
    recv_label: &'static [u8],
}

impl Session {
    fn nonce(counter: u64) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[4..].copy_from_slice(&counter.to_be_bytes());
        nonce
    }

    fn encrypt(&mut self, plaintext: &[u8]) -> std::io::Result<Vec<u8>> {
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.send_key));
        let counter = self.send_counter;
        let mut aad = self.send_label.to_vec();
        aad.extend_from_slice(&counter.to_be_bytes());
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&Self::nonce(counter)),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| std::io::Error::other("enkripsi sesi gagal"))?;
        self.send_counter += 1;
        Ok(ciphertext)
    }

    fn decrypt(&mut self, ciphertext: &[u8]) -> std::io::Result<Vec<u8>> {
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.recv_key));
        let counter = self.recv_counter;
        let mut aad = self.recv_label.to_vec();
        aad.extend_from_slice(&counter.to_be_bytes());
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&Self::nonce(counter)),
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "frame P2P gagal verifikasi (diubah/replay/salah urutan)",
                )
            })?;
        self.recv_counter += 1;
        Ok(plaintext)
    }
}

struct PeerConn {
    listen: String,
    address: String,
    initiator: String,
    stream: TcpStream,
    session: Session,
}

struct Inner {
    config: NetworkConfig,
    listen_addr: String,
    height_fn: Arc<dyn Fn() -> u64 + Send + Sync>,
    inbox_tx: Sender<Message>,
    conns: Mutex<Vec<Arc<Mutex<PeerConn>>>>,
    /// Listen peer yang ingin selalu terhubung (statis + hasil exchange).
    desired: Mutex<HashSet<String>>,
    /// Listen peer yang sedang punya koneksi hidup.
    connected_listen: Mutex<HashSet<String>>,
}

/// Pegangan jaringan: broadcast dan terima pesan masuk.
pub struct Network {
    inner: Arc<Inner>,
    pub inbox: Mutex<std::sync::mpsc::Receiver<Message>>,
}

impl Network {
    pub fn start(
        listen: &str,
        peers: &[String],
        config: NetworkConfig,
        height_fn: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(listen)?;
        let listen_addr = listener.local_addr()?.to_string();
        let (tx, inbox) = channel::<Message>();
        let inner = Arc::new(Inner {
            config,
            listen_addr: listen_addr.clone(),
            height_fn,
            inbox_tx: tx,
            conns: Mutex::new(Vec::new()),
            desired: Mutex::new(HashSet::new()),
            connected_listen: Mutex::new(HashSet::new()),
        });

        // Terima koneksi masuk: handshake dulu, baru pesan diterima.
        {
            let inner = Arc::clone(&inner);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let inner = Arc::clone(&inner);
                    std::thread::spawn(move || {
                        if let Err(error) = handle_connection(&inner, stream, false) {
                            eprintln!("koneksi P2P masuk ditolak/berakhir: {error}");
                        }
                    });
                }
            });
        }

        let network = Self {
            inner,
            inbox: Mutex::new(inbox),
        };
        for peer in peers {
            network.want_peer(peer);
        }
        Ok(network)
    }

    pub fn listen_addr(&self) -> &str {
        &self.inner.listen_addr
    }

    pub fn peer_count(&self) -> usize {
        self.inner.conns.lock().map(|c| c.len()).unwrap_or(0)
    }

    /// Daftarkan peer statis/discovery untuk selalu dihubungi (dengan
    /// retry + reconnect otomatis).
    pub fn want_peer(&self, peer: &str) {
        if peer == self.inner.listen_addr || peer.is_empty() {
            return;
        }
        let is_new = self
            .inner
            .desired
            .lock()
            .map(|mut desired| desired.insert(peer.to_string()))
            .unwrap_or(false);
        if !is_new {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let peer = peer.to_string();
        std::thread::spawn(move || loop {
            let connected = inner
                .connected_listen
                .lock()
                .map(|set| set.contains(&peer))
                .unwrap_or(false);
            if !connected {
                if let Ok(stream) = TcpStream::connect(&peer) {
                    if let Err(error) = handle_connection(&inner, stream, true) {
                        eprintln!("koneksi P2P ke {peer} berakhir: {error}");
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(700));
        });
    }

    /// Kompatibilitas pemanggil lama: peer dari Hello dihubungi balik.
    pub fn connect_peer(
        &self,
        peer: &str,
        _chain_id: &str,
        _validator: Option<String>,
        _height: u64,
    ) {
        // Sudah terhubung (mis. koneksi masuk dari peer itu): tidak perlu
        // koneksi kedua; pihak yang menghubungi akan reconnect sendiri.
        let connected = self
            .inner
            .connected_listen
            .lock()
            .map(|set| set.contains(peer))
            .unwrap_or(false);
        if !connected {
            self.want_peer(peer);
        }
    }

    /// Broadcast pesan terenkripsi ke semua peer terautentikasi.
    pub fn broadcast(&self, message: &Message) {
        let Ok(plaintext) = serde_json::to_vec(message) else {
            return;
        };
        if plaintext.len() > MAX_MESSAGE_BYTES {
            return;
        }
        let conns: Vec<_> = self
            .inner
            .conns
            .lock()
            .map(|conns| conns.clone())
            .unwrap_or_default();
        for conn in conns {
            if let Ok(mut conn) = conn.lock() {
                if send_frame(&mut conn, &plaintext).is_err() {
                    let _ = conn.stream.shutdown(std::net::Shutdown::Both);
                }
            }
        }
    }
}

fn send_frame(conn: &mut PeerConn, plaintext: &[u8]) -> std::io::Result<()> {
    let ciphertext = conn.session.encrypt(plaintext)?;
    conn.stream
        .write_all(&(ciphertext.len() as u32).to_be_bytes())?;
    conn.stream.write_all(&ciphertext)?;
    conn.stream.flush()
}

fn make_hello(inner: &Inner, ephemeral: &X25519Public) -> std::io::Result<Hello> {
    Ok(Hello {
        version: 1,
        chain_id: inner.config.chain_id.clone(),
        address: inner.config.identity.address().to_string(),
        public_key: inner.config.identity.public_key_hex(),
        ephemeral: hex_encode(ephemeral.as_bytes()),
        nonce: hex_encode(&random_bytes::<16>()?),
        listen: inner.listen_addr.clone(),
        validator: inner.config.validator.clone(),
        signature: None,
    })
}

fn verify_hello(inner: &Inner, hello: &Hello) -> std::io::Result<()> {
    let invalid =
        |msg: &str| std::io::Error::new(std::io::ErrorKind::PermissionDenied, msg.to_string());
    if hello.version != 1 {
        return Err(invalid("versi handshake P2P tidak didukung"));
    }
    if hello.chain_id != inner.config.chain_id {
        return Err(invalid("chain_id peer tidak cocok"));
    }
    if hello.address == inner.config.identity.address() {
        return Err(invalid("peer adalah diri sendiri"));
    }
    if !inner.config.allowed_peers.contains(&hello.address) {
        return Err(invalid("peer tidak ada di allowlist"));
    }
    let public_key =
        hex_decode(&hello.public_key).ok_or_else(|| invalid("public key peer bukan hex valid"))?;
    if zeles_crypto::address_from_public_key(&public_key) != hello.address {
        return Err(invalid("alamat peer tidak cocok dengan public key-nya"));
    }
    if let Some(validator) = &hello.validator {
        if validator != &hello.address {
            return Err(invalid(
                "identitas validator peer tidak cocok dengan alamat node",
            ));
        }
    }
    if hex_decode(&hello.ephemeral).map(|b| b.len()) != Some(32)
        || hex_decode(&hello.nonce).map(|b| b.len()) != Some(16)
    {
        return Err(invalid("ephemeral/nonce peer tidak valid"));
    }
    Ok(())
}

fn verify_signature(hello: &Hello, transcript: &[u8]) -> std::io::Result<()> {
    let public_key = hex_decode(&hello.public_key).unwrap_or_default();
    let signature = hello
        .signature
        .as_deref()
        .and_then(hex_decode)
        .unwrap_or_default();
    if !zeles_crypto::verify_signature(&public_key, transcript, &signature) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "tanda tangan handshake peer tidak valid",
        ));
    }
    Ok(())
}

/// Handshake + loop baca satu koneksi. `initiator` true untuk koneksi
/// keluar. Mengembalikan error saat koneksi berakhir/ditolak.
fn handle_connection(
    inner: &Arc<Inner>,
    mut stream: TcpStream,
    initiator: bool,
) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;

    let secret = StaticSecret::from(random_bytes::<32>()?);
    let ephemeral = X25519Public::from(&secret);
    let my_hello = make_hello(inner, &ephemeral)?;

    let (client_hello, server_hello);
    if initiator {
        write_line(&mut stream, &serde_json::to_string(&my_hello).unwrap())?;
        let line = read_line(&mut stream, 64 * 1024)?;
        let peer: Hello = serde_json::from_str(&line).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "hello peer tidak valid")
        })?;
        verify_hello(inner, &peer)?;
        let transcript = hello_transcript(&my_hello, &peer);
        verify_signature(&peer, &transcript)?;
        // Auth initiator atas transkrip yang sama.
        let signature = inner
            .config
            .identity
            .sign(&transcript)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        write_line(
            &mut stream,
            &serde_json::json!({ "signature": hex_encode(&signature) }).to_string(),
        )?;
        client_hello = my_hello.clone();
        server_hello = peer;
    } else {
        let line = read_line(&mut stream, 64 * 1024)?;
        let peer: Hello = serde_json::from_str(&line).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "hello peer tidak valid")
        })?;
        verify_hello(inner, &peer)?;
        let transcript = hello_transcript(&peer, &my_hello);
        let mut signed = my_hello.clone();
        signed.signature = Some(hex_encode(
            &inner
                .config
                .identity
                .sign(&transcript)
                .map_err(|e| std::io::Error::other(e.to_string()))?,
        ));
        write_line(&mut stream, &serde_json::to_string(&signed).unwrap())?;
        let line = read_line(&mut stream, 64 * 1024)?;
        let auth: serde_json::Value = serde_json::from_str(&line).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "auth peer tidak valid")
        })?;
        let mut peer_signed = peer.clone();
        peer_signed.signature = auth
            .get("signature")
            .and_then(|v| v.as_str())
            .map(String::from);
        verify_signature(&peer_signed, &transcript)?;
        client_hello = peer;
        server_hello = my_hello.clone();
    }

    let peer_hello = if initiator {
        &server_hello
    } else {
        &client_hello
    };
    let peer_ephemeral_bytes: [u8; 32] = hex_decode(&peer_hello.ephemeral)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "ephemeral peer rusak")
        })?;
    let shared = secret.diffie_hellman(&X25519Public::from(peer_ephemeral_bytes));
    if shared.as_bytes() == &[0u8; 32] {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "shared secret X25519 nol (kunci ephemeral tidak valid)",
        ));
    }
    let transcript = hello_transcript(&client_hello, &server_hello);
    let salt = sha3_256(&[&transcript]);
    let hkdf = Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes());
    let mut key_c2s = [0u8; 32];
    let mut key_s2c = [0u8; 32];
    hkdf.expand(b"zeles-p2p-v1 client-to-server", &mut key_c2s)
        .map_err(|_| std::io::Error::other("HKDF gagal"))?;
    hkdf.expand(b"zeles-p2p-v1 server-to-client", &mut key_s2c)
        .map_err(|_| std::io::Error::other("HKDF gagal"))?;
    let session = if initiator {
        Session {
            send_key: key_c2s,
            recv_key: key_s2c,
            send_counter: 0,
            recv_counter: 0,
            send_label: b"c2s",
            recv_label: b"s2c",
        }
    } else {
        Session {
            send_key: key_s2c,
            recv_key: key_c2s,
            send_counter: 0,
            recv_counter: 0,
            send_label: b"s2c",
            recv_label: b"c2s",
        }
    };

    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    let write_stream = stream.try_clone()?;
    let conn = Arc::new(Mutex::new(PeerConn {
        listen: peer_hello.listen.clone(),
        address: peer_hello.address.clone(),
        initiator: if initiator {
            inner.config.identity.address().to_string()
        } else {
            peer_hello.address.clone()
        },
        stream: write_stream,
        session,
    }));
    // Sesi terima terpisah dari sesi kirim agar reader tidak memblokir
    // broadcast; counter terima hanya disentuh thread ini.
    let mut recv_session = Session {
        send_key: [0; 32],
        recv_key: if initiator { key_s2c } else { key_c2s },
        send_counter: 0,
        recv_counter: 0,
        send_label: b"",
        recv_label: if initiator { b"s2c" } else { b"c2s" },
    };
    // Samakan kunci terima di PeerConn tidak dipakai; kosongkan agar
    // tidak ada salinan kunci yang tidak perlu.
    if let Ok(mut guard) = conn.lock() {
        guard.session.recv_key = [0; 32];
    }

    // Satu koneksi per peer: bila dua pihak saling mendial, yang
    // dipertahankan adalah koneksi dari alamat lebih kecil (deterministik
    // di kedua sisi), koneksi duplikat ditutup.
    {
        let my_address = inner.config.identity.address();
        let new_initiator = if initiator {
            my_address.to_string()
        } else {
            peer_hello.address.clone()
        };
        let mut replaced: Vec<Arc<Mutex<PeerConn>>> = Vec::new();
        if let Ok(mut conns) = inner.conns.lock() {
            for existing in conns.iter() {
                let (same_peer, existing_initiator) = existing
                    .lock()
                    .map(|guard| (guard.address == peer_hello.address, guard.initiator.clone()))
                    .unwrap_or((false, String::new()));
                if same_peer {
                    if new_initiator < existing_initiator {
                        replaced.push(Arc::clone(existing));
                    } else {
                        // Duplikat kalah tie-break: tutup koneksi baru.
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        return Ok(());
                    }
                }
            }
            conns.retain(|c| !replaced.iter().any(|r| Arc::ptr_eq(c, r)));
            conns.push(Arc::clone(&conn));
        }
        for old in replaced {
            if let Ok(guard) = old.lock() {
                let _ = guard.stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }
    if let Ok(mut set) = inner.connected_listen.lock() {
        set.insert(peer_hello.listen.clone());
    }
    let cleanup = |inner: &Arc<Inner>, conn: &Arc<Mutex<PeerConn>>, listen: &str| {
        if let Ok(mut conns) = inner.conns.lock() {
            conns.retain(|c| !Arc::ptr_eq(c, conn));
        }
        // Hanya hapus tanda terhubung bila tidak ada koneksi lain ke
        // listen yang sama.
        let still = inner
            .conns
            .lock()
            .map(|conns| {
                conns
                    .iter()
                    .any(|c| c.lock().map(|g| g.listen == listen).unwrap_or(false))
            })
            .unwrap_or(false);
        if !still {
            if let Ok(mut set) = inner.connected_listen.lock() {
                set.remove(listen);
            }
        }
    };

    // Sapaan + peer exchange terbatas lewat sesi terenkripsi.
    let hello = Message::Hello {
        chain_id: inner.config.chain_id.clone(),
        height: (inner.height_fn)(),
        validator: inner.config.validator.clone(),
        listen: inner.listen_addr.clone(),
    };
    let mut known: HashMap<String, String> = HashMap::new();
    if let Ok(conns) = inner.conns.lock() {
        for other in conns.iter() {
            if let Ok(guard) = other.lock() {
                known.insert(guard.listen.clone(), guard.address.clone());
            }
        }
    }
    if let Ok(desired) = inner.desired.lock() {
        for listen in desired.iter() {
            known.entry(listen.clone()).or_default();
        }
    }
    let peers_msg = Message::Peers {
        peers: known
            .into_iter()
            .filter(|(listen, _)| listen != &inner.listen_addr)
            .map(|(listen, address)| PeerInfo { listen, address })
            .collect(),
    };
    for message in [hello, peers_msg] {
        let plaintext = serde_json::to_vec(&message).unwrap_or_default();
        let sent = conn
            .lock()
            .map(|mut guard| send_frame(&mut guard, &plaintext).is_ok())
            .unwrap_or(false);
        if !sent {
            cleanup(inner, &conn, &peer_hello.listen);
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "gagal mengirim sapaan P2P",
            ));
        }
    }

    // Loop baca frame terenkripsi.
    let result = (|| -> std::io::Result<()> {
        loop {
            let mut len_buf = [0u8; 4];
            stream.read_exact(&mut len_buf)?;
            let len = u32::from_be_bytes(len_buf) as usize;
            if len == 0 || len > MAX_MESSAGE_BYTES + 16 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "ukuran frame P2P tidak valid",
                ));
            }
            let mut ciphertext = vec![0u8; len];
            stream.read_exact(&mut ciphertext)?;
            let plaintext = recv_session.decrypt(&ciphertext)?;
            let Ok(message) = serde_json::from_slice::<Message>(&plaintext) else {
                continue;
            };
            // Peer exchange: hanya hubungi identitas allowlist.
            if let Message::Peers { peers } = &message {
                for peer in peers {
                    if peer.address.is_empty() || inner.config.allowed_peers.contains(&peer.address)
                    {
                        // Alamat kosong = listen statis yang dibagikan;
                        // handshake tetap menegakkan allowlist identitas.
                        if peer.listen != inner.listen_addr {
                            want_peer_inner(inner, &peer.listen);
                        }
                    }
                }
                continue;
            }
            if inner.inbox_tx.send(message).is_err() {
                return Ok(());
            }
        }
    })();
    cleanup(inner, &conn, &peer_hello.listen);
    result
}

fn want_peer_inner(inner: &Arc<Inner>, peer: &str) {
    if peer == inner.listen_addr || peer.is_empty() {
        return;
    }
    let is_new = inner
        .desired
        .lock()
        .map(|mut desired| desired.insert(peer.to_string()))
        .unwrap_or(false);
    if !is_new {
        return;
    }
    let inner = Arc::clone(inner);
    let peer = peer.to_string();
    std::thread::spawn(move || loop {
        let connected = inner
            .connected_listen
            .lock()
            .map(|set| set.contains(&peer))
            .unwrap_or(false);
        if !connected {
            if let Ok(stream) = TcpStream::connect(&peer) {
                let _ = handle_connection(&inner, stream, true);
            }
        }
        std::thread::sleep(Duration::from_millis(700));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn identity(seed: u8) -> Arc<KeypairZeles> {
        Arc::new(KeypairZeles::from_seed([seed; 32]))
    }

    fn start_node(
        id: Arc<KeypairZeles>,
        allowed: &[&Arc<KeypairZeles>],
        peers: &[String],
    ) -> Network {
        Network::start(
            "127.0.0.1:0",
            peers,
            NetworkConfig {
                identity: id,
                allowed_peers: allowed.iter().map(|k| k.address().to_string()).collect(),
                chain_id: "zeles-testnet-1".into(),
                validator: None,
            },
            Arc::new(|| 0u64),
        )
        .unwrap()
    }

    fn wait_message(net: &Network, what: &str, mut pred: impl FnMut(&Message) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if let Ok(message) = net
                .inbox
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(200))
            {
                if pred(&message) {
                    return;
                }
            }
        }
        panic!("pesan {what} tidak diterima");
    }

    #[test]
    fn authenticated_peers_exchange_encrypted_messages() {
        let (a_id, b_id) = (identity(1), identity(2));
        let a = start_node(Arc::clone(&a_id), &[&b_id], &[]);
        let b = start_node(Arc::clone(&b_id), &[&a_id], &[a.listen_addr().to_string()]);
        wait_message(&a, "hello B", |m| matches!(m, Message::Hello { .. }));
        b.broadcast(&Message::SyncRequest { from_height: 7 });
        wait_message(&a, "sync B", |m| {
            matches!(m, Message::SyncRequest { from_height: 7 })
        });
        a.broadcast(&Message::SyncRequest { from_height: 9 });
        wait_message(&b, "sync A", |m| {
            matches!(m, Message::SyncRequest { from_height: 9 })
        });
    }

    #[test]
    fn unauthorized_peer_is_rejected() {
        let (a_id, b_id, evil_id) = (identity(3), identity(4), identity(5));
        let a = start_node(Arc::clone(&a_id), &[&b_id], &[]);
        // Penyerang tahu alamat A tetapi identitasnya tidak di allowlist.
        let _evil = start_node(evil_id, &[&a_id], &[a.listen_addr().to_string()]);
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(a.peer_count(), 0, "peer tak dikenal tidak boleh terhubung");
        // Tidak ada pesan yang masuk dari penyerang.
        assert!(a
            .inbox
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_millis(300))
            .is_err());
    }

    #[test]
    fn tampered_or_replayed_frame_is_rejected() {
        let mut sender = Session {
            send_key: [7; 32],
            recv_key: [9; 32],
            send_counter: 0,
            recv_counter: 0,
            send_label: b"c2s",
            recv_label: b"s2c",
        };
        let mut receiver = Session {
            send_key: [9; 32],
            recv_key: [7; 32],
            send_counter: 0,
            recv_counter: 0,
            send_label: b"s2c",
            recv_label: b"c2s",
        };
        let frame = sender.encrypt(b"halo").unwrap();
        assert_eq!(receiver.decrypt(&frame).unwrap(), b"halo");
        // Replay frame yang sama gagal (counter sudah maju).
        assert!(receiver.decrypt(&frame).is_err());
        // Frame diubah satu bit gagal verifikasi.
        let mut frame2 = sender.encrypt(b"kedua").unwrap();
        frame2[0] ^= 1;
        assert!(receiver.decrypt(&frame2).is_err());
    }

    #[test]
    fn peer_exchange_connects_third_node() {
        let (a_id, b_id, c_id) = (identity(6), identity(7), identity(8));
        let a = start_node(Arc::clone(&a_id), &[&b_id, &c_id], &[]);
        let b = start_node(
            Arc::clone(&b_id),
            &[&a_id, &c_id],
            &[a.listen_addr().to_string()],
        );
        // C hanya tahu B; dari peer exchange B, C harus menemukan A.
        let c = start_node(
            Arc::clone(&c_id),
            &[&a_id, &b_id],
            &[b.listen_addr().to_string()],
        );
        wait_message(&a, "hello dari jaringan", |m| {
            matches!(m, Message::Hello { .. })
        });
        // Tunggu C terhubung ke A lalu broadcast A sampai ke C.
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut delivered = false;
        while Instant::now() < deadline && !delivered {
            a.broadcast(&Message::SyncRequest { from_height: 42 });
            if let Ok(message) = c
                .inbox
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(300))
            {
                delivered = matches!(message, Message::SyncRequest { from_height: 42 });
            }
        }
        assert!(
            delivered,
            "C harus menerima broadcast A lewat peer exchange"
        );
    }
}
