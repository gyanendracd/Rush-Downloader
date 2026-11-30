//! Share links that open from any network.
//!
//! By themselves the links of share.rs are answered on the local network
//! only: a device elsewhere cannot reach this computer. With this turned on,
//! Cloudflare's own helper program (`cloudflared`) opens a "quick tunnel":
//! Cloudflare gives a web address of its own (https://….trycloudflare.com),
//! and whatever is asked of that address is passed to the app on this
//! computer through a connection the helper keeps open outwards. So the same
//! sessions get links that open anywhere, with no account and nothing set
//! up on the router.
//!
//! What this costs is said to the user where it is turned on: the files pass
//! through Cloudflare's servers on their way (they are not kept there), and
//! the address lasts only as long as the helper runs, so links made with it
//! stop when the app closes or this is turned off. Nothing more is exposed
//! than before: only a link with a session's long random key is answered.
//!
//! The helper is the engine's to install, from Cloudflare's release page and
//! checked against the sums published there (crates/engine/src/deps.rs),
//! the first time this is turned on.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

use crate::share::Shares;

/// The helper's name, as the engine installs it.
pub const HELPER: &str = "cloudflared";

/// A tunnel that is not up after this long is given up.
const READY_WITHIN: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Default, PartialEq)]
enum Phase {
    #[default]
    Off,
    Starting,
    On,
    Failed,
}

/// How far links reach, as the interface shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reach {
    /// "off": the local network only. "starting": the tunnel is being got
    /// ready. "on": links open anywhere. "failed": it could not be done.
    pub state: &'static str,
    /// The address links are made with while it is on.
    pub url: Option<String>,
    pub error: Option<String>,
}

#[derive(Default)]
struct State {
    phase: Phase,
    child: Option<Child>,
    url: Option<String>,
    error: Option<String>,
    /// Goes up each time the tunnel is asked for or turned off, so what an
    /// earlier try still has to say is not listened to.
    run: u64,
}

impl State {
    /// Ends the helper, if one runs.
    fn end(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

type Notify = Box<dyn Fn(Reach) + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    notify: Mutex<Option<Notify>>,
    shares: Shares,
}

/// The tunnel, if any, that carries share links beyond this network.
#[derive(Clone)]
pub struct Tunnel(Arc<Inner>);

impl Tunnel {
    pub fn new(shares: Shares) -> Tunnel {
        Tunnel(Arc::new(Inner { state: Mutex::new(State::default()), notify: Mutex::new(None), shares }))
    }

    /// Calls back whenever how far links reach changes.
    pub fn on_change(&self, notify: impl Fn(Reach) + Send + Sync + 'static) {
        *self.0.notify.lock().unwrap() = Some(Box::new(notify));
    }

    pub fn reach(&self) -> Reach {
        let state = self.0.state.lock().unwrap();
        Reach {
            state: match state.phase {
                Phase::Off => "off",
                Phase::Starting => "starting",
                Phase::On => "on",
                Phase::Failed => "failed",
            },
            url: state.url.clone(),
            error: state.error.clone(),
        }
    }

    fn tell(&self) {
        let reach = self.reach();
        if let Some(notify) = self.0.notify.lock().unwrap().as_ref() {
            notify(reach);
        }
    }

    /// Says the tunnel is being got ready, which may take a while (the
    /// helper is downloaded the first time). The run it gives is what
    /// [`Tunnel::open`] and [`Tunnel::failed`] are then given, so a try that
    /// was turned off meanwhile changes nothing.
    pub fn begin(&self) -> u64 {
        let run = {
            let mut state = self.0.state.lock().unwrap();
            state.end();
            state.run += 1;
            state.phase = Phase::Starting;
            state.url = None;
            state.error = None;
            state.run
        };
        self.0.shares.set_public(None);
        self.tell();
        run
    }

    /// The try could not be carried through: links stay on the local network.
    pub fn failed(&self, run: u64, why: String) {
        {
            let mut state = self.0.state.lock().unwrap();
            // One that already failed keeps the reason it gave first.
            if state.run != run || matches!(state.phase, Phase::Off | Phase::Failed) {
                return;
            }
            state.end();
            state.phase = Phase::Failed;
            state.url = None;
            state.error = Some(why.clone());
        }
        tracing::warn!("the share tunnel failed: {why}");
        self.0.shares.set_public(None);
        self.tell();
    }

    /// Starts the helper, pointed at the port share links are answered on,
    /// and waits (elsewhere) for Cloudflare to give its address.
    pub fn open(&self, run: u64, program: &Path, port: u16) {
        let mut command = Command::new(program);
        command
            .args(["tunnel", "--no-autoupdate", "--url", &format!("http://127.0.0.1:{port}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window of its own.
            command.creation_flags(0x0800_0000);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => return self.failed(run, format!("Cloudflare's helper could not be started: {e}")),
        };
        tie_to_app(&child);
        let said = child.stderr.take();
        {
            let mut state = self.0.state.lock().unwrap();
            if state.run != run {
                // Turned off while the helper was being found.
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            state.child = Some(child);
        }
        tracing::info!(port, "opening a tunnel for share links");

        // What the helper says: the address it was given, that it is
        // connected, and, when it ends, why.
        let this = self.clone();
        std::thread::spawn(move || {
            let (mut url, mut trouble) = (None, None);
            if let Some(said) = said {
                for line in BufReader::new(said).lines().map_while(Result::ok) {
                    if url.is_none() {
                        url = tunnel_url(&line);
                    }
                    if let Some(why) = trouble_in(&line) {
                        trouble = Some(why);
                    }
                    if line.contains("Registered tunnel connection") {
                        if let Some(url) = &url {
                            this.ready(run, url.clone());
                        }
                    }
                }
            }
            this.failed(run, trouble.unwrap_or_else(|| "Cloudflare's tunnel stopped".into()));
        });

        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(READY_WITHIN);
            let waiting = {
                let state = this.0.state.lock().unwrap();
                state.run == run && state.phase == Phase::Starting
            };
            if waiting {
                this.failed(run, "Cloudflare's tunnel did not come up in time. Check the internet connection and try again".into());
            }
        });
    }

    /// The tunnel is up: links are made with Cloudflare's address from now on.
    fn ready(&self, run: u64, url: String) {
        {
            let mut state = self.0.state.lock().unwrap();
            if state.run != run || state.phase != Phase::Starting {
                return;
            }
            state.phase = Phase::On;
            state.url = Some(url.clone());
        }
        tracing::info!("share links now open from any network");
        self.0.shares.set_public(Some(url));
        self.tell();
    }

    /// Turns it off: links are answered on the local network only again,
    /// and those made with Cloudflare's address stop working.
    pub fn stop(&self) {
        {
            let mut state = self.0.state.lock().unwrap();
            state.end();
            state.run += 1;
            state.phase = Phase::Off;
            state.url = None;
            state.error = None;
        }
        self.0.shares.set_public(None);
        self.tell();
    }
}

/// The address Cloudflare gave, read from a line the helper wrote.
fn tunnel_url(line: &str) -> Option<String> {
    let from = line.find("https://")?;
    let url: String = line[from..].chars().take_while(|c| !c.is_whitespace() && *c != '|').collect();
    let host = url.strip_prefix("https://")?;
    let fine = host.ends_with(".trycloudflare.com")
        && host.len() > ".trycloudflare.com".len()
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    fine.then_some(url)
}

/// What went wrong, read from a line the helper wrote ("… ERR <what>").
fn trouble_in(line: &str) -> Option<String> {
    let (_, what) = line.split_once(" ERR ")?;
    let what = what.trim();
    (!what.is_empty()).then(|| format!("Cloudflare's helper says: {what}"))
}

/// Makes the helper end with the app, however the app ends: it is put in a
/// job that Windows closes, with everything in it, when the app is gone.
#[cfg(windows)]
fn tie_to_app(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    // Kept for as long as the app runs: closing it is what ends the helper.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if !job.is_null() {
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(limits).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
        }
        job as usize
    });
    if job != 0 {
        unsafe {
            AssignProcessToJobObject(job as HANDLE, child.as_raw_handle() as HANDLE);
        }
    }
}

/// Elsewhere the helper is ended when this is turned off; it may outlive an
/// app that is killed.
#[cfg(not(windows))]
fn tie_to_app(_child: &Child) {}

/* ---------- commands ---------- */

#[tauri::command]
pub fn share_reach(tunnel: tauri::State<Tunnel>) -> Reach {
    tunnel.reach()
}

/// Turns sharing beyond this network on or off. On, the helper is installed
/// first if the app has none; the answer comes at once, and what follows is
/// told as it happens.
#[tauri::command]
pub async fn set_share_internet(
    app: tauri::State<'_, crate::AppState>,
    shares: tauri::State<'_, Shares>,
    tunnel: tauri::State<'_, Tunnel>,
    on: bool,
) -> Result<Reach, String> {
    if !on {
        tunnel.stop();
        return Ok(tunnel.reach());
    }
    let run = tunnel.begin();
    let engine = app.0.clone();
    let found = match engine.ensure_tool(HELPER).await {
        Ok(program) => shares.port().map(|port| (program, port)),
        Err(why) => Err(format!("Cloudflare's helper could not be installed: {why}")),
    };
    match found {
        Ok((program, port)) => tunnel.open(run, &program, port),
        Err(why) => tunnel.failed(run, why),
    }
    Ok(tunnel.reach())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_read_from_what_the_helper_says() {
        let boxed = "2026-12-01T10:00:02Z INF |  https://seasonal-deck-organisms-sf.trycloudflare.com                                     |";
        assert_eq!(tunnel_url(boxed).as_deref(), Some("https://seasonal-deck-organisms-sf.trycloudflare.com"));
        assert_eq!(tunnel_url("INF https://a-b.trycloudflare.com").as_deref(), Some("https://a-b.trycloudflare.com"));
        // Other addresses it mentions are not the tunnel's.
        assert_eq!(tunnel_url("INF Thank you for trying Cloudflare Tunnel. See https://www.cloudflare.com/website-terms/"), None);
        assert_eq!(tunnel_url("INF https://developers.cloudflare.com/cloudflare-one/connections/connect-apps"), None);
        assert_eq!(tunnel_url("INF https://.trycloudflare.com"), None);
        assert_eq!(tunnel_url("INF https://evil.example/x.trycloudflare.com"), None);
        assert_eq!(tunnel_url("INF Starting tunnel"), None);
    }

    #[test]
    fn trouble_is_read_from_what_the_helper_says() {
        assert_eq!(
            trouble_in("2026-12-01T10:00:02Z ERR failed to request quick Tunnel: 429 Too Many Requests").as_deref(),
            Some("Cloudflare's helper says: failed to request quick Tunnel: 429 Too Many Requests")
        );
        assert_eq!(trouble_in("2026-12-01T10:00:02Z INF Registered tunnel connection connIndex=0"), None);
    }

    #[test]
    fn links_follow_the_tunnel_and_come_back_when_it_goes() {
        let dir = std::env::temp_dir().join(format!("rushdownload-tunnel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"alpha").unwrap();
        let shares = Shares::new();
        let made = shares.open(&[dir.join("a.txt").display().to_string()]).unwrap();
        assert!(made.url.starts_with("http://"));
        let tunnel = Tunnel::new(shares.clone());
        let told = Arc::new(Mutex::new(Vec::new()));
        let seen = told.clone();
        tunnel.on_change(move |reach| seen.lock().unwrap().push(reach.state));

        // Got ready: nothing changes for the links until Cloudflare's address is known.
        let run = tunnel.begin();
        assert_eq!(tunnel.reach().state, "starting");
        assert_eq!(shares.list()[0].url, made.url);
        tunnel.ready(run, "https://a-b.trycloudflare.com".into());
        assert_eq!(tunnel.reach(), Reach { state: "on", url: Some("https://a-b.trycloudflare.com".into()), error: None });
        assert_eq!(shares.list()[0].url, format!("https://a-b.trycloudflare.com/s/{}", made.id));
        assert!(!shares.list()[0].local_only);

        // It went away: the links are the local ones again, and why is said.
        tunnel.failed(run, "it stopped".into());
        assert_eq!(tunnel.reach(), Reach { state: "failed", url: None, error: Some("it stopped".into()) });
        assert_eq!(shares.list()[0].url, made.url);

        // What an earlier try still has to say is not listened to.
        let again = tunnel.begin();
        tunnel.ready(run, "https://old.trycloudflare.com".into());
        tunnel.failed(run, "old".into());
        assert_eq!(tunnel.reach().state, "starting");
        tunnel.ready(again, "https://new-one.trycloudflare.com".into());
        assert!(shares.list()[0].url.starts_with("https://new-one.trycloudflare.com/s/"));

        // Turned off.
        tunnel.stop();
        assert_eq!(tunnel.reach(), Reach { state: "off", url: None, error: None });
        assert_eq!(shares.list()[0].url, made.url);
        tunnel.ready(again, "https://late.trycloudflare.com".into());
        assert_eq!(tunnel.reach().state, "off");
        assert_eq!(*told.lock().unwrap(), ["starting", "on", "failed", "starting", "on", "off"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
