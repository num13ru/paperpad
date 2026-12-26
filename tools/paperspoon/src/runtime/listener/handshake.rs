use crate::session::inbound::read_negotiated_hello;
use crate::session::server::CurrentConnection;
use paper_protocol::v3;
use paperspoon::operator_log::{self, write_log_record};
use std::io::{self, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

pub(crate) struct Listeners {
    legacy: TcpListener,
    paired: Option<(TcpListener, std::path::PathBuf)>,
}
impl Listeners {
    pub(crate) fn bind(legacy: TcpListener) -> io::Result<Self> {
        let store = std::env::var_os("PAPERPAIR_STORE")
            .map(std::path::PathBuf::from)
            .map_or_else(paper_pair::default_store, Ok)
            .map_err(io::Error::other)?;
        let paired = if store.try_exists()? {
            paper_pair::list(&store).map_err(io::Error::other)?;
            let secure = TcpListener::bind(("0.0.0.0", paper_pair::PORT))?;
            secure.set_nonblocking(true)?;
            operator_log::info!(
                "Mutual TLS on TCP {} using {}",
                paper_pair::PORT,
                store.display()
            );
            Some((secure, store))
        } else {
            None
        };
        Ok(Self { legacy, paired })
    }
    pub(super) fn accept(&self) -> Option<(TcpStream, SocketAddr, Option<paper_pair::Peer>)> {
        if let Some((listener, store)) = &self.paired
            && let Some(stream) = incoming(listener)
        {
            let addr = stream.peer_addr().ok()?;
            match paper_pair::accept(stream, store) {
                Ok((socket, peer)) => {
                    operator_log::info!("TLS authenticated {} at {addr}", peer.name());
                    return Some((socket, addr, Some(peer)));
                }
                Err(e) => operator_log::error!("TLS rejected {addr}: {e:#}"),
            }
        }
        if let Some(stream) = incoming(&self.legacy) {
            let addr = stream.peer_addr().ok()?;
            return Some((stream, addr, None));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        None
    }
}
fn incoming(listener: &TcpListener) -> Option<TcpStream> {
    let stream = match listener.accept() {
        Ok((stream, _)) => stream,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            return None;
        }
        Err(error) => {
            operator_log::error!("accept error: {error}");
            return None;
        }
    };
    if let Err(error) = stream.set_nonblocking(false) {
        operator_log::error!("cannot set blocking mode on accepted connection: {error}");
        return None;
    }
    Some(stream)
}

#[cfg(test)]
mod tests;

#[test]
fn both_hello_versions_preserve_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let host = tmp.path().join("host");
    let client = tmp.path().join("client");
    paper_pair::init(&host).unwrap();
    paper_pair::issue(&host, &client).unwrap();
    paper_pair::register(&host, "test", &client, &[]).unwrap();
    let legacy = TcpListener::bind("127.0.0.1:0").unwrap();
    legacy.set_nonblocking(true).unwrap();
    let addr = legacy.local_addr().unwrap();
    let secure = TcpListener::bind("127.0.0.1:0").unwrap();
    let tls_addr = secure.local_addr().unwrap();
    let listeners = Listeners {
        legacy,
        paired: Some((secure, host)),
    };
    for mode in [v3::ClientMode::Legacy, v3::ClientMode::Raw] {
        let dir = client.clone();
        let job = std::thread::spawn(move || {
            let socket = paper_pair::connect(TcpStream::connect(tls_addr).unwrap(), &dir).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            mode.negotiate(
                socket,
                v3::Viewport {
                    width: 320,
                    height: 480,
                    formats: paper_protocol::V2PixelFormats::MONO1,
                },
                || Err(io::Error::other("unexpected fallback")),
            )
            .unwrap()
        });
        let (mut socket, _, peer) = listeners.accept().unwrap();
        assert_eq!(peer.unwrap().name(), "test");
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        let (hello, encoding) = read_negotiated_hello(&mut BufReader::new(&socket))
            .unwrap()
            .unwrap();
        assert_eq!(hello.viewport_width(), 320);
        if let Some(enc) = encoding {
            socket.write_all(&v3::encode_ack(enc)).unwrap()
        }
        assert_eq!(
            job.join().unwrap().1.is_some(),
            mode != v3::ClientMode::Legacy
        );
    }
    listeners
        .paired
        .as_ref()
        .unwrap()
        .0
        .set_nonblocking(true)
        .unwrap();
    let _legacy = TcpStream::connect(addr).unwrap();
    let (_, _, peer) = (0..40)
        .find_map(|_| listeners.accept())
        .expect("legacy connection");
    assert!(peer.is_none());
}

pub(super) fn negotiate_connection(
    current: &CurrentConnection,
    compression: crate::options::HostCompression,
    tracked: &crate::session::server::TrackedStream<'_>,
    peer: SocketAddr,
    file: &mut std::fs::File,
    reader: &mut BufReader<&mut std::net::TcpStream>,
) -> Option<(
    paper_protocol::V2Hello,
    Option<v3::Encodings>,
    crate::session::server::ConnectionToken,
)> {
    let (hello, offered) = match read_negotiated_hello(reader) {
        Ok(Some(hello)) => hello,
        Ok(None) => return None,
        Err(error) => {
            operator_log::error!("TCP read error from {peer}: {error}");
            return None;
        }
    };
    let encodings = match compression.negotiate(offered) {
        Ok(encodings) => encodings,
        Err(error) => {
            operator_log::error!("PPFB negotiation with {peer}: {error}");
            return None;
        }
    };
    if let Some(encodings) = encodings {
        let mut socket = &**reader.get_ref();
        if let Err(error) = socket.write_all(&v3::encode_ack(encodings)) {
            operator_log::error!("PPFB v3 HelloAck to {peer}: {error}");
            return None;
        }
    }
    let hello_record = format!(
        "hello protocol={} viewport={}x{} encodings={encodings:?} compression={:?}",
        if encodings.is_some() {
            v3::VERSION
        } else {
            hello.protocol_version()
        },
        hello.viewport_width(),
        hello.viewport_height(),
        compression,
    );
    operator_log::info!("received from {peer}: {hello_record}");
    if let Err(error) = write_log_record(file, &peer.to_string(), &hello_record) {
        operator_log::error!("log write error: {error}");
    }
    let connection_token = match current.install_negotiated(
        reader.get_ref(),
        hello.pixel_formats(),
        (hello.viewport_width(), hello.viewport_height()),
        encodings,
    ) {
        Ok(token) => {
            tracked.negotiated(
                peer,
                token.at_viewport((hello.viewport_width(), hello.viewport_height())),
                encodings,
                hello.pixel_formats(),
            );
            token
        }
        Err(e) => {
            operator_log::error!("clone error for {peer}: {e}");
            return None;
        }
    };
    Some((hello, encodings, connection_token))
}
