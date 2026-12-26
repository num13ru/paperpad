use super::Listeners;
use crate::{
    live_now_playing::LiveNowPlaying,
    options::parse_options,
    session::{
        frame_sender::FrameSender,
        server::{CurrentConnection, SharedStatus},
    },
};
use paper_protocol::{V2Hello, V2PixelFormats, V2Pointer, V2PointerPhase};
use std::{
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, mpsc},
    time::Duration,
};

#[test]
fn paired_tap_executes_only_the_listed_task_and_reconnects() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let host = dir.join("host");
    let client = dir.join("client");
    paper_pair::init(&host).unwrap();
    paper_pair::issue(&host, &client).unwrap();
    paper_pair::register(&host, "reader", &client, &["ping".into()]).unwrap();
    let deck = dir.join("deck.toml");
    let catalog = dir.join("catalog.toml");
    fs::write(
        &deck,
        r#"version=1
grid={columns=2,rows=1}
keys=[{slot=1,kind="task",label="Ping",id="ping"},{slot=2,kind="task",label="Other",id="other"}]"#,
    )
    .unwrap();
    fs::write(
        &catalog,
        r#"version=1
[[tasks]]
id="ping"
argv=["/bin/sh","-c","echo ping >> ran"]
cwd="."
timeout_secs=3
[[tasks]]
id="other"
argv=["/bin/sh","-c","echo other >> ran"]
cwd="."
timeout_secs=3"#,
    )
    .unwrap();
    let log = dir.join("session.log");
    let opts = parse_options(&[
        "paperspoon".into(),
        log.display().to_string(),
        format!("--deck={}", deck.display()),
        format!("--task-catalog={}", catalog.display()),
        "--now-playing-fake".into(),
    ])
    .unwrap();
    let legacy = TcpListener::bind("127.0.0.1:0").unwrap();
    legacy.set_nonblocking(true).unwrap();
    let plain = legacy.local_addr().unwrap();
    let secure = TcpListener::bind("127.0.0.1:0").unwrap();
    secure.set_nonblocking(true).unwrap();
    let addr = secure.local_addr().unwrap();
    let listeners = Listeners {
        legacy,
        paired: Some((secure, host.clone())),
    };
    let status = SharedStatus::default();
    let stop = status.clone();
    let thread = std::thread::spawn(move || {
        let current = CurrentConnection::default();
        let frames = FrameSender::new(current.clone());
        let live = Arc::new(LiveNowPlaying::new(
            frames.clone(),
            opts.live_provider,
            opts.progress_interval,
            opts.log_path.clone(),
        ));
        let (_tx, rx) = mpsc::channel();
        super::super::run_listener(listeners, &opts, current, frames, live, rx, status);
        opts.tasks.shutdown();
    });
    let open = |mut socket: TcpStream| {
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .write_all(
                &V2Hello::with_pixel_formats(320, 480, V2PixelFormats::MONO1)
                    .encode_message()
                    .unwrap(),
            )
            .unwrap();
        socket.read_exact(&mut [0; 1]).unwrap();
        socket
    };
    let paired = || open(paper_pair::connect(TcpStream::connect(addr).unwrap(), &client).unwrap());
    let tap = |stream: &mut TcpStream, x| {
        for phase in [V2PointerPhase::Down, V2PointerPhase::Up] {
            stream
                .write_all(&V2Pointer::new(phase, x, 100).encode_message().unwrap())
                .unwrap()
        }
    };
    let wait = |needle: &str, count| {
        for _ in 0..150 {
            if fs::read_to_string(&log)
                .unwrap_or_default()
                .matches(needle)
                .count()
                >= count
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20))
        }
        panic!("missing dispatch {needle}");
    };
    let mut legacy = open(TcpStream::connect(plain).unwrap());
    tap(&mut legacy, 60);
    wait("semantic=ping dispatch=locked", 1);
    drop(legacy);
    for count in 1..=2 {
        let mut socket = paired();
        tap(&mut socket, 200);
        wait("semantic=other dispatch=locked", count);
        tap(&mut socket, 60);
        wait("semantic=ping dispatch=reserved", count);
        for _ in 0..150 {
            if fs::read_to_string(dir.join("ran")).unwrap_or_default() == "ping\n".repeat(count) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20))
        }
        assert_eq!(
            fs::read_to_string(dir.join("ran")).unwrap(),
            "ping\n".repeat(count)
        );
        if count == 2 {
            paper_pair::revoke(&host, "reader").unwrap();
            io::copy(&mut socket, &mut io::sink()).unwrap();
        }
    }
    stop.stop();
    thread.join().unwrap();
}
