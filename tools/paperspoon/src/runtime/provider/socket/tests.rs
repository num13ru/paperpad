use super::*;
use paperspoon::deck::Deck;
use std::{
    io::{BufRead, BufReader},
    sync::{Arc, mpsc},
};

fn receive(client: &mut BufReader<UnixStream>) -> Value {
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn legacy_mute_bridge_keeps_volume_disabled() {
    let deck = Deck::parse(include_str!("../../../../examples/deck-volume.toml")).unwrap();
    let mut snapshot = paperspoon::deck::Snapshot {
        audio: serde_json::from_value(json!({"state":"known","uid":"a","muted":false})).unwrap(),
        ..Default::default()
    };
    deck.publish(1, &snapshot);
    assert!(deck.capture(4).is_some());
    assert!(deck.capture(1).is_none());
    let audio = Audio::Known {
        uid: "a".into(),
        muted: None,
        volume: Some(50),
    };
    snapshot.audio = negotiated_audio(audio.clone(), false);
    deck.publish(1, &snapshot);
    assert!(deck.capture(1).is_none());
    snapshot.audio = negotiated_audio(audio, true);
    deck.publish(1, &snapshot);
    assert!(deck.capture(1).is_some());
    assert!(deck.capture(4).is_none());
}

#[test]
#[cfg(target_os = "macos")]
fn socket_lifecycle_preserves_foreign_files_and_rejects_non_private_paths() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("d");
    let path = dir.join("deck.sock");
    let server = Server::bind(&dir).unwrap();
    assert!(Server::bind(&dir).is_err());
    assert_eq!(fs::metadata(dir.join("icons")).unwrap().mode() & 0o077, 0);
    drop(server);
    assert!(!path.exists());
    drop(UnixListener::bind(&path).unwrap());
    // A concurrent fork can retain a copy until exec on macOS. Establish
    // that the fixture really is stale before testing stale-path recovery.
    let deadline = Instant::now() + Duration::from_secs(2);
    while UnixStream::connect(&path).is_ok() {
        assert!(Instant::now() < deadline, "test listener still open");
        std::thread::sleep(Duration::from_millis(10));
    }
    let server = Server::bind(&dir).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "keep").unwrap();
    drop(server);
    assert!(Server::bind(&dir).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "keep");
    let public = temp.path().join("bad");
    fs::create_dir(&public).unwrap();
    fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Server::bind(&public).is_err());
    assert!(Server::bind(&temp.path().join("a".repeat(104))).is_err());
}

#[test]
fn fragmented_snapshot_refusal_disconnect_reconnect_without_replay() {
    let deck = Arc::new(Deck::parse(include_str!("../../../../examples/deck.toml")).unwrap());
    let (wake, updates) = mpsc::sync_channel(8);
    let mut engine = Engine::new(deck.clone(), wake);
    let (tx, mut rx) = mpsc::sync_channel(8);
    deck.attach(tx);
    let wait = Duration::from_secs(2);
    for generation in 1..=2 {
        let (server, client) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(wait)).unwrap();
        let mut reader = BufReader::new(client);
        thread::scope(|scope| {
            let (owner, events) = (&mut engine, &mut rx);
            let task =
                scope.spawn(move || session(server, owner, events, &AtomicBool::new(false), true));
            let sub = receive(&mut reader);
            assert_eq!(sub["generation"], generation);
            assert_eq!(sub["bundle_ids"].as_array().unwrap().len(), 3);
            let kitty = if generation == 1 {
                "stopped"
            } else {
                "focused"
            };
            let line=json!({
                "version":1,"type":"snapshot","generation":generation,"seq":1,
                "apps":{"com.apple.Music":"stopped","com.apple.Safari":"hidden","net.kovidgoyal.kitty":kitty}
            }).to_string();
            let client = reader.get_mut();
            client.write_all(&line.as_bytes()[..15]).unwrap();
            thread::sleep(Duration::from_millis(45));
            writeln!(client, "{}", &line[15..]).unwrap();
            updates.recv_timeout(wait).unwrap();
            if generation == 1 {
                assert_eq!(deck.tap(4), "queued");
                let request = receive(&mut reader);
                assert_eq!(request["target"], "media.previous");
                let client = reader.get_mut();
                send(
                    client,
                    1,
                    json!({"type":"result","request_id":1,"accepted":false,"reason":"denied"}),
                )
                .unwrap();
                send(client,1,json!({"type":"app.state","seq":2,"bundle_id":"com.apple.Music","status":"focused"})).unwrap();
                updates.recv_timeout(wait).unwrap();
                assert_eq!(deck.snapshot().apps["com.apple.Music"], Status::Focused);
                assert_eq!(deck.tap(1), "queued");
                assert_eq!(deck.tap(1), "queued");
                let launch = receive(&mut reader);
                assert_eq!(launch["op"], "activate");
                assert_eq!(launch["request_id"], 2);
                updates.recv_timeout(wait).unwrap();
                assert!(deck.snapshot().busy.contains("net.kovidgoyal.kitty"));
                send(reader.get_mut(), 1, json!({"type":"heartbeat"})).unwrap();
                assert_eq!(receive(&mut reader)["type"], "heartbeat");
            } else {
                let client = reader.get_mut();
                send(
                    client,
                    1,
                    json!({"type":"result","request_id":2,"accepted":true}),
                )
                .unwrap();
                send(client, 2, json!({"type":"heartbeat"})).unwrap();
                assert_eq!(receive(&mut reader)["type"], "heartbeat");
                assert_eq!(deck.snapshot().apps["com.apple.Music"], Status::Stopped);
                assert_eq!(
                    deck.snapshot().apps["net.kovidgoyal.kitty"],
                    Status::Focused
                );
            }
            drop(reader);
            task.join().unwrap().unwrap();
        });
        engine.disconnect();
        updates.recv_timeout(wait).unwrap();
        assert!(deck.snapshot().busy.is_empty());
        assert_eq!(deck.tap(4), "offline");
    }
}

#[test]
fn rejects_bad_framing_and_incompatible_clients() {
    for line in [
        b"oops\n".to_vec(),
        br#"{"version":2,"type":"heartbeat","generation":1}
"#
        .to_vec(),
        vec![b'x'; MAX_LINE + 1],
    ] {
        let (server, mut client) = UnixStream::pair().unwrap();
        let mut engine = Engine::new(Arc::new(Deck::default()), mpsc::sync_channel(1).0);
        let writer = thread::spawn(move || {
            let _ = client.write_all(&line);
            client
        });
        assert!(
            session(
                server,
                &mut engine,
                &mpsc::channel().1,
                &AtomicBool::new(false),
                false
            )
            .is_err()
        );
        drop(writer.join().unwrap());
    }
}
