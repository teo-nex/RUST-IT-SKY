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

pub const MODEL: &str = "codex/gpt-6.1-terra";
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
    Ok((
        base,
        pin["version"].as_str().context("Sky version")?.to_owned(),
    ))
}
impl Session {
    pub fn open() -> Result<Self> {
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
            r["serverInfo"]["version"] == s.version,
            "Sky version changed"
        );
        writeln!(
            s.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )?;
        let r = s.rpc("tools/list", json!({}))?;
        let tools = r["tools"].as_array().context("Sky tools")?;
        ensure!(
            tools.iter().any(|t| t["name"] == "sky_delegate"
                && t["inputSchema"]["properties"]["model"]["enum"] == json!([MODEL])),
            "Terra grant unavailable"
        );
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
