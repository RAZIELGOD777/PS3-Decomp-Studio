//! Recompile to .exe: the game's own PowerPC and SPU code translated to C (ps3recomp) and compiled into a Windows
//! program, without RPCS3. Every game needs a port with hand-made fixes, so this works only for the games below.
//! The port's own installer (setup/run.py) does the work and reports its progress; the Studio fetches and drives it.

use crate::jobs::{self, Cancel, Kind, Msg, Project};
use crate::{native, winexport};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

pub const MS_LICENCE: &str = "https://go.microsoft.com/fwlink/?LinkId=2086102";
/// starts PLAY.bat without a console window (built from assets/play.c)
const PLAY_EXE: &[u8] = include_bytes!("../assets/play.exe");

pub struct Port {
    ids: &'static [&'static str],
    folder: &'static str,
    pub page: &'static str,
    repo: &'static str,
    /// the version this Studio was tested with
    commit: &'static str,
    exe: &'static str,
}
const PORTS: &[Port] = &[Port {
    ids: &["BLUS30443", "BLES00932", "BCAS20071", "BCJS30022"],
    folder: "Demons-Souls",
    page: "https://github.com/timboat/demons-souls-recomp",
    repo: "timboat/demons-souls-recomp",
    commit: "b91bb06fc404ee218a3437d57757f687f19477ec",
    exe: "port/build_opt/DemonsSoulsRecomp.exe",
}];

pub fn port(p: &Project) -> Option<&'static Port> {
    PORTS.iter().find(|q| q.ids.contains(&p.id.as_str()))
}
/// no spaces or marks in the name: compilers and batch files are fussy, and Windows paths have to stay short
pub fn dir(p: &Project) -> Option<PathBuf> {
    port(p).map(|q| native::root().join("Recompiled").join(format!("{}-{}", q.folder, p.id)))
}
pub fn built(p: &Project) -> bool {
    port(p).zip(dir(p)).is_some_and(|(q, d)| d.join(q.exe).exists())
}
/// Microsoft's licence was accepted for this game's folder before
pub fn licence_known(p: &Project) -> bool {
    dir(p).is_some_and(|d| d.join("deps/.ms_licence_accepted").exists())
}

fn say(tx: &Sender<Msg>, s: impl Into<String>, k: Kind) {
    let _ = tx.send(Msg::Line(s.into(), k));
}
fn quiet(_: &str) -> Option<(Kind, Option<f32>)> {
    None
}

/// The newest GE-Proton in Steam's folder (Linux)
fn proton() -> Option<PathBuf> {
    let num = |p: &PathBuf| -> Vec<u32> {
        p.file_name().unwrap_or_default().to_string_lossy().split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).take(2).collect()
    };
    let all = std::fs::read_dir(jobs::home().join(".local/share/Steam/compatibilitytools.d")).ok()?.flatten().map(|e| e.path());
    all.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("GE-Proton")) && p.join("proton").exists()).max_by_key(num)
}

/// Starts the recompiled game: PLAY.bat on Windows, Proton (umu-launcher) on Linux
pub fn play(p: &Project) -> Result<(), String> {
    let d = dir(p).filter(|_| built(p)).ok_or("recompile the game first")?;
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/c", "PLAY.bat"]);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("linux/play.sh");
        if let Some(pr) = proton() {
            c.env("DS_RUNNER", "proton").env("PROTON", pr).env("SteamAppId", "0").env("SteamGameId", "0");
        } else if !["/usr/bin/umu-run", "/usr/local/bin/umu-run"].iter().any(|f| Path::new(f).exists()) && !d.join("deps/umu/umu/umu-run").exists() {
            return Err("this Windows program needs Proton here: install GE-Proton in Steam's compatibilitytools.d or umu-launcher, or copy the folder to a Windows PC".into());
        }
        c
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    jobs::hide(&mut c).env("DES_LAUNCHER", "1").current_dir(&d).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.spawn().map(|_| ()).map_err(|e| format!("couldn't start the game: {e}"))
}

/// The program is there (llvm-rc answers --version with an error, so its answer doesn't count)
fn has(cmd: &str) -> bool {
    jobs::hide(Command::new(cmd).arg("--version")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
}

/// The port's files at the tested version (the archive GitHub makes of that commit)
fn fetch(q: &Port, d: &Path, tx: &Sender<Msg>, cancel: &Cancel) -> Result<(), String> {
    if d.join("setup/run.py").exists() {
        return Ok(());
    }
    if d.exists() && std::fs::read_dir(d).is_ok_and(|mut r| r.next().is_some()) {
        return Err(format!("{} has other files in it: move them away first", d.display()));
    }
    say(tx, format!("Downloading the port: {} (MIT licence)", q.page), Kind::Info);
    let up = d.parent().unwrap();
    std::fs::create_dir_all(up).map_err(|e| e.to_string())?;
    let pack = up.join(format!("{}.tar.gz", q.folder));
    let part = up.join(format!("{}.part", q.folder));
    let mut c = Command::new("curl");
    c.args(["-sSfL", "-m", "900", "-A", "ps3-decomp-studio", "-o"]).arg(&pack).arg(format!("https://codeload.github.com/{}/tar.gz/{}", q.repo, q.commit));
    native::run(c, tx, cancel, &winexport::base().join("logs/port.log"), quiet)?;
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(|e| e.to_string())?;
    // Windows' own tar: Git's would take "C:" for another computer
    let mut c = Command::new(if cfg!(windows) { "C:\\Windows\\System32\\tar.exe" } else { "tar" });
    c.arg("-xzf").arg(&pack).arg("-C").arg(&part).args(["--strip-components", "1"]);
    native::run(c, tx, cancel, &winexport::base().join("logs/port.log"), quiet)?;
    if !part.join("setup/run.py").exists() {
        return Err("the port's download is incomplete: try again".into());
    }
    let _ = std::fs::remove_dir(d);
    std::fs::rename(&part, d).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&pack);
    Ok(())
}

/// Python to run the installer with, and a folder with git for PATH. Windows: portable ones inside the port's folder.
fn helpers(d: &Path, tx: &Sender<Msg>, cancel: &Cancel) -> Result<(PathBuf, Option<PathBuf>), String> {
    if !cfg!(windows) {
        for t in ["python3", "git", "clang-cl", "lld-link", "llvm-rc"] {
            if !has(t) {
                return Err(format!("{t} is needed: install python, git, clang, lld and llvm with your package manager"));
            }
        }
        return Ok(("python3".into(), None));
    }
    let log = winexport::base().join("logs/helpers.log");
    let get = |name: &str, to: &str| {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(d.join("setup/fetch.ps1")).args(["-Dep", name, "-DepsFile"]).arg(d.join("setup/deps.json")).arg("-Dest").arg(d.join(to));
        native::run(c, tx, cancel, &log, quiet)
    };
    let py = d.join("deps/python/tools/python.exe");
    if !py.exists() {
        say(tx, "Downloading a portable Python (15 MB, nothing is installed)", Kind::Info);
        get("python", "deps/python")?;
    }
    let git = d.join("deps/mingit/cmd");
    if !has("git") && !git.join("git.exe").exists() {
        say(tx, "Downloading a portable Git (40 MB, nothing is installed)", Kind::Info);
        get("mingit", "deps/mingit")?;
    }
    Ok((py, git.join("git.exe").exists().then_some(git)))
}

/// Recompiles the game to its own .exe. The user has accepted Microsoft's licence for the C runtime and Windows SDK.
pub fn recompile(p: &Project, tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let q = port(p).ok_or("there is no recompiled port of this game yet")?;
    let d = dir(p).unwrap();
    let boot = native::boot_file(p).ok_or("the game's EBOOT.BIN wasn't found next to the file that was added")?;
    let usr = boot.parent().unwrap();
    // the port's installer would fetch keys and decrypt by itself; the Studio only works from what RPCS3 decrypted
    jobs::find_ci(usr, "EBOOT.elf").ok_or("EBOOT.elf is missing next to EBOOT.BIN: decrypt it with RPCS3 first (Utilities > Decrypt PS3 Binaries)")?;
    let root = jobs::game_root(usr).ok_or("the game's folder (with PARAM.SFO and USRDIR) wasn't found")?;
    if !root.file_name().is_some_and(|n| n == "PS3_GAME") {
        return Err("the port needs the disc's folder, with PS3_GAME in it".into());
    }
    let disc = root.parent().unwrap();
    let _ = tx.send(Msg::Stage("Recompiling the game to an .exe".into()));
    say(tx, "The game's own code is translated to C and compiled. The first time takes 10 to 40 minutes and about 25 GB of space.", Kind::Info);
    fetch(q, &d, tx, cancel)?;
    let (py, git) = helpers(&d, tx, cancel)?;
    let mut c = Command::new(py);
    c.args(["-I", "-X", "utf8", "-u"]).arg(d.join("setup/run.py")).args(["install", "--update", "no", "--accept-microsoft-license", "--progress", "jsonl", "--image"]).arg(disc);
    c.current_dir(&d).env("DS_GUI", "1").env("DS_ACCEPT_MS_LICENSE", "1");
    if let Some(g) = git {
        let old = std::env::var_os("PATH").unwrap_or_default();
        c.env("PATH", std::env::join_paths(std::iter::once(g).chain(std::env::split_paths(&old))).map_err(|e| e.to_string())?);
    }
    let failed: Arc<Mutex<Option<String>>> = Arc::default();
    let f2 = failed.clone();
    let tx2 = tx.clone();
    let steps: Mutex<(Vec<(String, String, f32)>, HashMap<String, f32>)> = Mutex::default();
    let r = native::run(c, tx, cancel, &d.join("logs/studio.log"), move |l| {
        let v: serde_json::Value = serde_json::from_str(l.strip_prefix("@@DS ")?).ok()?;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let mut st = steps.lock().unwrap();
        match v["ev"].as_str()? {
            "plan" => {
                st.0 = v["steps"].as_array()?.iter().map(|x| (x["id"].as_str().unwrap_or("").into(), x["title"].as_str().unwrap_or("").into(), x["weight"].as_f64().unwrap_or(1.0) as f32)).collect();
            }
            "step" => match s("state").as_str() {
                "start" => {
                    if let Some(t) = st.0.iter().find(|x| x.0 == s("id")) {
                        say(&tx2, t.1.clone(), Kind::Info);
                        let _ = tx2.send(Msg::Stage(t.1.clone()));
                    }
                }
                "done" | "skip" => {
                    st.1.insert(s("id"), 1.0);
                }
                _ => {}
            },
            "progress" => {
                st.1.insert(s("id"), (v["done"].as_f64()? / v["total"].as_f64()?.max(1.0)) as f32);
            }
            "error" => {
                let t = [s("text"), s("hint")].join(" ").trim().to_string();
                f2.lock().unwrap().get_or_insert(t);
            }
            _ => {}
        }
        let all: f32 = st.0.iter().map(|x| x.2).sum();
        if all > 0.0 {
            let now: f32 = st.0.iter().map(|x| x.2 * st.1.get(&x.0).copied().unwrap_or(0.0)).sum();
            let _ = tx2.send(Msg::Progress(0.02 + 0.97 * (now / all).min(1.0)));
        }
        None
    });
    if cancel.stop.load(Ordering::SeqCst) {
        return Err("stopped (finished steps are kept)".into());
    }
    if let Some(e) = failed.lock().unwrap().take() {
        return Err(e);
    }
    r?;
    if !built(p) {
        return Err(format!("the build ended without {} (see logs/studio.log in {})", q.exe, d.display()));
    }
    let exe = d.join(format!("{}.exe", winexport::win_name(p)));
    winexport::with_icon(PLAY_EXE, p, &exe, tx)?;
    say(tx, format!("Recompiled: {}", exe.display()), Kind::Ok);
    say(tx, "To play on another Windows PC copy the whole folder; deps and .venv can be left out.", Kind::Info);
    Ok(p.dir.clone())
}
