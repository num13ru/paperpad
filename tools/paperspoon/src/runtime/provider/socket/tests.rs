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
            let line=json!({"version":1,"type":"snapshot","generation":generation,"seq":1,"apps":{"com.apple.Music":"stopped","com.apple.Safari":"hidden","net.kovidgoyal.kitty":"background"}}).to_string();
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
                assert_eq!(deck.tap(5), "queued");
                assert_eq!(receive(&mut reader)["request_id"], 2);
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
            }
            drop(reader);
            task.join().unwrap().unwrap();
        });
        assert!(!engine.pending.contains_key(&1));
        engine.disconnect();
        updates.recv_timeout(wait).unwrap();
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
