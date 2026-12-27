//! Compile in a private directory. Tests run with no filesystem writes or network.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
pub type Files = BTreeMap<String, String>;
pub const MANIFEST: &str = "[package]\nname = \"swarm_port\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\npath = \"lib.rs\"\n";
const BUILD: &str = r#"(version 1)
(deny default)
(allow process-exec* process-fork sysctl-read file-read-metadata)
(allow process-info* (target same-sandbox))
(allow file-read* (literal "/") (subpath "/System") (subpath "/usr/bin") (subpath "/usr/lib") (subpath "/usr/libexec") (subpath "/Library/Developer/CommandLineTools") (literal "/dev/null") (literal "/dev/urandom") (literal "/dev/random") (subpath (param "TC")) (subpath (param "OUT")))
(allow file-write* (subpath (param "OUT")) (literal "/dev/null"))"#;
const TEST: &str = r#"(version 1)
(deny default)
(allow process-exec* (literal (param "BIN")))
(allow sysctl-read)
(allow file-read* (literal "/") (literal (param "BIN")) (subpath "/System") (subpath "/usr/lib") (literal "/dev/urandom") (literal "/dev/random"))"#;

pub fn write(dir: &Path, files: &Files) -> Result<()> {
    for (name, data) in files {
        fs::write(dir.join(name), data)?
    }
    Ok(())
}
fn bounded(cmd: &mut Command, dir: &Path, secs: u64) -> Result<String> {
    let log = dir.join("log");
    let file = File::create(&log)?;
    let mut child = cmd
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file)
        .process_group(0)
        .spawn()
        .context("sandbox-exec")?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                log.metadata()?.len() <= 2_000_000,
                "oversized sandbox output"
            );
            let text = String::from_utf8_lossy(&fs::read(&log)?).into_owned();
            ensure!(
                status.success(),
                "sandbox {status}: {}",
                text.chars().take(1800).collect::<String>()
            );
            return Ok(text);
        }
        if start.elapsed() > Duration::from_secs(secs) || log.metadata()?.len() > 2_000_000 {
            // SAFETY: the live child owns a separate process group.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            child.wait()?;
            bail!("sandbox time/output limit")
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}
// Keep expensive compiler processes bounded independently of model concurrency.
static GATE: (std::sync::Mutex<u8>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());
struct Permit;
impl Permit {
    fn acquire() -> Self {
        let mut active = GATE
            .1
            .wait_while(GATE.0.lock().unwrap(), |n| *n >= 4)
            .unwrap();
        *active += 1;
        Self
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        *GATE.0.lock().unwrap() -= 1;
        GATE.1.notify_one();
    }
}
pub fn verify(files: &Files, tests: &[String]) -> Result<()> {
    compile(files, Some(tests))
}
pub fn library(files: &Files) -> Result<()> {
    compile(files, None)
}
fn compile(files: &Files, tests: Option<&[String]>) -> Result<()> {
    let _permit = Permit::acquire();
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    write(&dir, files)?;
    let tc = Path::new(&env::var_os("HOME").context("HOME")?)
        .join(format!(
            ".rustup/toolchains/stable-{}-apple-darwin",
            env::consts::ARCH
        ))
        .canonicalize()?;
    let exe = dir.join("suite");
    let mut build = Command::new("/usr/bin/sandbox-exec");
    build
        .args([
            "-D",
            &format!("TC={}", tc.display()),
            "-D",
            &format!("OUT={}", dir.display()),
            "-p",
            BUILD,
        ])
        .arg(tc.join("bin/rustc"))
        .args([
            "--edition=2021",
            if tests.is_some() {
                "--test"
            } else {
                "--crate-type=lib"
            },
            "lib.rs",
            "-o",
            "suite",
            "-C",
            "linker=/Library/Developer/CommandLineTools/usr/bin/cc",
            "-L",
            "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/usr/lib",
        ]);
    bounded(&mut build, &dir, 60).context("rustc")?;
    let Some(tests) = tests else { return Ok(()) };
    let mut run = Command::new("/usr/bin/sandbox-exec");
    run.args(["-D", &format!("BIN={}", exe.display()), "-p", TEST])
        .arg(exe)
        .args(["--test-threads=1", "--include-ignored"]);
    let output = bounded(&mut run, &dir, 15).context("test suite")?;
    ensure!(
        output
            .lines()
            .any(|l| l.starts_with("test result: ok.") && l.contains(" 0 failed;")),
        "incomplete test run"
    );
    for id in tests {
        ensure!(
            output
                .lines()
                .any(|l| l.starts_with(&format!("test accept_{id}::")) && l.ends_with(" ... ok")),
            "no passing contract for {id}"
        );
    }
    Ok(())
}
pub fn preflight() -> Result<()> {
    verify(&Files::from([("lib.rs".into(),"mod accept_probe { #[test] fn works(){ assert!(std::fs::read(\"/etc/hosts\").is_err()); assert!(std::fs::write(\"denied\",b\"\").is_err()); } }".into())]),&["probe".into()])
}
#[test]
fn isolated_toolchain() {
    preflight().unwrap()
}
