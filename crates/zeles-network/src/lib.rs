//! Jaringan peer-to-peer ZELES Fase 2 (devnet lokal).
//!
//! Transport devnet adalah TCP dengan pesan JSON satu baris per pesan.
//! Ini sengaja sederhana: mudah diaudit dan cukup untuk 4 validator lokal.
//! libp2p (discovery, NAT traversal, enkripsi transport, pubsub) adalah
//! pekerjaan public testnet; sampai saat itu jangan paparkan port P2P ini
//! ke internet publik karena belum ada autentikasi peer maupun enkripsi.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zeles_types::{Block, DoubleSignEvidence, Proposal, TransferTx, Vote};

/// Nama chain yang dilayani crate ini.
pub const CHAIN_NAME: &str = zeles_types::CHAIN_NAME;

/// Batas ukuran satu pesan P2P. Block dengan banyak transaksi ML-DSA
/// bisa beberapa MB; 16 MiB cukup untuk devnet.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Pesan antar node ZELES.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        chain_id: String,
        height: u64,
        /// Alamat validator pengirim, bila node adalah validator.
        validator: Option<String>,
        /// Alamat P2P pengirim agar peer dapat menghubungi balik.
        listen: String,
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

/// Pegangan jaringan: kirim broadcast dan terima pesan masuk.
pub struct Network {
    peers: Arc<Mutex<HashMap<String, TcpStream>>>,
    pub inbox: Mutex<Receiver<Message>>,
    listen_addr: String,
}

impl Network {
    /// Mulai mendengarkan di `listen` dan menghubungi `peers` awal.
    ///
    /// Koneksi keluar dicoba ulang di background agar urutan start node
    /// tidak penting. `hello` dikirim setiap koneksi baru terbentuk.
    pub fn start(
        listen: &str,
        peers: &[String],
        chain_id: String,
        validator: Option<String>,
        height_fn: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(listen)?;
        let listen_addr = listener.local_addr()?.to_string();
        let (tx, inbox) = channel::<Message>();
        let peer_map: Arc<Mutex<HashMap<String, TcpStream>>> = Arc::new(Mutex::new(HashMap::new()));

        // Terima koneksi masuk.
        {
            let tx = tx.clone();
            let peer_map = Arc::clone(&peer_map);
            let chain_id = chain_id.clone();
            let validator = validator.clone();
            let listen_addr = listen_addr.clone();
            let height_fn = Arc::clone(&height_fn);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let _ = stream.set_nodelay(true);
                    spawn_reader(stream, tx.clone());
                    // Peer masuk belum diketahui alamat listen-nya sampai
                    // Hello tiba; node akan menghubungi balik dari Hello.
                    let _ = (&peer_map, &chain_id, &validator, &listen_addr, &height_fn);
                }
            });
        }

        let network = Self {
            peers: peer_map,
            inbox: Mutex::new(inbox),
            listen_addr: listen_addr.clone(),
        };

        // Hubungi peer awal, coba ulang sampai berhasil.
        for peer in peers {
            if peer == &listen_addr {
                continue;
            }
            network.connect_with_retry(
                peer.clone(),
                tx.clone(),
                chain_id.clone(),
                validator.clone(),
                Arc::clone(&height_fn),
            );
        }
        Ok(network)
    }

    pub fn listen_addr(&self) -> &str {
        &self.listen_addr
    }

    pub fn peer_count(&self) -> usize {
        self.peers.lock().map(|peers| peers.len()).unwrap_or(0)
    }

    fn connect_with_retry(
        &self,
        peer: String,
        tx: Sender<Message>,
        chain_id: String,
        validator: Option<String>,
        height_fn: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) {
        let peers = Arc::clone(&self.peers);
        let listen_addr = self.listen_addr.clone();
        std::thread::spawn(move || loop {
            if peers
                .lock()
                .map(|map| map.contains_key(&peer))
                .unwrap_or(false)
            {
                return;
            }
            match TcpStream::connect(&peer) {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    if let Ok(write_half) = stream.try_clone() {
                        if let Ok(mut map) = peers.lock() {
                            map.insert(peer.clone(), write_half);
                        }
                    }
                    let hello = Message::Hello {
                        chain_id: chain_id.clone(),
                        height: height_fn(),
                        validator: validator.clone(),
                        listen: listen_addr.clone(),
                    };
                    send_to(&peers, &peer, &hello);
                    spawn_reader(stream, tx.clone());
                    return;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        });
    }

    /// Menghubungi peer baru yang diketahui dari pesan Hello.
    pub fn connect_peer(&self, peer: &str, chain_id: &str, validator: Option<String>, height: u64) {
        if peer == self.listen_addr {
            return;
        }
        let already = self
            .peers
            .lock()
            .map(|map| map.contains_key(peer))
            .unwrap_or(false);
        if already {
            return;
        }
        // Koneksi balik satu kali; bila gagal, peer itu yang akan
        // menghubungi kita dari daftar peer awalnya.
        if let Ok(stream) = TcpStream::connect(peer) {
            let _ = stream.set_nodelay(true);
            if let Ok(write_half) = stream.try_clone() {
                if let Ok(mut map) = self.peers.lock() {
                    map.insert(peer.to_string(), write_half);
                }
            }
            let hello = Message::Hello {
                chain_id: chain_id.to_string(),
                height,
                validator,
                listen: self.listen_addr.clone(),
            };
            send_to(&self.peers, peer, &hello);
            // Reader untuk koneksi balik membutuhkan sender inbox; pesan
            // dari arah ini juga tiba lewat koneksi masuk peer tersebut,
            // jadi stream ini hanya dipakai menulis.
            drop(stream);
        }
    }

    /// Broadcast pesan ke semua peer yang terhubung.
    pub fn broadcast(&self, message: &Message) {
        let Ok(line) = serde_json::to_string(message) else {
            return;
        };
        if line.len() > MAX_MESSAGE_BYTES {
            return;
        }
        let mut dead = Vec::new();
        if let Ok(mut peers) = self.peers.lock() {
            for (address, stream) in peers.iter_mut() {
                if writeln!(stream, "{line}").is_err() || stream.flush().is_err() {
                    dead.push(address.clone());
                }
            }
            for address in dead {
                peers.remove(&address);
            }
        }
    }
}

fn send_to(peers: &Arc<Mutex<HashMap<String, TcpStream>>>, peer: &str, message: &Message) {
    let Ok(line) = serde_json::to_string(message) else {
        return;
    };
    if let Ok(mut map) = peers.lock() {
        if let Some(stream) = map.get_mut(peer) {
            let _ = writeln!(stream, "{line}");
            let _ = stream.flush();
        }
    }
}

fn spawn_reader(stream: TcpStream, tx: Sender<Message>) {
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if line.len() > MAX_MESSAGE_BYTES {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(message) = serde_json::from_str::<Message>(&line) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn two_nodes_exchange_messages() {
        let height = Arc::new(|| 0u64);
        let a = Network::start(
            "127.0.0.1:0",
            &[],
            "zeles-testnet-1".into(),
            None,
            Arc::clone(&height) as Arc<dyn Fn() -> u64 + Send + Sync>,
        )
        .unwrap();
        let b = Network::start(
            "127.0.0.1:0",
            &[a.listen_addr().to_string()],
            "zeles-testnet-1".into(),
            None,
            height as Arc<dyn Fn() -> u64 + Send + Sync>,
        )
        .unwrap();
        // B menghubungi A dan mengirim Hello; A menerimanya.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_hello = false;
        while Instant::now() < deadline {
            if let Ok(message) = a
                .inbox
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(200))
            {
                if matches!(message, Message::Hello { .. }) {
                    got_hello = true;
                    break;
                }
            }
        }
        assert!(got_hello, "node A harus menerima Hello dari B");
        // B broadcast SyncRequest; A menerima lewat koneksi yang sama
        // karena B menulis ke stream koneksi keluarnya dan A membaca
        // stream koneksi masuknya.
        b.broadcast(&Message::SyncRequest { from_height: 7 });
        let mut got_sync = false;
        while Instant::now() < deadline {
            if let Ok(message) = a
                .inbox
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(200))
            {
                if matches!(message, Message::SyncRequest { from_height: 7 }) {
                    got_sync = true;
                    break;
                }
            }
        }
        assert!(got_sync, "node A harus menerima SyncRequest dari B");
    }
}
