//! Local, per-session consent for Nightfall's native monitor capture client.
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
    connectors: Vec<String>,
    active_physical_fallback: bool,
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
        let active_physical_fallback =
            std::env::var("HALLEY_NIGHTFALL_CAPTURE_FALLBACK").as_deref() == Ok("active-physical");
        let connectors: Vec<_> = outputs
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
            active_physical_fallback,
        })
    }

    pub fn resolve(&self, connector: &str) -> Result<halley_ipc::CaptureSource, String> {
        select_live_monitor(
            connector,
            &self.connectors,
            self.active_physical_fallback,
            crate::compositor::active_output_names,
            crate::compositor::resolve_physical_monitor,
        )
    }

    pub fn authorize(
        &self,
        bus: &DBusProxy<'_>,
        sender: OwnedUniqueName,
        connector: String,
    ) -> fdo::Result<Approval> {
        if !self.connectors.contains(&connector)
            && !(self.active_physical_fallback
                && connector.len() <= 64
                && !connector.is_empty()
                && connector
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
        {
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

fn select_live_monitor<T>(
    requested: &str,
    preferred: &[String],
    fallback: bool,
    active_outputs: impl FnOnce() -> Result<Vec<String>, String>,
    resolve: impl Fn(String) -> Result<T, String>,
) -> Result<T, String> {
    let original = resolve(requested.to_owned());
    if original.is_ok() || !fallback {
        return original;
    }
    let mut active = active_outputs()?;
    active.sort_unstable();
    active.dedup();
    for name in preferred
        .iter()
        .filter(|name| active.contains(name))
        .chain(active.iter().filter(|name| !preferred.contains(name)))
    {
        if name != requested {
            // The compositor validates physical output type, geometry and lock state.
            if let Ok(source) = resolve(name.clone()) {
                eventline::info!("Nightfall monitor {requested} unavailable; using {name}");
                return Ok(source);
            }
        }
    }
    original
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_output_falls_back_to_one_live_physical_display_only_when_enabled() {
        let names = || Ok(vec!["Virtual-1".into(), "DP-5".into(), "eDP-1".into()]);
        let resolve = |name: String| match name.as_str() {
            "DP-5" | "eDP-1" => Ok(name),
            _ => Err("not a live physical monitor".into()),
        };
        let preferred = ["DP-4".into(), "eDP-1".into()];
        assert!(select_live_monitor("DP-3", &preferred, false, names, resolve).is_err());
        assert_eq!(
            select_live_monitor("DP-3", &preferred, true, names, resolve).unwrap(),
            "eDP-1"
        );
        assert_eq!(
            select_live_monitor("DP-3", &["DP-4".into()], true, names, resolve).unwrap(),
            "DP-5"
        );
        assert_eq!(
            select_live_monitor("DP-5", &preferred, true, names, resolve).unwrap(),
            "DP-5"
        );
        assert!(
            select_live_monitor(
                "DP-3",
                &preferred,
                true,
                || Ok(vec!["Virtual-1".into()]),
                resolve
            )
            .is_err()
        );
    }
}
