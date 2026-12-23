//! Finding, launching and connecting to Android emulators.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::{PermissionsExt, symlink};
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

/// What lists and starts emulators.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(try_from = "String")]
pub enum Provider {
    /// `flutter emulators`
    Flutter,
    /// `android emulator`, Google's Android CLI
    Android,
    /// The SDK's own `emulator -avd`
    #[default]
    Avd,
}

/// By hand because rmpv cannot deserialise an enum from a plain string.
impl TryFrom<String> for Provider {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        match name.as_str() {
            "flutter" => Ok(Self::Flutter),
            "android" => Ok(Self::Android),
            "avd" => Ok(Self::Avd),
            _ => Err(format!("unknown emulator provider `{name}`")),
        }
    }
}

impl Provider {
    /// The tool itself, set up to use `sdk`. Not for `Avd`, which has none.
    fn tool(self, sdk: Option<&Path>) -> Command {
        let mut cmd;
        if self == Self::Android {
            cmd = Command::new("android");
            cmd.args(sdk.map(|sdk| format!("--sdk={}", sdk.display()))).arg("emulator");
        } else {
            cmd = Command::new("flutter");
            cmd.args(["--no-version-check", "emulators"]);
        }
        if let Some(sdk) = sdk {
            cmd.env("ANDROID_HOME", sdk).env("ANDROID_SDK_ROOT", sdk);
        }
        cmd
    }

    /// Start `avd` with `args` for the emulator, wherever it comes from.
    fn launch(self, emulator: &Path, avd: &str, cold: bool, args: &[String]) -> Result<Command> {
        if self == Self::Avd {
            let mut cmd = Command::new(emulator);
            cmd.args(["-avd", avd]).args(cold.then_some("-no-snapshot-load")).args(args);
            return Ok(cmd);
        }
        let sdk = emulator.ancestors().nth(2).context("the emulator is not in an SDK")?;
        let cache = cache_dir()?;
        let wrapped = wrap_sdk(sdk, &cache)?;
        let mut cmd = self.tool(Some(&wrapped));
        cmd.env("DROIDVIEW_SDK", sdk).env("DROIDVIEW_ARGS", args.join("\n"));
        if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
            cmd.env("DROIDVIEW_CONFIG_HOME", config);
        }
        if self == Self::Flutter {
            cmd.env("XDG_CONFIG_HOME", flutter_config(&wrapped, &cache)?);
        }
        match self {
            Self::Android => cmd.arg("start").args(cold.then_some("--cold")).arg(avd),
            _ => cmd.args(["--launch", avd]).args(cold.then_some("--cold")),
        };
        Ok(cmd)
    }
}

/// Runs the real emulator with the arguments that the tool in between has no
/// options for, unless it is only asked for information.
const WRAPPER: &str = r#"#!/bin/sh
export ANDROID_HOME="$DROIDVIEW_SDK" ANDROID_SDK_ROOT="$DROIDVIEW_SDK"
unset XDG_CONFIG_HOME
[ -z "$DROIDVIEW_CONFIG_HOME" ] || export XDG_CONFIG_HOME="$DROIDVIEW_CONFIG_HOME"
case " $*" in
*" -avd "* | *" @"*)
    set -f
    IFS='
'
    exec "$DROIDVIEW_SDK/emulator/emulator" "$@" $DROIDVIEW_ARGS
    ;;
esac
exec "$DROIDVIEW_SDK/emulator/emulator" "$@"
"#;

fn cache_dir() -> Result<PathBuf> {
    let env = |k| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let cache = env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache")));
    Ok(cache.context("neither $XDG_CACHE_HOME nor $HOME is set")?.join("droidview"))
}

/// An SDK in `dir` that is `sdk` through links, but for the emulator's `WRAPPER`.
/// Made afresh, as either may have changed. Safe to repeat while in use.
fn wrap_sdk(sdk: &Path, dir: &Path) -> Result<PathBuf> {
    let wrapped = dir.join("sdk");
    let emulator = wrapped.join("emulator");
    fs::create_dir_all(&emulator).with_context(|| format!("creating {}", emulator.display()))?;
    link_all(sdk, &wrapped, "emulator")?;
    link_all(&sdk.join("emulator"), &emulator, "emulator")?;
    replace(&emulator.join("emulator"), WRAPPER)?;
    Ok(wrapped)
}

/// A directory with settings that make Flutter use `sdk`. What the user chose with
/// `flutter config --android-sdk` would otherwise go before $ANDROID_HOME.
fn flutter_config(sdk: &Path, dir: &Path) -> Result<PathBuf> {
    let config = dir.join("flutter");
    fs::create_dir_all(&config).with_context(|| format!("creating {}", config.display()))?;
    replace(&config.join("settings"), &format!("{{\"android-sdk\": {:?}}}\n", sdk.display().to_string()))?;
    Ok(config)
}

/// Write an executable file by rename, as someone may be reading the old one.
fn replace(path: &Path, content: &str) -> Result<()> {
    if fs::read_to_string(path).ok().as_deref() != Some(content) {
        let new = path.with_extension(std::process::id().to_string());
        fs::write(&new, content)?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
        fs::rename(&new, path)?;
    }
    Ok(())
}

/// Link everything in `from` into `to`, except `skip`, and drop other links.
fn link_all(from: &Path, to: &Path, skip: &str) -> Result<()> {
    for entry in fs::read_dir(to)?.flatten() {
        let target = fs::read_link(entry.path());
        if target.is_ok_and(|t| t != from.join(entry.file_name()) || !t.exists()) {
            let _ = fs::remove_file(entry.path());
        }
    }
    let entries = fs::read_dir(from).with_context(|| format!("reading {}", from.display()))?;
    for entry in entries.flatten().filter(|e| e.file_name() != skip) {
        match symlink(entry.path(), to.join(entry.file_name())) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LaunchOptions {
    pub provider: Provider,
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

    /// Some emulators started elsewhere only accept tokens signed by Android
    /// Studio, so they cannot be mirrored.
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

/// List AVDs through `provider`, or the SDK should that fail.
pub async fn list_avds(provider: Provider, sdk: Option<&str>) -> Result<Vec<Avd>> {
    let mut cmd = provider.tool(sdk.map(Path::new));
    let avds = match provider {
        Provider::Flutter => {
            output(&mut cmd, Duration::from_secs(20)).await.map(|out| parse_flutter(&out))
        }
        Provider::Android => {
            output(cmd.arg("list"), Duration::from_secs(20)).await.map(|out| parse_ids(&out))
        }
        Provider::Avd => Ok(Vec::new()),
    };
    if let Ok(avds) = avds
        && !avds.is_empty()
    {
        return Ok(avds);
    }
    let mut cmd = Command::new(emulator_binary(sdk)?);
    Ok(parse_ids(&output(cmd.arg("-list-avds"), Duration::from_secs(10)).await?))
}

/// Parse one id a line. Notices and log lines come in between; they have spaces.
fn parse_ids(out: &str) -> Vec<Avd> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains(['|', ' ']))
        .map(|id| Avd { id: id.into(), name: id.replace('_', " ") })
        .collect()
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
    /// The emulator, or the tool that starts it and then exits.
    child: Child,
    provider: Provider,
}

impl Owned {
    fn state(&mut self) -> ChildState {
        let status = match self.child.try_wait() {
            Ok(Some(status)) => status,
            _ => return ChildState::Running,
        };
        // A tool that is done leaves the emulator running, unless it failed. Its
        // status does not tell: Flutter's is 0 even for an unknown AVD.
        if self.provider == Provider::Avd || processes(&self.avd).is_empty() {
            ChildState::Exited(status)
        } else {
            ChildState::Running
        }
    }

    /// Without the emulator's cooperation. SIGTERM is a clean exit too.
    fn terminate(&self) {
        let mut pids = self.child.id().into_iter().collect::<Vec<_>>();
        if self.provider != Provider::Avd {
            pids.extend(processes(&self.avd));
        }
        for pid in pids.into_iter().filter_map(|p| rustix::process::Pid::from_raw(p as i32)) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
    }
}

/// Emulators for `avd`, including those that have yet to advertise themselves.
fn processes(avd: &str) -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .filter(|pid| {
            let cmdline = fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            runs(&cmdline, avd)
        })
        .collect()
}

fn runs(cmdline: &str, avd: &str) -> bool {
    let args: Vec<_> = cmdline.split('\0').collect();
    let name = args[0].rsplit('/').next().unwrap_or_default();
    (name == "emulator" || name.starts_with("qemu-system-"))
        && (args.windows(2).any(|w| w == ["-avd", avd])
            || args.iter().any(|a| a.strip_prefix('@') == Some(avd)))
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
        let mut args: Vec<String> =
            ["-no-window", "-grpc-use-token", "-grpc"].map(String::from).into();
        args.push(free_port()?.to_string());
        args.extend(["-gpu".into(), opts.gpu.clone().unwrap_or_else(|| "host".into())]);
        if !opts.keep {
            args.extend(["-idle-grpc-timeout".into(), LEASH_SECS.to_string()]);
        }
        args.extend(opts.args.iter().cloned());
        let emulator = emulator_binary(opts.sdk.as_deref())?;
        let cold = opts.cold_boot == Some(true);
        let mut cmd = opts.provider.launch(&emulator, avd, cold, &args)?;
        let log = File::create(log).with_context(|| format!("creating {}", log.display()))?;
        // Its own process group: a signal aimed at Neovim must not cut short
        // the emulator's snapshot save.
        let child = cmd
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0)
            .spawn()
            .with_context(|| format!("running `{}`", cmd.as_std().get_program().display()))?;
        self.lock().push(Owned {
            avd: avd.into(),
            keep: opts.keep,
            child,
            provider: opts.provider,
        });
        if !opts.keep {
            tokio::spawn(self.clone().hold_leash(avd.to_string()));
        }
        Ok(())
    }

    /// State of the emulator we started for `avd`; forgets it once it has exited.
    fn poll(&self, avd: &str) -> ChildState {
        let mut owned = self.lock();
        let Some(pos) = owned.iter().position(|o| o.avd == avd) else { return ChildState::Unknown };
        let state = owned[pos].state();
        if !matches!(state, ChildState::Running) {
            owned.remove(pos);
        }
        state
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
            if !matches!(o.state(), ChildState::Running) {
                continue;
            }
            let graceful = async {
                let instance = running().into_iter().find(|i| i.avd == o.avd).context("gone")?;
                shutdown(&instance).await
            };
            if !matches!(timeout(Duration::from_millis(800), graceful).await, Ok(Ok(()))) {
                // Not reachable yet: still starting.
                o.terminate();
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
    // The Android CLI rewrites its progress in place, and ends with an advert.
    let lines = || text.split(['\n', '\r']).filter(|l| !l.contains("android update"));
    let find = |level: &str| lines().find(|l| l.contains(level));
    find("FATAL")
        .or_else(|| find("No emulator found")) // Flutter goes on to list those there are.
        .or_else(|| find("PANIC"))
        .or_else(|| find("ERROR"))
        .or_else(|| lines().rev().find(|l| !l.trim().is_empty()))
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
    fn parses_plain_lists() {
        let out = "INFO    | Storing crashdata\nmedium_phone\n\nA new version is available.\n";
        assert_eq!(parse_ids(out), [Avd { id: "medium_phone".into(), name: "medium phone".into() }]);
    }

    /// A scratch directory with an SDK whose emulator prints its arguments.
    fn fake_sdk(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("droidview-test-{}-{name}", std::process::id()));
        let sdk = dir.join("real");
        fs::create_dir_all(sdk.join("emulator/lib64")).unwrap();
        fs::create_dir_all(sdk.join("platform-tools")).unwrap();
        let emulator = sdk.join("emulator/emulator");
        fs::write(&emulator, "#!/bin/sh\nprintf '[%s]' \"$ANDROID_HOME\" \"$@\"\n").unwrap();
        fs::set_permissions(&emulator, fs::Permissions::from_mode(0o755)).unwrap();
        (dir, sdk)
    }

    #[test]
    fn the_wrapper_adds_arguments_when_an_avd_is_started() {
        let (dir, sdk) = fake_sdk("wrapper");
        let wrapped = wrap_sdk(&sdk, &dir).unwrap();
        let run = |args: &[&str]| {
            let mut cmd = std::process::Command::new(wrapped.join("emulator/emulator"));
            cmd.args(args).env("DROIDVIEW_SDK", &sdk).env("DROIDVIEW_ARGS", "-no-window\n-prop\na=b *");
            let out = String::from_utf8(cmd.output().unwrap().stdout).unwrap();
            out.replace(sdk.to_str().unwrap(), "SDK")
        };
        assert_eq!(run(&["-avd", "p"]), "[SDK][-avd][p][-no-window][-prop][a=b *]");
        assert_eq!(run(&["@p"]), "[SDK][@p][-no-window][-prop][a=b *]");
        assert_eq!(run(&["-list-avds"]), "[SDK][-list-avds]");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_wrapped_sdk_follows_the_real_one() {
        let (dir, sdk) = fake_sdk("links");
        let wrapped = wrap_sdk(&sdk, &dir).unwrap();
        fs::remove_dir(sdk.join("platform-tools")).unwrap();
        fs::create_dir(sdk.join("licenses")).unwrap();
        assert_eq!(wrap_sdk(&sdk, &dir).unwrap(), wrapped);
        assert!(fs::read_link(wrapped.join("platform-tools")).is_err());
        assert_eq!(fs::read_link(wrapped.join("licenses")).unwrap(), sdk.join("licenses"));
        assert!(wrapped.join("emulator/lib64").is_dir());
        assert!(fs::symlink_metadata(wrapped.join("emulator/emulator")).unwrap().is_file());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn providers_are_named() {
        let parse = |name: &str| Provider::try_from(name.to_string());
        assert_eq!(parse("flutter"), Ok(Provider::Flutter));
        assert_eq!(parse("android"), Ok(Provider::Android));
        assert_eq!(parse("avd"), Ok(Provider::Avd));
        assert!(parse("studio").is_err());
    }

    #[tokio::test]
    async fn a_tool_that_left_no_emulator_has_failed() {
        for provider in [Provider::Flutter, Provider::Android, Provider::Avd] {
            let mut child = Command::new("true").spawn().unwrap();
            child.wait().await.unwrap();
            let avd = "droidview-no-such-avd".to_string();
            let state = Owned { avd, keep: false, child, provider }.state();
            assert!(matches!(state, ChildState::Exited(_)));
        }
    }

    #[test]
    fn recognises_the_emulator_of_an_avd() {
        assert!(runs("/sdk/emulator\0-avd\0p\0", "p"));
        assert!(runs("/sdk/qemu/qemu-system-x86_64-headless\0@p\0-no-window\0", "p"));
        assert!(!runs("/sdk/qemu/qemu-system-x86_64\0-avd\0p2\0", "p"));
        assert!(!runs("flutter\0emulators\0--launch\0p\0", "p"));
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
