//! Finding, launching and connecting to Android emulators.

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep, timeout};
use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::Interceptor;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Channel, Endpoint};

pub mod proto {
    #![allow(clippy::all, deprecated)]
    tonic::include_proto!("android.emulation.control");
}
use proto::emulator_controller_client::EmulatorControllerClient;
use proto::vm_run_state::RunState;

pub type Client = EmulatorControllerClient<InterceptedService<Channel, Auth>>;

/// Without any gRPC traffic for this long an emulator we launched shuts itself
/// down, so even a SIGKILLed daemon leaves no orphan behind.
const LEASH_SECS: u64 = 120;
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LaunchOptions {
    pub sdk: Option<String>,
    pub gpu: Option<String>,
    pub args: Vec<String>,
    /// `None`: ask before booting.
    pub cold_boot: Option<bool>,
    /// Leave the emulator running after Neovim exits.
    pub keep: bool,
    pub log_dir: Option<String>,
}

/// A running emulator, as advertised in its discovery file.
#[derive(Clone, Debug)]
pub struct Instance {
    pub pid: u32,
    pub avd: String,
    pub serial: String,
    port: Option<u16>,
    token: Option<String>,
    needs_jwt: bool,
}

impl Instance {
    fn parse(pid: u32, ini: &str) -> Option<Self> {
        let kv: HashMap<_, _> = ini.lines().filter_map(|l| l.split_once('=')).collect();
        let get = |k: &str| kv.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let token = get("grpc.token");
        Some(Self {
            pid,
            avd: get("avd.id")?,
            serial: format!("emulator-{}", get("port.serial")?),
            port: get("grpc.port").and_then(|p| p.parse().ok()),
            needs_jwt: token.is_none() && get("grpc.jwks").is_some(),
            token,
        })
    }

    /// Emulators started by Android Studio or `flutter emulators --launch` only
    /// accept tokens signed by Android Studio, so they cannot be mirrored.
    pub fn attachable(&self) -> bool {
        self.port.is_some() && !self.needs_jwt
    }

    pub async fn connect(&self) -> Result<Client> {
        let port = self.port.context("emulator has no gRPC port")?;
        let bearer = match &self.token {
            Some(t) => Some(format!("Bearer {t}").parse().context("malformed gRPC token")?),
            None => None,
        };
        let channel = Endpoint::from_shared(format!("http://127.0.0.1:{port}"))?
            .connect_timeout(Duration::from_secs(5))
            .tcp_nodelay(true)
            .connect()
            .await
            .context("connecting to the emulator's gRPC port")?;
        Ok(EmulatorControllerClient::with_interceptor(channel, Auth(bearer))
            .max_decoding_message_size(64 << 20))
    }
}

#[derive(Clone)]
pub struct Auth(Option<MetadataValue<Ascii>>);

impl Interceptor for Auth {
    fn call(&mut self, mut req: tonic::Request<()>) -> Result<tonic::Request<()>, tonic::Status> {
        if let Some(bearer) = &self.0 {
            req.metadata_mut().insert("authorization", bearer.clone());
        }
        Ok(req)
    }
}

pub fn running() -> Vec<Instance> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("avd/running"));
    let home = std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".android/avd/running"));
    let mut found: Vec<Instance> = Vec::new();
    for entry in [runtime, home].into_iter().flatten().filter_map(|d| fs::read_dir(d).ok()).flatten() {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix("pid_")?.strip_suffix(".ini")?.parse().ok());
        if let Some(pid) = pid
            && alive(pid)
            && !found.iter().any(|i| i.pid == pid)
            && let Ok(ini) = fs::read_to_string(entry.path())
        {
            found.extend(Instance::parse(pid, &ini));
        }
    }
    found
}

fn alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Avd {
    pub id: String,
    pub name: String,
}

/// List AVDs through `flutter emulators`, or the SDK when Flutter is missing.
pub async fn list_avds(sdk: Option<&str>) -> Result<Vec<Avd>> {
    let mut flutter = Command::new("flutter");
    flutter.args(["--no-version-check", "emulators"]);
    if let Ok(out) = output(&mut flutter, Duration::from_secs(20)).await {
        let avds = parse_flutter(&out);
        if !avds.is_empty() {
            return Ok(avds);
        }
    }
    let out = output(
        Command::new(emulator_binary(sdk)?).arg("-list-avds"),
        Duration::from_secs(10),
    )
    .await?;
    Ok(out
        .lines()
        .map(str::trim)
        // The emulator may print log lines such as "INFO    | ..." first.
        .filter(|l| !l.is_empty() && !l.contains(['|', ' ']))
        .map(|id| Avd { id: id.into(), name: id.replace('_', " ") })
        .collect())
}

/// Parse rows of `id • name • manufacturer • platform`.
fn parse_flutter(out: &str) -> Vec<Avd> {
    out.lines()
        .filter_map(|line| {
            let cols: Vec<_> = line.split('•').map(str::trim).collect();
            match cols[..] {
                [id, name, _, "android"] => Some(Avd { id: id.into(), name: name.into() }),
                _ => None,
            }
        })
        .collect()
}

async fn output(cmd: &mut Command, limit: Duration) -> Result<String> {
    cmd.stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let out = timeout(limit, cmd.output()).await.context("timed out")??;
    if !out.status.success() {
        bail!("command failed: {}", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn emulator_binary(sdk: Option<&str>) -> Result<PathBuf> {
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    [
        sdk.map(PathBuf::from),
        env("ANDROID_HOME"),
        env("ANDROID_SDK_ROOT"),
        env("HOME").map(|h| h.join("Android/Sdk")),
    ]
    .into_iter()
    .flatten()
    .map(|root| root.join("emulator/emulator"))
    .find(|p| p.is_file())
    .context("Android emulator not found; set $ANDROID_HOME or `sdk` in setup()")
}

/// Emulators started by this daemon, which it must also shut down.
#[derive(Clone, Default)]
pub struct Fleet(Arc<Mutex<Vec<Owned>>>);

struct Owned {
    avd: String,
    keep: bool,
    child: Child,
}

enum ChildState {
    Running,
    Exited(std::process::ExitStatus),
    Unknown,
}

impl Fleet {
    pub fn needs_boot(&self, avd: &str) -> bool {
        !running().iter().any(|i| i.avd == avd) && !matches!(self.poll(avd), ChildState::Running)
    }

    /// Attach to the running `avd`, or boot it headless.
    pub async fn ensure(&self, avd: &str, opts: &LaunchOptions) -> Result<Instance> {
        if let Some(instance) = running().into_iter().find(|i| i.avd == avd) {
            if !instance.attachable() {
                bail!(
                    "{avd} is already running in its own window, which only Android Studio may \
                     mirror. Close it and run :DroidOpen {avd} to start it embedded"
                );
            }
            return Ok(instance);
        }
        self.launch(avd, opts).await
    }

    async fn launch(&self, avd: &str, opts: &LaunchOptions) -> Result<Instance> {
        let log_dir = opts.log_dir.as_ref().map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&log_dir)?;
        let log = log_dir.join("droidview-emulator.log");
        // It may still be booting for a window that was closed meanwhile.
        if !matches!(self.poll(avd), ChildState::Running) {
            self.spawn(avd, opts, &log)?;
        }

        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        loop {
            if let Some(instance) = running().into_iter().find(|i| i.avd == avd && i.attachable())
                && instance.connect().await.is_ok()
            {
                return Ok(instance);
            }
            match self.poll(avd) {
                ChildState::Running => {}
                ChildState::Exited(status) => bail!("emulator exited ({status}): {}", failure(&log)),
                ChildState::Unknown => bail!("launch cancelled"),
            }
            if Instant::now() > deadline {
                bail!("emulator did not start in time; see {}", log.display());
            }
            sleep(Duration::from_millis(100)).await;
        }
    }

    fn spawn(&self, avd: &str, opts: &LaunchOptions, log: &Path) -> Result<()> {
        let mut cmd = Command::new(emulator_binary(opts.sdk.as_deref())?);
        cmd.args(["-avd", avd, "-no-window", "-grpc-use-token"])
            .args(["-grpc", &free_port()?.to_string()])
            .args(["-gpu", opts.gpu.as_deref().unwrap_or("host")]);
        if opts.cold_boot == Some(true) {
            cmd.arg("-no-snapshot-load");
        }
        if !opts.keep {
            cmd.args(["-idle-grpc-timeout", &LEASH_SECS.to_string()]);
        }
        let log = File::create(log).with_context(|| format!("creating {}", log.display()))?;
        // Its own process group: a signal aimed at Neovim must not cut short
        // the emulator's snapshot save.
        let child = cmd
            .args(&opts.args)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0)
            .spawn()
            .context("starting the emulator")?;
        self.lock().push(Owned { avd: avd.into(), keep: opts.keep, child });
        if !opts.keep {
            tokio::spawn(self.clone().hold_leash(avd.to_string()));
        }
        Ok(())
    }

    /// State of the emulator we started for `avd`; forgets it once it has exited.
    fn poll(&self, avd: &str) -> ChildState {
        let mut owned = self.lock();
        let Some(pos) = owned.iter().position(|o| o.avd == avd) else { return ChildState::Unknown };
        match owned[pos].child.try_wait() {
            Ok(Some(status)) => {
                owned.remove(pos);
                ChildState::Exited(status)
            }
            _ => ChildState::Running,
        }
    }

    /// Regular traffic that stops `-idle-grpc-timeout` from firing while this
    /// daemon lives, whether or not a window is open.
    async fn hold_leash(self, avd: String) {
        loop {
            sleep(Duration::from_secs(LEASH_SECS / 6)).await;
            if !matches!(self.poll(&avd), ChildState::Running) {
                return;
            }
            if let Some(instance) = running().into_iter().find(|i| i.avd == avd)
                && let Ok(mut client) = instance.connect().await
            {
                let _ = client.get_vm_state(()).await;
            }
        }
    }

    /// Shut down owned emulators: all of them, or just `avd`. Returns how many.
    /// Each saves its snapshot and exits in the background.
    pub async fn shutdown(&self, avd: Option<&str>, include_kept: bool) -> usize {
        let doomed: Vec<Owned> = {
            let mut owned = self.lock();
            owned
                .extract_if(.., |o| avd.is_none_or(|a| a == o.avd) && (include_kept || !o.keep))
                .collect()
        };
        let count = doomed.len();
        for mut o in doomed {
            if matches!(o.child.try_wait(), Ok(Some(_))) {
                continue;
            }
            let graceful = async {
                let instance = running().into_iter().find(|i| i.avd == o.avd).context("gone")?;
                shutdown(&instance).await
            };
            if !matches!(timeout(Duration::from_millis(800), graceful).await, Ok(Ok(()))) {
                // Not reachable yet (still starting): SIGTERM is a clean exit too.
                if let Some(pid) = o.child.id().and_then(|p| rustix::process::Pid::from_raw(p as i32)) {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
                }
            }
        }
        count
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Owned>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub async fn shutdown(instance: &Instance) -> Result<()> {
    let mut client = instance.connect().await?;
    client.set_vm_state(proto::VmRunState { state: RunState::Shutdown as i32 }).await?;
    Ok(())
}

fn free_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

/// The most useful line of the emulator's log: the first error, as later ones
/// tend to be consequences.
fn failure(log: &Path) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let find = |level: &str| text.lines().find(|l| l.contains(level));
    find("FATAL")
        .or_else(|| find("PANIC"))
        .or_else(|| find("ERROR"))
        .or_else(|| text.lines().rev().find(|l| !l.trim().is_empty()))
        .map(|l| l.split_once('|').map_or(l, |(_, message)| message).trim().to_string())
        .unwrap_or_else(|| format!("no output; see {}", log.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flutter_table() {
        let out = "2 available emulators:\n\n\
            Id           • Name         • Manufacturer • Platform\n\n\
            medium_phone • Medium Phone • Generic      • android\n\
            apple_ios_simulator • iOS Simulator • Apple • ios\n\n\
            To run an emulator, run 'flutter emulators --launch <emulator id>'.\n";
        assert_eq!(
            parse_flutter(out),
            [Avd { id: "medium_phone".into(), name: "Medium Phone".into() }]
        );
    }

    #[test]
    fn discovery_files_decide_attachability() {
        let base = "grpc.port=8554\navd.id=p\nport.serial=5554\n";
        let open = Instance::parse(1, base).unwrap();
        assert!(open.attachable() && open.serial == "emulator-5554");
        assert!(Instance::parse(1, &format!("{base}grpc.token=abc=\n")).unwrap().attachable());
        assert!(!Instance::parse(1, &format!("{base}grpc.jwks=/x\n")).unwrap().attachable());
        assert!(Instance::parse(1, "avd.id=p\n").is_none());
    }
}
