use super::*;
use std::io::Read;
use std::net::{TcpListener, TcpStream};

#[test]
fn authenticated_duplex_and_revocation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let host = tmp.path().join("host");
    let device = tmp.path().join("device");
    init(&host)?;
    issue(&host, &device)?;
    let trusted = register(&host, "reader", &device, &["ping".into()])?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let client = std::thread::spawn(move || connect(TcpStream::connect(address)?, &device));
    let (mut server, peer) = accept(listener.accept()?.0, &host)?;
    let mut client = client.join().unwrap()?;
    assert_eq!(peer.fingerprint(), trusted.fingerprint());
    client.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    server.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    client.write_all(b"PPFB")?;
    let mut hello = [0; 4];
    server.read_exact(&mut hello)?;
    assert_eq!(&hello, b"PPFB");
    let data = vec![43; 2_000_000];
    let send = std::thread::spawn(move || {
        server.write_all(&data)?;
        server.read_exact(&mut hello)?;
        assert_eq!(&hello, b"touc");
        Ok::<_, std::io::Error>(server)
    });
    client.write_all(b"touc")?;
    let mut frame = vec![0; 2_000_000];
    client.read_exact(&mut frame)?;
    assert!(frame.iter().all(|&b| b == 43));
    let _server = send.join().unwrap()?;
    revoke(&host, "reader")?;
    assert_eq!(client.read(&mut hello)?, 0);
    Ok(())
}
#[test]
fn unknown_clients_and_wrong_hosts_fail_closed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let host = tmp.path().join("host");
    let other = tmp.path().join("other");
    let device = tmp.path().join("device");
    init(&host)?;
    init(&other)?;
    issue(&host, &device)?;
    register(&host, "reader", &device, &[])?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    for (index, issuer) in [&host, &other].into_iter().enumerate() {
        let client = tmp.path().join(format!("device{index}"));
        issue(issuer, &client)?;
        let job = std::thread::spawn(move || connect(TcpStream::connect(address)?, &client));
        assert!(accept(listener.accept()?.0, &host).is_err());
        let result = job.join().unwrap();
        if index == 1 {
            assert!(result.is_err())
        }
    }
    Ok(())
}

#[test]
fn identity_is_scoped_to_one_certificate_and_task() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let host = tmp.path().join("host");
    init(&host)?;
    assert!(init(&host).is_err());
    let device = tmp.path().join("client");
    issue(&host, &device)?;
    assert!(register(&host, "../bad", &device, &[]).is_err());
    assert!(register(&host, "pw", &device, &["*".into()]).is_err());
    let peer = register(&host, "pw", &device, &["humanping.ping".into()])?;
    assert!(peer.allows("humanping.ping"));
    assert!(!peer.allows("paper.build"));
    assert!(!host.join("devices/pw/key.der").exists());
    assert!(register(&host, "pw", &device, &[]).is_err());
    revoke(&host, "pw")?;
    assert!(!peer.allows("humanping.ping"));
    Ok(())
}
