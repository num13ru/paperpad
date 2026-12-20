use anyhow::{Context, Result, bail, ensure};
use paper_pair::{self as pair, Peer};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const USAGE: &str = "paperpair init | devices | list | inspect NAME | revoke NAME | pair --name NAME [--allow TASK]... [--output NEW_DIR] [--replace]";
const REMOTE: &str = "/extensions/paperpad/pairing";

fn mtp(serial: Option<&str>, args: &[&str]) -> Result<String> {
    let mut command = Command::new("mtp-rs");
    if let Some(serial) = serial {
        command.args(["--device", serial]);
    }
    let output = command.args(args).output().context("run mtp-rs")?;
    ensure!(
        output.status.success(),
        "mtp-rs {} failed: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}
fn kindle(devices: &str) -> Result<&str> {
    let mut lines = devices.lines().filter(|l| !l.trim().is_empty());
    let line = lines.next().context("connect one Kindle over USB")?;
    ensure!(
        lines.next().is_none() && line.contains("Kindle") && line.contains("1949:"),
        "expected exactly one Amazon Kindle"
    );
    line.split_whitespace()
        .find_map(|s| s.strip_prefix("serial="))
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric()))
        .context("missing Kindle serial")
}
fn deploy(dir: &Path, replace: bool) -> Result<()> {
    let devices = mtp(None, &["devices"])?;
    let serial = Some(kindle(&devices)?);
    let entries = mtp(serial, &["ls", "/extensions/paperpad"])?;
    let exists = entries
        .lines()
        .any(|l| l.split_whitespace().last() == Some("pairing"));
    if exists {
        ensure!(
            replace,
            "pairing exists, use --replace only after revoking the old device"
        )
    } else {
        mtp(serial, &["mkdir", REMOTE])?;
    }
    for file in pair::FILES {
        let path = dir.join(file);
        let destination = format!("{REMOTE}/{file}");
        let mut args = vec![
            "put",
            path.to_str().context("USB staging path")?,
            &destination,
            "--verify",
        ];
        if exists {
            args.push("--replace")
        }
        mtp(serial, &args)?;
    }
    Ok(())
}
fn describe(peer: &Peer) {
    println!(
        "{} {} tasks={:?}",
        peer.name(),
        peer.fingerprint(),
        peer.tasks()
    )
}
fn provision(host: &Path, args: &[String]) -> Result<()> {
    let mut name = None;
    let mut output = None;
    let mut tasks = Vec::new();
    let mut replace = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--name" if name.is_none() => name = Some(args.next().context("missing name")?),
            "--output" if output.is_none() => {
                output = Some(PathBuf::from(args.next().context("missing directory")?))
            }
            "--allow" => tasks.push(args.next().context("missing task ID")?.clone()),
            "--replace" => replace = true,
            _ => bail!(USAGE),
        }
    }
    let name = name.context("missing --name")?;
    ensure!(!replace || output.is_none(), "--replace is USB only");
    let staging = tempfile::Builder::new().prefix("paperpair-").tempdir()?;
    let device = output
        .clone()
        .unwrap_or_else(|| staging.path().join("client"));
    pair::issue(host, &device)?;
    let peer = pair::register(host, name, &device, &tasks)?;
    if output.is_none()
        && let Err(e) = deploy(&device, replace)
    {
        pair::revoke(host, name).context("transfer failed, revoke the new device manually")?;
        return Err(
            e.context("USB pairing failed, grant revoked. Check partial files before retrying")
        );
    }
    describe(&peer);
    Ok(())
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().context(USAGE)?;
    let args = args.collect::<Vec<_>>();
    let host = std::env::var_os("PAPERPAIR_STORE")
        .map(PathBuf::from)
        .map_or_else(pair::default_store, Ok)?;
    match (cmd.as_str(), args.as_slice()) {
        ("init", []) => {
            pair::init(&host)?;
            println!("Host store {}", host.display())
        }
        ("devices", []) => print!("{}", mtp(None, &["devices"])?),
        ("list", []) => {
            for peer in pair::list(&host)? {
                describe(&peer)
            }
        }
        ("inspect", [name]) => describe(&pair::inspect(&host, name)?),
        ("revoke", [name]) => {
            pair::revoke(&host, name)?;
            println!("Revoked {name}")
        }
        ("pair", args) => provision(&host, args)?,
        ("--help", []) => println!("{USAGE}"),
        _ => bail!(USAGE),
    }
    Ok(())
}

#[test]
fn refuse_ambiguous_usb() {
    let one = "Amazon Kindle Paperwhite 1949:9981 serial=abc";
    assert_eq!(kindle(one).unwrap(), "abc");
    for bad in ["", "Phone 1949:1234 serial=test", &format!("{one}\n{one}")] {
        assert!(kindle(bad).is_err())
    }
}
