//! Local, per-session consent for Nightfall's native monitor capture client.
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use zbus::blocking::fdo::DBusProxy;
use zbus::fdo;
use zbus::names::OwnedUniqueName;

const FRONTEND: &str = "org.freedesktop.portal.Desktop";
const APPROVAL_TTL: Duration = Duration::from_secs(30);

pub struct Policy {
    exe: PathBuf,
    executable: File,
    connectors: HashSet<String>,
}

#[derive(Clone)]
pub struct Approval {
    pub sender: OwnedUniqueName,
    pub connector: String,
    issued: Instant,
}

impl Policy {
    pub fn from_environment() -> Option<Self> {
        let configured = PathBuf::from(std::env::var_os("HALLEY_NIGHTFALL_CAPTURE_EXE")?);
        let outputs = std::env::var("HALLEY_NIGHTFALL_CAPTURE_OUTPUTS").ok()?;
        let connectors: HashSet<_> = outputs
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        if !configured.is_absolute() || connectors.is_empty() {
            return None;
        }
        let exe = configured.canonicalize().ok()?;
        // Pin the trusted file, not just its name. A replacement needs a new backend.
        let executable = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(&exe)
            .ok()?;
        let metadata = executable.metadata().ok()?;
        if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
            return None;
        }
        Some(Self {
            exe,
            executable,
            connectors,
        })
    }

    pub fn authorize(
        &self,
        bus: &DBusProxy<'_>,
        sender: OwnedUniqueName,
        connector: String,
    ) -> fdo::Result<Approval> {
        if !self.connectors.contains(&connector) {
            return Err(denied());
        }
        self.verify_client(bus, &sender)?;
        Ok(Approval {
            sender,
            connector,
            issued: Instant::now(),
        })
    }

    pub fn verify_client(&self, bus: &DBusProxy<'_>, sender: &OwnedUniqueName) -> fdo::Result<()> {
        let name = sender.as_ref().into();
        let pid = bus
            .get_connection_unix_process_id(name)
            .map_err(|_| denied())?;
        let credentials = bus
            .get_connection_credentials(sender.as_ref().into())
            .map_err(|_| denied())?;
        // A numeric PID alone can be recycled while a passed-on bus connection lives.
        let pidfd = credentials.process_fd().ok_or_else(denied)?;
        let target = format!("/proc/{pid}/exe");
        let actual_path = fs::read_link(&target).map_err(|_| denied())?;
        let actual = fs::metadata(&target).map_err(|_| denied())?;
        let expected = self.executable.metadata().map_err(|_| denied())?;
        let fdinfo = fs::read_to_string(format!("/proc/self/fdinfo/{}", pidfd.as_raw_fd()))
            .map_err(|_| denied())?;
        if actual_path.as_os_str() != self.exe.as_os_str()
            || actual.dev() != expected.dev()
            || actual.ino() != expected.ino()
            || pid == 0
            || !fdinfo.lines().any(|line| {
                line.strip_prefix("Pid:")
                    .and_then(|n| n.trim().parse().ok())
                    == Some(pid)
            })
        {
            return Err(denied());
        }
        Ok(())
    }
}

impl Approval {
    pub fn expired(&self) -> bool {
        self.issued.elapsed() >= APPROVAL_TTL
    }
}

pub fn verify_frontend(bus: &DBusProxy<'_>, owner: &str) -> fdo::Result<()> {
    let frontend = bus
        .get_name_owner(FRONTEND.try_into().expect("valid frontend name"))
        .map_err(|_| denied())?;
    crate::auth::same_owner(frontend.as_str(), owner).map_err(|_| denied())
}

pub fn matches_handle(kind: &str, handle: &str, sender: &OwnedUniqueName) -> bool {
    let Some(sender) = sender.as_str().strip_prefix(':') else {
        return false;
    };
    let component = sender.replace('.', "_");
    let mut parts = handle.split('/');
    parts
        .by_ref()
        .take(6)
        .eq(["", "org", "freedesktop", "portal", "desktop", kind])
        && parts.next() == Some(component.as_str())
        && parts.next().is_some_and(|token| !token.is_empty())
        // xdg-desktop-portal can append a second token to resolve a path collision.
        && parts.next().is_none_or(|token| !token.is_empty())
        && parts.next().is_none()
}

pub fn denied() -> fdo::Error {
    fdo::Error::AccessDenied("Nightfall monitor authorization denied".into())
}
