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
static BUILD_GATE: crate::gate::Gate = crate::gate::Gate::new(4);
fn toolchain() -> Result<std::path::PathBuf> {
    Ok(Path::new(&env::var_os("HOME").context("HOME")?)
        .join(format!(
            ".rustup/toolchains/stable-{}-apple-darwin",
            host_arch()
        ))
        .canonicalize()?)
}
fn tool(dir: &Path, bin: &str) -> Result<Command> {
    let tc = toolchain()?;
    let mut cmd = sandbox();
    cmd.args([
        "-D",
        &format!("TC={}", tc.display()),
        "-D",
        &format!("OUT={}", dir.display()),
        "-p",
        BUILD,
    ])
    .arg(tc.join("bin").join(bin));
    Ok(cmd)
}
pub fn format_modules(modules: &mut Files) -> Result<Vec<String>> {
    let _permit = BUILD_GATE.acquire();
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    let mut cmd = tool(&dir, "rustfmt")?;
    cmd.args([
        "--edition",
        "2021",
        "--config-path",
        ".",
        "--config",
        "skip_children=true",
    ]);
    fs::write(dir.join("rustfmt.toml"), "")?;
    for (id, code) in modules.iter() {
        let name = format!("{id}.rs");
        fs::write(dir.join(&name), code)?;
        cmd.arg(name);
    }
    bounded(&mut cmd, &dir, 20).context("rustfmt")?;
    let mut changed = Vec::new();
    for (id, code) in modules {
        let after = fs::read_to_string(dir.join(format!("{id}.rs")))?;
        if *code != after {
            changed.push(id.clone());
            *code = after;
        }
    }
    Ok(changed)
}
// Format only local harness copies. The original tests and Sky inputs are immutable.
pub fn format_harness(suite: &mut Files) -> Result<usize> {
    let ids = suite
        .keys()
        .filter(|name| name.as_str() == "lib.rs" || name.starts_with("accept_"))
        .filter_map(|name| name.strip_suffix(".rs").map(str::to_owned))
        .collect::<Vec<_>>();
    let mut count = 0;
    for chunk in ids.chunks(128) {
        let mut files = chunk
            .iter()
            .map(|id| (id.clone(), suite[&format!("{id}.rs")].clone()))
            .collect();
        count += format_modules(&mut files)?.len();
        for (id, text) in files {
            suite.insert(format!("{id}.rs"), text);
        }
    }
    Ok(count)
}
pub fn lint(files: &Files) -> Result<Vec<String>> {
    Ok(polish(files, &mut Files::new())?.0)
}
pub fn polish(files: &Files, owned: &mut Files) -> Result<(Vec<String>, Vec<String>)> {
    inspect(files, owned, &mut Vec::new())
}
// Final style edits happen after all dependency cache lookups. Keep them only
// when a fresh compiler pass succeeds and removes the targeted warnings.
pub fn finalize(files: &mut Files) -> Result<(Vec<String>, Vec<String>)> {
    let mut diagnostics = Vec::new();
    let (before, _) = inspect(files, &mut Files::new(), &mut diagnostics)?;
    let (mut changed, fixes) = crate::repair::finish(files, &diagnostics);
    if !changed.is_empty() && format_modules(&mut changed).is_ok() {
        let mut candidate = files.clone();
        for (id, text) in changed {
            candidate.insert(format!("{id}.rs"), text);
        }
        if let Ok(after) = lint(&candidate)
            && after.len() < before.len()
        {
            *files = candidate;
            return Ok((after, fixes));
        }
    }
    Ok((before, vec![]))
}
fn inspect(
    files: &Files,
    owned: &mut Files,
    diagnostics: &mut Vec<serde_json::Value>,
) -> Result<(Vec<String>, Vec<String>)> {
    let _permit = BUILD_GATE.acquire();
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    write(&dir, files)?;
    let mut cmd = tool(&dir, "clippy-driver")?;
    cmd.args(["--sysroot"]).arg(toolchain()?).args([
        "--edition=2021",
        "--crate-type=lib",
        "--emit=metadata",
        "--error-format=json",
        "-Wclippy::all",
        "lib.rs",
    ]);
    let mut fixes = Vec::new();
    let text = match bounded(&mut cmd, &dir, 60).context("clippy") {
        Ok(value) => value,
        Err(first) => {
            let log = dir.join("log");
            if owned.is_empty() || log.metadata()?.len() > 2_000_000 {
                return Err(first);
            }
            fixes = crate::repair::lifetime(&fs::read_to_string(log)?, owned);
            if fixes.is_empty() {
                return Err(first);
            }
            for (id, source) in owned.iter() {
                fs::write(dir.join(format!("{id}.rs")), source)?;
            }
            bounded(&mut cmd, &dir, 60).context("recheck after lifetime repair")?
        }
    };
    let mut findings = Vec::new();
    let mut edits = Vec::new();
    for line in text.lines() {
        let diag: serde_json::Value = serde_json::from_str(line)?;
        if diag["level"] == "warning"
            && let Some(code) = diag["code"]["code"].as_str()
        {
            if owned.is_empty()
                && matches!(
                    code,
                    "clippy::type_complexity" | "clippy::unnecessary_map_or"
                )
            {
                diagnostics.push(diag.clone())
            }
            // Only independent, machine-applicable replacements in the owned module.
            // Avoid importing general compiler suggestions or changing other files.
            if code == "clippy::manual_is_multiple_of" {
                for child in diag["children"].as_array().into_iter().flatten() {
                    let Some([span]) = child["spans"].as_array().map(Vec::as_slice) else {
                        continue;
                    };
                    if span["suggestion_applicability"] != "MachineApplicable"
                        || !span["expansion"].is_null()
                    {
                        continue;
                    }
                    if let (Some(id), Some(start), Some(end), Some(text)) = (
                        span["file_name"]
                            .as_str()
                            .and_then(|s| s.strip_suffix(".rs")),
                        span["byte_start"].as_u64(),
                        span["byte_end"].as_u64(),
                        span["suggested_replacement"].as_str(),
                    ) && owned.contains_key(id)
                        && crate::repair::nonzero_divisor(text)
                    {
                        edits.push((
                            id.to_string(),
                            start as usize,
                            end as usize,
                            text.to_owned(),
                            code.to_owned(),
                        ));
                    }
                }
            }
            findings.push(format!(
                "{}:{} {code}",
                diag["spans"][0]["file_name"].as_str().unwrap_or("?"),
                diag["spans"][0]["line_start"]
            ));
        }
    }
    edits.sort_unstable();
    let mut previous = BTreeMap::new();
    for (id, start, end, text, code) in edits.into_iter().rev() {
        let src = owned.get_mut(&id).unwrap();
        if start < end
            && src.get(start..end).is_some()
            && end <= *previous.get(&id).unwrap_or(&src.len())
        {
            src.replace_range(start..end, &text);
            fixes.push(format!("{id}.rs {code}"));
            previous.insert(id, start);
        }
    }
    Ok((findings, fixes))
}
pub fn verify(files: &Files, tests: &[String]) -> Result<()> {
    compile(files, Some(tests))
}
pub fn library(files: &Files) -> Result<()> {
    compile(files, None)
}
fn compile(files: &Files, tests: Option<&[String]>) -> Result<()> {
    let _permit = BUILD_GATE.acquire();
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    write(&dir, files)?;
    let exe = dir.join("suite");
    let mut build = tool(&dir, "rustc")?;
    build.args([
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
    let mut run = sandbox();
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

/// Parse approved, bounded Python source as data. The helper is embedded at build
/// time; the project contributes neither imports nor executable script text.
pub(crate) fn python_leaves(input: &serde_json::Value) -> Result<Files> {
    let _permit = BUILD_GATE.acquire();
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    fs::write(dir.join("parse.py"), include_str!("leaf.py"))?;
    fs::write(dir.join("sources.json"), serde_json::to_vec(input)?)?;
    let mut cmd = sandbox();
    cmd.args([
        "-D",
        &format!("TC={}", dir.display()),
        "-D",
        &format!("OUT={}", dir.display()),
        "-p",
        BUILD,
        "/Library/Developer/CommandLineTools/usr/bin/python3",
        "-I",
        "-S",
        "-B",
        "parse.py",
    ]);
    let text = bounded(&mut cmd, &dir, 8)?;
    Ok(serde_json::from_str(&text)?)
}

// A translated Intel process on Apple silicon must use the native toolchain.
// Keep Rosetta and its translation service outside the build and test profiles.
fn host_arch() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    {
        static TRANSLATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *TRANSLATED.get_or_init(|| {
            Command::new("/usr/sbin/sysctl")
                .args(["-n", "sysctl.proc_translated"])
                .env_clear()
                .output()
                .is_ok_and(|r| r.status.success() && r.stdout == b"1\n")
        }) {
            return "aarch64";
        }
    }
    env::consts::ARCH
}

fn sandbox() -> Command {
    #[cfg(target_arch = "x86_64")]
    if host_arch() == "aarch64" {
        let mut cmd = Command::new("/usr/bin/arch");
        cmd.args(["-arm64", "/usr/bin/sandbox-exec"]);
        return cmd;
    }
    Command::new("/usr/bin/sandbox-exec")
}
