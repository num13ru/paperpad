use crate::session::inbound::read_negotiated_hello;
use crate::session::server::CurrentConnection;
use paper_protocol::v3;
use paperspoon::operator_log::{self, write_log_record};
use std::io::{self, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

pub(super) fn accept(listener: &TcpListener) -> Option<TcpStream> {
    let stream = match listener.accept() {
        Ok((stream, _)) => stream,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            std::thread::sleep(std::time::Duration::from_millis(25));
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
