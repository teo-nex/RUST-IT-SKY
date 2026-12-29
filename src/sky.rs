//! One Sky stdio session per occupied lane. The installed launcher owns gateway auth.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

pub const VERSION: &str = "0.1.0-beta.6.0.0";
pub const MODEL: &str = "codex/gpt-6.1-terra";
// The Python launcher is considerably heavier than the long-lived MCP pipe.
static LAUNCH: crate::gate::Gate = crate::gate::Gate::new(12);

pub fn check_storage(base: &std::path::Path) -> Result<()> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(base.as_os_str().as_bytes())?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL terminated. statvfs initializes stat on success.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: successful statvfs above.
    let stat = unsafe { stat.assume_init() };
    let available = u128::from(stat.f_bavail) * u128::from(stat.f_frsize);
    ensure!(
        available >= 5u128 << 30,
        "Sky requires 5 GiB free on installation volume ({} MiB available), nothing submitted for this batch",
        available >> 20
    );
    Ok(())
}
pub struct Session {
    child: Child,
    out: BufReader<ChildStdout>,
    id: u64,
    pub version: String,
}
impl Drop for Session {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        for _ in 0..50 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub fn installation() -> Result<(PathBuf, String)> {
    let home = PathBuf::from(env::var_os("HOME").context("HOME")?);
    let base = home.join(".codex/sky/current").canonicalize()?;
    let pin: Value = serde_json::from_slice(&fs::read(home.join(".codex/sky/selected.json"))?)?;
    ensure!(
        pin["prefix"] == base.to_str().context("Sky path")?,
        "Sky prefix mismatch"
    );
    ensure!(
        pin["version"] == VERSION,
        "Expected Sky {VERSION}, selected {}. Check ~/.codex/sky/current and selected.json",
        pin["version"]
    );
    Ok((base, VERSION.to_owned()))
}
fn check_tools(tools: &[Value]) -> Result<()> {
    for name in ["sky_delegate", "sky_status", "sky_result"] {
        let tool = tools
            .iter()
            .find(|t| t["name"] == name)
            .with_context(|| format!("Sky {VERSION} missing {name}"))?;
        let props = &tool["inputSchema"]["properties"];
        for key in ["project", "request_id"] {
            ensure!(props.get(key).is_some(), "{name} missing {key}");
        }
        if name == "sky_delegate" {
            ensure!(
                props["model"]["enum"] == json!([MODEL]),
                "Terra grant unavailable"
            );
            for key in [
                "task",
                "read",
                "check_inputs",
                "create",
                "checks",
                "max_context_bytes",
            ] {
                ensure!(props.get(key).is_some(), "{name} missing {key}");
            }
        }
    }
    Ok(())
}
impl Session {
    pub fn open() -> Result<Self> {
        let _launch = LAUNCH.acquire();
        let (base, version) = installation()?;
        let mut child =
            Command::new(PathBuf::from(env::var_os("HOME").unwrap()).join(".local/bin/sky"))
                .args(["serve", "--session-projects", "--base"])
                .arg(base)
                .args(["--allow-model", MODEL])
                .env("DO_NOT_TRACK", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut s = Self {
            child,
            out,
            id: 0,
            version,
        };
        let r=s.rpc("initialize",json!({"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"sky-swarm","version":env!("CARGO_PKG_VERSION")}}))?;
        ensure!(
            r["serverInfo"]["name"] == "sky"
                && r["serverInfo"]["version"] == s.version
                && r["protocolVersion"] == "2025-03-26",
            "expected Sky {VERSION} with MCP 2025-03-26, got {}",
            r["serverInfo"]
        );
        writeln!(
            s.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )?;
        let r = s.rpc("tools/list", json!({}))?;
        let tools = r["tools"].as_array().context("Sky tools")?;
        check_tools(tools)?;
        Ok(s)
    }
    fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params})
        )?;
        let deadline =
            Instant::now() + Duration::from_secs(if method == "tools/call" { 750 } else { 45 });
        loop {
            let mut line = Vec::new();
            // Wait on the pipe, not on model status. Bound incomplete frames too.
            while !line.ends_with(b"\n") {
                use std::os::fd::AsRawFd;
                if self.out.buffer().is_empty() {
                    let mut fd = libc::pollfd {
                        fd: self.out.get_ref().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis() as i32;
                    // SAFETY: fd points to one live descriptor for the whole call.
                    ensure!(
                        ms > 0 && unsafe { libc::poll(&mut fd, 1, ms) } > 0,
                        "Sky timeout or interrupted pipe"
                    );
                }
                let n = self.out.fill_buf()?.len();
                ensure!(n > 0, "Sky closed stdout");
                (&mut self.out)
                    .take(n as u64)
                    .read_until(b'\n', &mut line)?;
                ensure!(line.len() <= 8 * 1024 * 1024, "oversized MCP response");
            }
            let r: Value = serde_json::from_slice(&line)?;
            if r["id"] != self.id {
                continue;
            }
            if let Some(err) = r.get("error") {
                bail!("Sky RPC: {}", err["message"])
            }
            return Ok(r["result"].clone());
        }
    }
    pub fn call(&mut self, name: &str, args: &Value) -> Result<Value> {
        let data = self.rpc("tools/call", json!({"name":name,"arguments":args}))?;
        let text = data["content"][0]["text"]
            .as_str()
            .context("Sky receipt missing")?;
        if data["isError"] == true {
            bail!("Sky: {}", text.chars().take(400).collect::<String>())
        }
        Ok(serde_json::from_str(text)?)
    }
    pub fn ping(&mut self) -> Result<()> {
        self.rpc("ping", json!({}))?;
        Ok(())
    }
}

#[test]
fn sky6_requires_session_scope_and_recovery_tools() {
    let mut tools = vec![];
    for name in ["sky_delegate", "sky_status", "sky_result"] {
        tools
            .push(json!({"name":name,"inputSchema":{"properties":{"project":{},"request_id":{}}}}));
    }
    let props = &mut tools[0]["inputSchema"]["properties"];
    props["model"] = json!({"enum":[MODEL]});
    for field in [
        "task",
        "read",
        "check_inputs",
        "create",
        "checks",
        "max_context_bytes",
    ] {
        props[field] = json!({});
    }
    check_tools(&tools).unwrap();
    assert!(check_tools(&tools[..2]).is_err());
    tools[1]["inputSchema"]["properties"] = json!({"request_id":{}});
    assert!(check_tools(&tools).is_err());
}
