//! The PPFB readers and writers use independently cloned TCP descriptors.
//! A single owner drives rustls in both directions with bounded backpressure.
use super::{Peer, cert, fs, key, list, private};
use anyhow::{Context, Result, ensure};
use rustls::{
    ClientConfig, ClientConnection, Connection, RootCertStore, ServerConfig, ServerConnection,
    server::WebPkiClientVerifier,
};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    os::fd::AsRawFd,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

// ring has a freestanding ARMv7 build. This provider lacks post-quantum KX.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
pub fn connect(socket: TcpStream, dir: &Path) -> Result<TcpStream> {
    let pin = fs::read(dir.join("host.der"))?;
    let mut roots = RootCertStore::empty();
    roots.add(pin.clone().into())?;
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots)
        .with_client_auth_cert(vec![cert(dir)?], key(dir)?)?;
    let mut tls = Connection::Client(ClientConnection::new(
        Arc::new(config),
        "paperspoon.local".try_into()?,
    )?);
    handshake(&socket, &mut tls)?;
    ensure!(leaf(&tls)? == pin, "unexpected PaperSpoon certificate");
    bridge(socket, tls, None)
}

pub fn accept(socket: TcpStream, host: &Path) -> Result<(TcpStream, Peer)> {
    private(host)?;
    let peers = list(host)?;
    let mut roots = RootCertStore::empty();
    for peer in &peers {
        roots.add(cert(&peer.path)?)?;
    }
    let provider = provider();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build()?;
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert(host)?], key(host)?)?;
    config.send_tls13_tickets = 0;
    let mut tls = Connection::Server(ServerConnection::new(Arc::new(config))?);
    handshake(&socket, &mut tls)?;
    let pin = super::fingerprint(leaf(&tls)?);
    let peer = peers
        .into_iter()
        .find(|p| p.fingerprint() == pin && p.active())
        .context("unknown client certificate")?;
    Ok((bridge(socket, tls, Some(peer.clone()))?, peer))
}
fn leaf(tls: &Connection) -> Result<&[u8]> {
    Ok(tls
        .peer_certificates()
        .and_then(|chain| chain.first())
        .context("no peer certificate")?
        .as_ref())
}

fn handshake(mut socket: &TcpStream, tls: &mut Connection) -> Result<()> {
    socket.set_nodelay(true)?;
    socket.set_nonblocking(true)?;
    let start = Instant::now();
    while tls.is_handshaking() || tls.wants_write() {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "TLS handshake timed out"
        );
        let mut fds = [interest(socket, tls.wants_read(), tls.wants_write())];
        wait(&mut fds)?;
        if tls.wants_write() {
            pending(tls.write_tls(&mut socket))?;
        }
        if tls.wants_read() && pending(tls.read_tls(&mut socket))?.is_some() {
            tls.process_new_packets()?;
        }
    }
    Ok(())
}

fn bridge(socket: TcpStream, tls: Connection, peer: Option<Peer>) -> Result<TcpStream> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let app = TcpStream::connect_timeout(&listener.local_addr()?, Duration::from_secs(1))?;
    let (local, source) = listener.accept()?;
    ensure!(
        source == app.local_addr()? && local.local_addr()? == app.peer_addr()?,
        "loopback endpoint mismatch"
    );
    drop(listener);
    app.set_nodelay(true)?;
    local.set_nodelay(true)?;
    local.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("ppfb-tls".into())
        .spawn(move || {
            // Dropping both descriptors propagates shutdown and all TLS errors.
            let _ = pump(socket, local, tls, peer);
        })?;
    Ok(app)
}

fn pending(result: io::Result<usize>) -> io::Result<Option<usize>> {
    match result {
        Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(n) => Ok(Some(n)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
fn interest(stream: &TcpStream, read: bool, write: bool) -> libc::pollfd {
    let mut events = 0;
    if read {
        events |= libc::POLLIN
    }
    if write {
        events |= libc::POLLOUT
    }
    libc::pollfd {
        fd: stream.as_raw_fd(),
        events,
        revents: 0,
    }
}
fn wait(fds: &mut [libc::pollfd]) -> io::Result<()> {
    // SAFETY: the slice owns exactly this many writable poll descriptors.
    if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, 200) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}
fn pump(
    mut wire: TcpStream,
    mut local: TcpStream,
    mut tls: Connection,
    peer: Option<Peer>,
) -> Result<()> {
    let mut input = [0; 16384];
    let mut output = [0; 16384];
    let mut range = 0..0;
    let mut check = Instant::now();
    loop {
        if Instant::now() >= check {
            ensure!(peer.as_ref().is_none_or(Peer::active), "revoked");
            check = Instant::now() + Duration::from_millis(200);
        }
        if range.is_empty()
            && let Some(n) = pending(tls.reader().read(&mut output))?
        {
            range = 0..n
        }
        let mut fds = [
            interest(&wire, tls.wants_read(), tls.wants_write()),
            interest(&local, !tls.wants_write(), !range.is_empty()),
        ];
        wait(&mut fds)?;
        if !range.is_empty()
            && let Some(n) = pending(local.write(&output[range.clone()]))?
        {
            range.start += n
        }
        if tls.wants_write() {
            pending(tls.write_tls(&mut wire))?;
        }
        if !tls.wants_write()
            && let Some(n) = pending(local.read(&mut input))?
        {
            tls.writer().write_all(&input[..n])?;
        }
        if tls.wants_read()
            && let Some(_) = pending(tls.read_tls(&mut wire))?
        {
            tls.process_new_packets()?;
        }
    }
}
