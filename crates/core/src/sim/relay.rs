//! Secure connections for simulated sketches.
//!
//! A sketch is compiled with whatever C++ compiler there is, and that has no TLS.
//! So `WiFiClientSecure` connects to this relay on the same computer and says where
//! to. The relay makes the secure connection, checks the other side, and passes
//! everything on. Only who knows the password is served, which the sketch gets
//! through its own pipe.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(10);
/// The longest certificate or key.
const MOST: usize = 1 << 18;

pub struct Relay {
    /// The port and the password, for the sketch.
    pub place: String,
    over: Arc<AtomicBool>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
    }
}

fn provider() -> Arc<CryptoProvider> {
    // As for the assistant: the other provider needs a C library.
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

impl Relay {
    pub fn start() -> Option<Self> {
        let mut random = [0u8; 24];
        provider().secure_random.fill(&mut random).ok()?;
        let password: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        listener.set_nonblocking(true).ok()?;
        let place = format!("{} {password}", listener.local_addr().ok()?.port());
        let over = Arc::new(AtomicBool::new(false));
        std::thread::spawn({
            let over = over.clone();
            move || while !over.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((sketch, _)) => {
                        let (over, password) = (over.clone(), password.clone());
                        std::thread::spawn(move || drop(serve(sketch, &password, &over)));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Some(Self { place, over })
    }
}

struct Wish {
    host: String,
    port: u16,
    trust: String,
    /// The authority to trust, and the sketch's own certificate and key, as PEM.
    papers: [Vec<u8>; 3],
}

fn hear(from: &mut impl BufRead, password: &str) -> Option<Wish> {
    let mut line = || {
        let mut l = String::new();
        from.take(1000).read_line(&mut l).ok()?;
        l.strip_suffix('\n').map(str::to_string)
    };
    // Compared in full, so that the time taken tells nothing.
    let said = line()?;
    if said.len() != password.len() || said.bytes().zip(password.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) != 0 {
        return None;
    }
    let (host, port, trust) = (line()?, line()?.parse().ok()?, line()?);
    let sizes = [line()?.parse::<usize>().ok()?, line()?.parse().ok()?, line()?.parse().ok()?];
    if sizes.iter().any(|s| *s > MOST) {
        return None;
    }
    let mut papers = sizes.map(|s| vec![0; s]);
    for p in &mut papers {
        from.read_exact(p).ok()?;
    }
    Some(Wish { host, port, trust, papers })
}

fn serve(sketch: TcpStream, password: &str, over: &AtomicBool) -> std::io::Result<()> {
    sketch.set_nonblocking(false)?;
    sketch.set_read_timeout(Some(PATIENCE))?;
    sketch.set_nodelay(true)?;
    let mut from = BufReader::new(sketch.try_clone()?);
    let Some(wish) = hear(&mut from, password) else { return Ok(()) };
    // The sketch waits for the answer before it says more.
    drop(from);
    match open(&wish) {
        Ok((tls, server)) => {
            (&sketch).write_all(b"+\n")?;
            pass(sketch, tls, server, over)
        }
        Err(why) => (&sketch).write_all(format!("-{}\n", why.replace(['\r', '\n'], " ")).as_bytes()),
    }
}

fn open(wish: &Wish) -> Result<(ClientConnection, TcpStream), String> {
    let builder = ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().map_err(|e| e.to_string())?;
    let builder = if wish.trust == "anyone" {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(Anyone(provider())))
    } else {
        let mut roots = RootCertStore::empty();
        if wish.trust == "own" {
            for c in CertificateDer::pem_slice_iter(&wish.papers[0]) {
                roots.add(c.map_err(|_| "the certificate in setCACert() is not readable.")?).map_err(|_| "the certificate in setCACert() is not readable.")?;
            }
            if roots.is_empty() {
                return Err("there is no certificate in setCACert().".into());
            }
        } else {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        builder.with_root_certificates(roots)
    };
    let [_, own, key] = &wish.papers;
    let config = if own.is_empty() {
        builder.with_no_client_auth()
    } else {
        let bad = |_| "the sketch's own certificate or key is not readable.".to_string();
        let chain = CertificateDer::pem_slice_iter(own).collect::<Result<Vec<_>, _>>().map_err(bad)?;
        builder.with_client_auth_cert(chain, PrivateKeyDer::from_pem_slice(key).map_err(bad)?)
            .map_err(|_| "the sketch's own certificate and key do not belong together.")?
    };
    let name = ServerName::try_from(wish.host.clone()).map_err(|_| "this is not a name of a server.")?;
    let mut tls = ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
    let places = (wish.host.as_str(), wish.port).to_socket_addrs().map_err(|_| "there is no address for this name. Check the name and this computer's network.")?;
    let mut server = places.into_iter().find_map(|p| TcpStream::connect_timeout(&p, PATIENCE).ok()).ok_or("nobody answers there.")?;
    let limits = [server.set_read_timeout(Some(PATIENCE)), server.set_write_timeout(Some(PATIENCE)), server.set_nodelay(true)];
    limits.into_iter().collect::<Result<(), _>>().map_err(|e| e.to_string())?;
    while tls.is_handshaking() {
        tls.complete_io(&mut server).map_err(|e| told(&e))?;
    }
    Ok((tls, server))
}

fn told(e: &std::io::Error) -> String {
    use rustls::Error::InvalidCertificate;
    match e.get_ref().and_then(|e| e.downcast_ref()) {
        Some(InvalidCertificate(CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. })) => "the server's certificate is for another name.".into(),
        Some(InvalidCertificate(CertificateError::Expired | CertificateError::ExpiredContext { .. })) => "the server's certificate has expired.".into(),
        Some(InvalidCertificate(CertificateError::UnknownIssuer)) => "the server's certificate comes from an authority that the sketch does not trust.".into(),
        Some(e) => format!("no secure connection: {e}."),
        None => "the server does not answer with a secure connection.".into(),
    }
}

/// Whether something came: `None` at the end.
fn some(r: std::io::Result<usize>) -> Option<usize> {
    match r {
        Ok(0) => None,
        Ok(n) => Some(n),
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Some(0),
        Err(_) => None,
    }
}

fn pass(mut sketch: TcpStream, mut tls: ClientConnection, mut server: TcpStream, over: &AtomicBool) -> std::io::Result<()> {
    sketch.set_nonblocking(true)?;
    server.set_nonblocking(true)?;
    let (mut up, mut down, mut buffer) = (Vec::new(), Vec::new(), [0; 16384]);
    let (mut asking, mut answering) = (true, true);
    let mut quiet = Instant::now();
    while !over.load(Ordering::SeqCst) {
        let mut moved = 0;
        if asking && up.is_empty() {
            match some(sketch.read(&mut buffer)) {
                Some(n) => (moved, up) = (n, buffer[..n].to_vec()),
                None => {
                    asking = false;
                    tls.send_close_notify();
                }
            }
        }
        if !up.is_empty() {
            let n = tls.writer().write(&up)?;
            up.drain(..n);
        }
        while tls.wants_write() {
            match some(tls.write_tls(&mut server)) {
                Some(0) => break,
                Some(n) => moved += n,
                None => return Ok(()),
            }
        }
        if answering && down.is_empty() {
            match some(tls.read_tls(&mut server)) {
                Some(n) => moved += n,
                None => answering = false,
            }
            if tls.process_new_packets().is_err() {
                answering = false;
            }
            // An end, clean or not, shows in the loop's next turns.
            if let Ok(n) = tls.reader().read(&mut buffer) {
                down.extend_from_slice(&buffer[..n]);
            }
        }
        if !down.is_empty() {
            match some(sketch.write(&down)) {
                Some(n) => {
                    moved += n;
                    down.drain(..n);
                }
                None => return Ok(()),
            }
        }
        if !asking || !answering && down.is_empty() {
            return Ok(());
        }
        if moved > 0 {
            quiet = Instant::now();
        } else {
            std::thread::sleep(Duration::from_millis(if quiet.elapsed() < Duration::from_secs(1) { 1 } else { 5 }));
        }
    }
    Ok(())
}

/// What `setInsecure()` asks for: any certificate will do.
#[derive(Debug)]
struct Anyone(Arc<CryptoProvider>);

impl ServerCertVerifier for Anyone {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
