//! Export AppImage: the game as one file for Linux PCs. Inside are RPCS3's official Linux build, the PS3 system
//! software and, if wanted, the game files. The Studio's own runtime isn't used: it is compiled for this PC's processor.

use crate::jobs::{self, Cancel, Kind, Msg, Project};
use crate::{native, winexport};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;

/// The AppImage project's file start (it mounts the image) and its packing tool, both fixed versions
const START: (&str, &str) = ("https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64", "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d");
const TOOL: (&str, &str) = ("https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage", "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0");
const RUN: &str = include_str!("../assets/appimage-run.sh");

fn say(tx: &Sender<Msg>, s: impl Into<String>, k: Kind) {
    let _ = tx.send(Msg::Line(s.into(), k));
}

pub fn file(p: &Project) -> PathBuf {
    let id = if p.id.is_empty() { String::new() } else { format!(" ({})", p.id) };
    native::root().join("Linux").join(format!("{}{id}.AppImage", winexport::win_name(p)))
}

fn base() -> PathBuf {
    jobs::home().join(".cache/ps3native/linux")
}

fn executable(f: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    let _ = f;
    Ok(())
}

/// Downloads a file and keeps it only if its checksum is right
fn fetch(url: &str, sum: &str, to: &Path, tx: &Sender<Msg>, cancel: &Cancel) -> Result<(), String> {
    if to.exists() {
        return Ok(());
    }
    let part = to.with_extension("part");
    let mut c = Command::new("curl");
    c.args(["-sSfL", "-m", "1200", "-A", "ps3-decomp-studio", "-o"]).arg(&part).arg(url);
    native::run(c, tx, cancel, &base().join("logs/download.log"), |_| None)?;
    if winexport::sha256(&part)? != sum.to_lowercase() {
        let _ = std::fs::remove_file(&part);
        return Err(format!("the download doesn't match its published checksum: {url}"));
    }
    executable(&part)?;
    std::fs::rename(&part, to).map_err(|e| e.to_string())
}

/// Lets an AppImage unpack itself into `to` (works without FUSE)
fn unpack(app: &Path, to: &Path, tx: &Sender<Msg>, cancel: &Cancel) -> Result<(), String> {
    let work = to.with_extension("unpack");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let mut c = Command::new(app);
    c.arg("--appimage-extract").current_dir(&work);
    native::run(c, tx, cancel, &base().join("logs/unpack.log"), |_| None)?;
    // squashfs-root is the folder itself, or a link to it
    let got = std::fs::canonicalize(work.join("squashfs-root")).map_err(|e| format!("{} didn't unpack: {e}", app.display()))?;
    std::fs::rename(&got, to).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}

/// RPCS3's Linux build, downloaded once and unpacked
fn linux_runtime(tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let dir = base().join("rpcs3");
    if dir.join("AppRun").exists() {
        return Ok(dir);
    }
    say(tx, "Downloading RPCS3's official Linux build (once, about 85 MB)", Kind::Info);
    let assets = winexport::release("RPCS3/rpcs3-binaries-linux", "_linux64.AppImage")?;
    let a = assets.iter().find(|a| a["name"].as_str().is_some_and(|n| n.ends_with("_linux64.AppImage"))).ok_or("RPCS3's release has no Linux build")?;
    let url = a["browser_download_url"].as_str().filter(|u| u.starts_with("https://github.com/RPCS3/")).ok_or("RPCS3's release has no download address")?;
    let sum = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).ok_or("RPCS3's release has no checksum")?;
    let app = base().join("rpcs3.AppImage");
    let _ = std::fs::remove_file(&app); // left over from a stopped export: maybe another version
    fetch(url, sum, &app, tx, cancel)?;
    unpack(&app, &dir, tx, cancel)?;
    let _ = std::fs::remove_file(&app);
    Ok(dir)
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Makes ~/Games/PS3 Native/Linux/<game>.AppImage. with_game: the game files go in too.
pub fn export(p: &Project, with_game: bool, tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let io = |e: std::io::Error| e.to_string();
    let boot = native::boot_file(p).ok_or("the game's EBOOT.BIN wasn't found next to the file that was added")?;
    let out = file(p);
    let _ = tx.send(Msg::Stage("Exporting an AppImage".into()));
    std::fs::create_dir_all(base()).map_err(io)?;
    std::fs::create_dir_all(out.parent().unwrap()).map_err(io)?;
    let rt = linux_runtime(tx, cancel)?;
    let (start, tool) = (base().join("start-20251108"), base().join("appimagetool-1.9.1"));
    fetch(START.0, START.1, &start, tx, cancel)?;
    if !tool.join("usr/bin/mksquashfs").exists() {
        let app = base().join("appimagetool-1.9.1.AppImage");
        fetch(TOOL.0, TOOL.1, &app, tx, cancel)?;
        let _ = std::fs::remove_dir_all(&tool);
        unpack(&app, &tool, tx, cancel)?;
        let _ = std::fs::remove_file(&app);
    }
    let _ = tx.send(Msg::Progress(0.1));

    // everything small goes into a folder first; the big parts are packed from where they are
    let stage = base().join("stage");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(io)?;
    std::fs::write(stage.join("AppRun"), RUN).map_err(io)?;
    executable(&stage.join("AppRun"))?;
    winexport::square(&p.dir.join("icon.png"), 256)
        .and_then(|png| std::fs::write(stage.join("game.png"), &png).and_then(|_| std::fs::write(stage.join(".DirIcon"), &png)).map_err(io))
        .unwrap_or_else(|e| say(tx, format!("The AppImage gets no icon of its own ({e})"), Kind::Warn));
    let title = p.title.split_whitespace().collect::<Vec<_>>().join(" ");
    std::fs::write(stage.join("game.desktop"), format!("[Desktop Entry]\nType=Application\nName={title}\nExec=AppRun\nIcon=game\nTerminal=false\nCategories=Game;\n")).map_err(io)?;
    std::fs::write(stage.join("config.yml"), native::first_settings(p)).map_err(io)?;
    std::fs::write(stage.join("README.txt"), format!(
        "{title}: exported for Linux by the PS3 Decomp Studio.\n\nThis AppImage starts the original game program in RPCS3 (https://rpcs3.net, GPL-2.0, source: https://github.com/RPCS3/rpcs3).\nIt is not built from the decompiled C code. For your own use: the game and the PS3 system software belong to their makers.\n"
    )).map_err(io)?;

    let mut parts = vec![rt.clone()];
    if native::firmware_ready() {
        parts.push(std::fs::canonicalize(native::firmware_dir()).map_err(io)?);
    } else {
        say(tx, format!("The PS3 system software isn't installed in the Studio, so it isn't in the AppImage. Start the AppImage once with --installfw PS3UPDAT.PUP ({})", native::FIRMWARE_PAGE), Kind::Warn);
    }
    let mut inside = String::new();
    if with_game {
        let root = boot.parent().and_then(jobs::game_root).ok_or("the game's folder (with PARAM.SFO and USRDIR) wasn't found")?;
        inside = Path::new(root.file_name().ok_or("the game's folder has no name")?).join(boot.strip_prefix(&root).map_err(|e| e.to_string())?).to_string_lossy().into_owned();
        if root.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("PS3_GAME")) {
            // a disc: the marker beside PS3_GAME belongs to it
            parts.push(root.parent().and_then(|d| jobs::find_ci(d, "PS3_DISC.SFB")).ok_or("PS3_DISC.SFB is missing next to PS3_GAME: the game can't start without it")?);
        }
        parts.push(root);
    }
    let key = jobs::safe_name(if p.id.is_empty() { &title } else { &p.id });
    std::fs::write(stage.join("game.conf"), format!("TITLE={}\nKEY={}\nBOOT={}\n", sh_quote(&title), sh_quote(&key), sh_quote(&inside))).map_err(io)?;

    let size: u64 = parts.iter().map(|d| if d.is_dir() { winexport::total(d) } else { 0 }).sum();
    if let Ok(free) = fs4::available_space(out.parent().unwrap()) {
        if free < size + (1 << 30) {
            return Err(format!("not enough space: up to {:.1} GB are needed, {:.1} GB are free", (size + (1 << 30)) as f64 / 1e9, free as f64 / 1e9));
        }
    }
    say(tx, format!("Packing {:.1} GB into one file{}", size as f64 / 1e9, if with_game { " (the game files are only read)" } else { "" }), Kind::Info);
    let part = out.with_extension("part");
    let _ = std::fs::remove_file(&part);
    let head = std::fs::read(&start).map_err(io)?;
    let mut c = Command::new(tool.join("usr/bin/mksquashfs"));
    for e in std::fs::read_dir(&stage).map_err(io)?.flatten() {
        c.arg(e.path());
    }
    c.args(&parts).arg(&part).args(["-offset", &head.len().to_string(), "-comp", "zstd", "-Xcompression-level", "9", "-b", "256K", "-all-root", "-noappend", "-no-xattrs", "-percentage"]);
    let r = native::run(c, tx, cancel, &base().join("logs/pack.log"), |l| {
        l.trim().parse::<f32>().ok().map(|v| (Kind::Info, Some(0.12 + 0.86 * v / 100.0)))
    });
    let r = r.and_then(|_| {
        use std::io::Write;
        std::fs::OpenOptions::new().write(true).open(&part).and_then(|mut f| f.write_all(&head)).map_err(io)?;
        executable(&part)?;
        std::fs::rename(&part, &out).map_err(io)
    });
    let _ = std::fs::remove_dir_all(&stage);
    if r.is_err() || cancel.stop.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&part);
    }
    r?;
    say(tx, format!("Exported: {} ({:.1} GB)", out.display(), out.metadata().map(|m| m.len()).unwrap_or(0) as f64 / 1e9), Kind::Ok);
    Ok(p.dir.clone())
}
