//! Pinned TLS 1.3 for the worker wire using `rustls` and `ring`.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring as ring_provider, verify_tls13_signature, CryptoProvider};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error as TlsError, ServerConfig,
    ServerConnection, SignatureScheme, StreamOwned,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};

use crate::keys::sha256;
use crate::protocol;

/// An ephemeral Ed25519 server identity and its SHA-256 certificate pin.
#[derive(Debug, Clone)]
pub struct Identity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub fingerprint: String,
}

impl Identity {
    pub fn generate() -> Result<Identity> {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| anyhow::anyhow!("failed to generate TLS Ed25519 key"))?;
        let key_pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| anyhow::anyhow!("failed to parse generated TLS Ed25519 key"))?;
        let cert_der = self_signed_ed25519_cert(&key_pair);
        let fingerprint = sha256(&cert_der).to_string();
        Ok(Identity {
            cert_der,
            key_der: pkcs8.as_ref().to_vec(),
            fingerprint,
        })
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring_provider::default_provider())
}

pub fn server_config(identity: &Identity) -> Result<Arc<ServerConfig>> {
    let certs = vec![CertificateDer::from(identity.cert_der.clone())];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_der.clone()));
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .context("configuring TLS 1.3")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("installing server certificate")?;
    Ok(Arc::new(config))
}

pub fn client_config(pin: &str) -> Result<Arc<ClientConfig>> {
    let pin = pin.trim().to_ascii_lowercase();
    if pin.len() != 64 || !pin.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("TLS pin must be 64 hex digits");
    }
    let verifier = Arc::new(PinnedCertVerifier { pin });
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .context("configuring TLS 1.3")?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Connects a client TLS 1.3 stream pinned to `pin`.
pub fn connect(tcp: TcpStream, pin: &str) -> Result<StreamOwned<ClientConnection, TcpStream>> {
    let config = client_config(pin)?;
    let server_name = ServerName::try_from("bm-conductor").expect("static server name");
    let conn = ClientConnection::new(config, server_name).context("starting TLS client")?;
    let mut stream = StreamOwned::new(conn, tcp);
    stream
        .flush()
        .context("completing TLS handshake with conductor")?;
    Ok(stream)
}

/// Wraps a client TLS 1.3 connection driven by one thread with an outbound queue
/// so concurrent job threads can send beats/results while offers keep arriving.
pub struct ClientLink {
    conn: ClientConnection,
    tcp: TcpStream,
    plain: VecDeque<u8>,
    rx: mpsc::Receiver<Vec<u8>>,
}

impl ClientLink {
    pub fn connect(tcp: TcpStream, pin: &str, rx: mpsc::Receiver<Vec<u8>>) -> Result<ClientLink> {
        let config = client_config(pin)?;
        let server_name = ServerName::try_from("bm-conductor").expect("static server name");
        tcp.set_read_timeout(Some(Duration::from_millis(20)))?;
        let conn = ClientConnection::new(config, server_name).context("starting TLS client")?;
        Ok(ClientLink {
            conn,
            tcp,
            plain: VecDeque::new(),
            rx,
        })
    }

    pub fn pump_out(&mut self) -> io::Result<bool> {
        let mut closed = false;
        loop {
            match self.rx.try_recv() {
                Ok(chunk) => {
                    let mut rest = chunk.as_slice();
                    while !rest.is_empty() {
                        let written = self.conn.writer().write(rest)?;
                        rest = &rest[written..];
                        while self.conn.wants_write() {
                            self.conn.write_tls(&mut self.tcp)?;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        if closed {
            self.conn.send_close_notify();
        }
        while self.conn.wants_write() {
            self.conn.write_tls(&mut self.tcp)?;
        }
        Ok(closed)
    }
}

impl Read for ClientLink {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if !self.plain.is_empty() {
                let n = buf.len().min(self.plain.len());
                for slot in &mut buf[..n] {
                    *slot = self.plain.pop_front().expect("checked non-empty");
                }
                return Ok(n);
            }
            if self.pump_out()? {
                return Ok(0);
            }
            match self.conn.read_tls(&mut self.tcp) {
                Ok(0) => return Ok(0),
                Ok(_) => {
                    self.conn
                        .process_new_packets()
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    let mut tmp = [0u8; 16 * 1024];
                    loop {
                        match self.conn.reader().read(&mut tmp) {
                            Ok(0) => break,
                            Ok(n) => self.plain.extend(&tmp[..n]),
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                            Err(e) => return Err(e),
                        }
                    }
                    if self.pump_out()? && self.plain.is_empty() {
                        return Ok(0);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// Wraps a server TLS 1.3 connection driven by one thread with an outbound queue
/// so reads never block writes and partial frames cannot lose bytes on timeout.
pub struct ServerLink {
    conn: ServerConnection,
    tcp: TcpStream,
    plain: VecDeque<u8>,
    rx: mpsc::Receiver<Vec<u8>>,
}

impl ServerLink {
    pub fn new(
        config: Arc<ServerConfig>,
        tcp: TcpStream,
        rx: mpsc::Receiver<Vec<u8>>,
    ) -> Result<ServerLink> {
        tcp.set_read_timeout(Some(Duration::from_millis(20)))?;
        let conn = ServerConnection::new(config).context("starting TLS server")?;
        Ok(ServerLink {
            conn,
            tcp,
            plain: VecDeque::new(),
            rx,
        })
    }

    pub fn pump_out(&mut self) -> io::Result<bool> {
        let mut closed = false;
        loop {
            match self.rx.try_recv() {
                Ok(chunk) => {
                    let mut rest = chunk.as_slice();
                    while !rest.is_empty() {
                        let written = self.conn.writer().write(rest)?;
                        rest = &rest[written..];
                        while self.conn.wants_write() {
                            self.conn.write_tls(&mut self.tcp)?;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        if closed {
            self.conn.send_close_notify();
        }
        while self.conn.wants_write() {
            self.conn.write_tls(&mut self.tcp)?;
        }
        Ok(closed)
    }
}

impl Read for ServerLink {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if !self.plain.is_empty() {
                let n = buf.len().min(self.plain.len());
                for slot in &mut buf[..n] {
                    *slot = self.plain.pop_front().expect("checked non-empty");
                }
                return Ok(n);
            }
            if self.pump_out()? {
                return Ok(0);
            }
            match self.conn.read_tls(&mut self.tcp) {
                Ok(0) => return Ok(0),
                Ok(_) => {
                    self.conn
                        .process_new_packets()
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    let mut tmp = [0u8; 16 * 1024];
                    loop {
                        match self.conn.reader().read(&mut tmp) {
                            Ok(0) => break,
                            Ok(n) => self.plain.extend(&tmp[..n]),
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                            Err(e) => return Err(e),
                        }
                    }
                    if self.pump_out()? && self.plain.is_empty() {
                        return Ok(0);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[derive(Debug)]
struct PinnedCertVerifier {
    pin: String,
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        let got = sha256(end_entity.as_ref()).to_string();
        if protocol::secret_matches(&got, &self.pin) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::General(
                "conductor TLS certificate pin mismatch".to_owned(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::General("TLS 1.2 is disabled".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &ring_provider::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ring_provider::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

// --- Minimal DER encoder for a self-signed Ed25519 X.509 v3 certificate ---

const OID_ED25519: &[u8] = &[0x2b, 0x65, 0x70];
const OID_CN: &[u8] = &[0x55, 0x04, 0x03];

fn self_signed_ed25519_cert(key_pair: &Ed25519KeyPair) -> Vec<u8> {
    let alg = der_seq(&der_oid(OID_ED25519));
    let cn_attr = der_seq(&[der_oid(OID_CN), der_tlv(0x0c, b"bm-conductor")].concat());
    let name = der_seq(&der_tlv(0x31, &cn_attr));
    let validity = der_seq(
        &[
            der_tlv(0x17, b"200101000000Z"),
            der_tlv(0x18, b"20991231235959Z"),
        ]
        .concat(),
    );
    let mut spki_bits = vec![0x00];
    spki_bits.extend_from_slice(key_pair.public_key().as_ref());
    let spki = der_seq(&[alg.clone(), der_tlv(0x03, &spki_bits)].concat());
    let version = der_tlv(0xa0, &der_tlv(0x02, &[0x02]));
    let serial = der_tlv(0x02, &[0x01]);
    let tbs = der_seq(&[version, serial, alg.clone(), name.clone(), validity, name, spki].concat());
    let sig = key_pair.sign(&tbs);
    let mut sig_bits = vec![0x00];
    sig_bits.extend_from_slice(sig.as_ref());
    der_seq(&[tbs, alg, der_tlv(0x03, &sig_bits)].concat())
}

fn der_seq(body: &[u8]) -> Vec<u8> {
    der_tlv(0x30, body)
}

fn der_oid(oid: &[u8]) -> Vec<u8> {
    der_tlv(0x06, oid)
}

fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(tag);
    let len = body.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    }
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_round_trips_tls13_with_matching_pin_and_rejects_wrong_pin() {
        let id = Identity::generate().unwrap();
        assert_eq!(id.fingerprint.len(), 64);
        let server_cfg = server_config(&id).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_handle = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let (_tx, rx) = mpsc::channel();
            let mut link = ServerLink::new(server_cfg, tcp, rx).unwrap();
            let mut buf = [0u8; 5];
            link.read_exact(&mut buf).unwrap();
            buf
        });
        let tcp = TcpStream::connect(addr).unwrap();
        let mut client = connect(tcp, &id.fingerprint).unwrap();
        client.write_all(b"hello").unwrap();
        client.flush().unwrap();
        assert_eq!(&server_handle.join().unwrap(), b"hello");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_cfg = server_config(&id).unwrap();
        let _server = std::thread::spawn(move || {
            if let Ok((tcp, _)) = listener.accept() {
                let (_tx, rx) = mpsc::channel();
                if let Ok(mut link) = ServerLink::new(server_cfg, tcp, rx) {
                    let _ = link.read(&mut [0u8; 1]);
                }
            }
        });
        let bad_pin = "00".repeat(32);
        let tcp = TcpStream::connect(addr).unwrap();
        assert!(connect(tcp, &bad_pin).is_err());
    }
}
