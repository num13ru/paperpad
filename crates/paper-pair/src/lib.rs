//! Paired PaperPad identities and authenticated transport.
mod transport;
use anyhow::{Context, Result, ensure};
use ring::digest::{SHA256, digest};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
pub use transport::{accept, connect};

pub const PORT: u16 = 5582;
pub const FILES: [&str; 3] = ["host.der", "cert.der", "key.der"];

pub fn default_store() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context("missing HOME")?;
    Ok(base.join("paperspoon/pairing"))
}
fn valid(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value.len() <= 255
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn private(dir: &Path) -> Result<()> {
    let m = fs::symlink_metadata(dir).with_context(|| format!("open {}", dir.display()))?;
    // SAFETY: geteuid has no preconditions.
    ensure!(
        m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == unsafe { libc::geteuid() },
        "{} must be an owner-only directory",
        dir.display()
    );
    Ok(())
}
fn create(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("create new directory {}", dir.display()))
}
fn write(path: PathBuf, value: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(value)?;
    f.sync_all()?;
    Ok(())
}
fn identity(dir: &Path, name: &str) -> Result<()> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
    let mut params = rcgen::CertificateParams::new(vec![name.to_owned()])?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    let cert = params.self_signed(&key)?;
    write(dir.join("key.der"), &key.serialize_der())?;
    write(dir.join("cert.der"), cert.der())
}
fn cert(dir: &Path) -> Result<CertificateDer<'static>> {
    Ok(fs::read(dir.join("cert.der"))?.into())
}
fn key(dir: &Path) -> Result<PrivateKeyDer<'static>> {
    Ok(PrivatePkcs8KeyDer::from(fs::read(dir.join("key.der"))?).into())
}
pub fn init(host: &Path) -> Result<()> {
    if let Some(parent) = host.parent() {
        fs::create_dir_all(parent)?
    }
    create(host)?;
    create(&host.join("devices"))?;
    create(&host.join("revoked"))?;
    identity(host, "paperspoon.local")
}
pub fn issue(host: &Path, device: &Path) -> Result<()> {
    private(host)?;
    let public = cert(host)?;
    create(device)?;
    identity(device, "paperpad.local")?;
    write(device.join("host.der"), &public)
}
fn fingerprint(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::from("sha256:");
    for b in digest(&SHA256, bytes).as_ref() {
        write!(&mut out, "{b:02x}").unwrap()
    }
    out
}
#[derive(Clone, Debug)]
pub struct Peer {
    path: PathBuf,
    name: String,
    pin: String,
    tasks: Vec<String>,
}
impl Peer {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn fingerprint(&self) -> &str {
        &self.pin
    }
    pub fn tasks(&self) -> &[String] {
        &self.tasks
    }
    pub fn active(&self) -> bool {
        cert(&self.path).is_ok_and(|c| fingerprint(&c) == self.pin)
    }
    pub fn allows(&self, id: &str) -> bool {
        self.tasks.iter().any(|t| t == id) && self.active()
    }
}
pub fn inspect(host: &Path, name: &str) -> Result<Peer> {
    private(host)?;
    ensure!(valid(name), "invalid device name");
    let path = host.join("devices").join(name);
    private(&path)?;
    let pin = fingerprint(&cert(&path)?);
    let tasks = fs::read_to_string(path.join("tasks"))?
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ensure!(tasks.iter().all(|id| valid(id)), "invalid task ID");
    Ok(Peer {
        path,
        name: name.to_owned(),
        pin,
        tasks,
    })
}
pub fn list(host: &Path) -> Result<Vec<Peer>> {
    private(host)?;
    fs::read_dir(host.join("devices"))?
        .map(|entry| inspect(host, entry?.file_name().to_str().context("invalid name")?))
        .collect()
}
pub fn register(host: &Path, name: &str, device: &Path, tasks: &[String]) -> Result<Peer> {
    private(host)?;
    ensure!(
        valid(name) && tasks.iter().all(|id| valid(id)),
        "invalid device name or task ID"
    );
    ensure!(
        fs::read(device.join("host.der"))? == cert(host)?.as_ref(),
        "host mismatch"
    );
    let public = cert(device)?;
    let pin = fingerprint(&public);
    ensure!(
        !list(host)?.iter().any(|p| p.pin == pin || p.name == name),
        "already registered"
    );
    ensure!(
        !host.join("revoked").join(&pin).try_exists()?,
        "revoked identity"
    );
    let staging = host.join(&pin);
    create(&staging)?;
    write(staging.join("cert.der"), &public)?;
    write(staging.join("tasks"), tasks.join("\n").as_bytes())?;
    fs::rename(staging, host.join("devices").join(name))?;
    inspect(host, name)
}
pub fn revoke(host: &Path, name: &str) -> Result<()> {
    let peer = inspect(host, name)?;
    fs::rename(peer.path, host.join("revoked").join(peer.pin))?;
    Ok(())
}
#[cfg(test)]
mod tests;
