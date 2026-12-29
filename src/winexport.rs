//! Export .exe: a folder for Windows with the game's own program, <game>.exe. It starts the game in RPCS3's
//! official Windows build, which lies in runtime/ with its own settings, so an installed RPCS3 is never touched.

use crate::jobs::{self, Cancel, Kind, Msg, Project};
use crate::native;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;

/// built from assets/launcher.c; each game's icon and name are put in when it is exported
const LAUNCHER_EXE: &[u8] = include_bytes!("../assets/launcher.exe");

fn say(tx: &Sender<Msg>, s: impl Into<String>, k: Kind) {
    let _ = tx.send(Msg::Line(s.into(), k));
}

/// a name Windows accepts
pub fn win_name(p: &Project) -> String {
    let n: String = p.title.chars().map(|c| if c.is_alphanumeric() || " -'!&().".contains(c) { c } else { ' ' }).collect();
    let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = n.trim_matches(['.', ' ']).to_string();
    if n.is_empty() { "PS3 game".into() } else { n }
}

pub fn export_dir(p: &Project) -> PathBuf {
    native::root().join("Windows").join(if p.id.is_empty() { win_name(p) } else { format!("{} ({})", win_name(p), p.id) })
}
pub fn exported(p: &Project) -> bool {
    export_dir(p).join(format!("{}.exe", win_name(p))).exists()
}

/// downloads: RPCS3's Windows build, and on Windows the PS3 system software
pub fn base() -> PathBuf {
    jobs::home().join(".cache/ps3native/windows")
}
/// Starts the exported game (on Windows)
pub fn play(p: &Project, windowed: bool) -> Result<(), String> {
    let dir = export_dir(p);
    let mut c = Command::new(dir.join(format!("{}.exe", win_name(p))));
    if windowed {
        c.arg("--window");
    }
    c.current_dir(&dir).spawn().map(|_| ()).map_err(|e| format!("couldn't start the game: {e}"))
}

fn sh(c: &mut Command, what: &str) -> Result<String, String> {
    let o = jobs::hide(c).stdin(Stdio::null()).output().map_err(|e| format!("{what}: can't start {:?}: {e}", c.get_program()))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(format!("{what} failed: {}", String::from_utf8_lossy(&o.stderr).trim()))
    }
}

/// The files of a GitHub project's newest release that has one ending in `end`. The newest release has none
/// for the first minutes, while its files are still being uploaded.
pub fn release(repo: &str, end: &str) -> Result<Vec<serde_json::Value>, String> {
    let ask = |what: &str| -> Result<serde_json::Value, String> {
        let url = format!("https://api.github.com/repos/{repo}/releases{what}");
        serde_json::from_str(&sh(Command::new("curl").args(["-sSfL", "-m", "60", "-A", "ps3-decomp-studio", &url]), "Looking up RPCS3's newest build")?).map_err(|e| e.to_string())
    };
    let files = |r: &serde_json::Value| -> Option<Vec<serde_json::Value>> {
        r["assets"].as_array().filter(|a| a.iter().any(|f| f["name"].as_str().is_some_and(|n| n.ends_with(end)))).cloned()
    };
    if let Some(f) = files(&ask("/latest")?) {
        return Ok(f);
    }
    let mut all = ask("?per_page=100")?.as_array().cloned().unwrap_or_default();
    all.sort_by_key(|r| std::cmp::Reverse(r["published_at"].as_str().unwrap_or("").to_string()));
    all.iter().find_map(files).ok_or(format!("{repo} has no build to download"))
}

/// RPCS3's Windows build, downloaded once and checked against its published sha256
pub fn windows_runtime(tx: &Sender<Msg>) -> Result<PathBuf, String> {
    let base = base();
    let dir = base.join("rpcs3");
    if dir.join("rpcs3.exe").exists() {
        return Ok(dir);
    }
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    say(tx, "Downloading RPCS3's official Windows build (once, about 40 MB)", Kind::Info);
    let assets = release("RPCS3/rpcs3-binaries-win", ".7z")?;
    let url = |end: &str| {
        assets.iter().filter_map(|a| a["browser_download_url"].as_str())
            .find(|u| u.starts_with("https://github.com/RPCS3/") && u.ends_with(end)).map(str::to_string)
    };
    let pack = url("_win64_msvc.7z").or_else(|| url("_win64.7z")).ok_or("RPCS3's release has no Windows build")?;
    let sum = url(&format!("{}.sha256", pack.rsplit('/').next().unwrap())).ok_or("RPCS3's release has no checksum")?;
    let file = base.join("rpcs3.7z");
    sh(Command::new("curl").args(["-sSfL", "-m", "1200", "-A", "ps3-decomp-studio", "-o"]).arg(&file).arg(&pack), "Downloading RPCS3 for Windows")?;
    let want = sh(Command::new("curl").args(["-sSfL", "-m", "60", "-A", "ps3-decomp-studio", &sum]), "Downloading its checksum")?;
    let have = sha256(&file)?;
    let first = |s: &str| s.split_whitespace().next().unwrap_or("").to_lowercase();
    if first(&want).len() != 64 || first(&want) != first(&have) {
        let _ = std::fs::remove_file(&file);
        return Err("the RPCS3 download doesn't match its checksum: try again".into());
    }
    // unpack beside, then rename: a half unpacked folder never counts as ready
    let part = base.join("rpcs3.part");
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(|e| e.to_string())?;
    sevenz_rust2::decompress_file(&file, &part).map_err(|e| format!("Unpacking RPCS3 failed: {e}"))?;
    if !part.join("rpcs3.exe").exists() {
        return Err("the RPCS3 download has no rpcs3.exe".into());
    }
    std::fs::rename(&part, &dir).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&file);
    Ok(dir)
}

pub fn sha256(f: &Path) -> Result<String, String> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(f).map_err(|e| e.to_string())?, &mut h).map_err(|e| e.to_string())?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// On Windows: the PS3 system software (PS3UPDAT.PUP) for the exported games, unpacked by RPCS3 itself
pub fn install_firmware(pup: &Path, tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let _ = tx.send(Msg::Stage("Installing the PS3 system software".into()));
    let rt = windows_runtime(tx)?;
    say(tx, format!("Installing {}", pup.display()), Kind::Info);
    let own = rt.join("portable"); // this copy's own settings folder: an installed RPCS3 is never touched
    std::fs::create_dir_all(&own).map_err(|e| e.to_string())?;
    let mut c = Command::new(rt.join("rpcs3.exe"));
    c.arg("--headless").arg("--installfw").arg(pup);
    let r = native::run(c, tx, cancel, &base().join("logs/firmware.log"), |_| None);
    let got = own.join("dev_flash");
    if got.join("sys/external/liblv2.sprx").exists() {
        let to = native::firmware_dir();
        let _ = std::fs::remove_dir_all(&to);
        std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::rename(&got, &to).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir_all(&own); // exports start with a clean settings folder
    if native::firmware_ready() {
        say(tx, "The PS3 system software is installed", Kind::Ok);
        return Ok(native::firmware_dir());
    }
    r?;
    Err("the system software didn't install: make sure the file is PS3UPDAT.PUP from PlayStation's site, and that Microsoft's Visual C++ Redistributable (x64) is installed".into())
}

pub fn total(d: &Path) -> u64 {
    std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| {
        let p = e.path();
        if p.is_dir() { total(&p) } else { p.metadata().map(|m| m.len()).unwrap_or(0) }
    }).sum()
}

/// copies a folder; files that are already there with the same size are kept. Links are followed.
fn copy_tree(from: &Path, to: &Path, cancel: &Cancel, done: &mut u64, step: &mut dyn FnMut(u64)) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        if cancel.stop.load(Ordering::SeqCst) {
            return Err("stopped".into());
        }
        let (a, b) = (e.path(), to.join(e.file_name()));
        if a.is_dir() {
            copy_tree(&a, &b, cancel, done, step)?;
        } else {
            let n = a.metadata().map_err(|e| format!("{}: {e}", a.display()))?.len();
            if b.metadata().map(|m| m.len()).ok() != Some(n) {
                std::fs::copy(&a, &b).map_err(|e| format!("{}: {e}", b.display()))?;
            }
            *done += n;
            step(*done);
        }
    }
    Ok(())
}

/// the game's picture as a square PNG
pub fn square(png: &Path, side: u32) -> Result<Vec<u8>, String> {
    let im = image::open(png).map_err(|e| e.to_string())?.to_rgba8();
    let s = im.width().max(im.height()).max(1);
    let mut sq = image::RgbaImage::new(s, s);
    image::imageops::overlay(&mut sq, &im, ((s - im.width()) / 2) as i64, ((s - im.height()) / 2) as i64);
    let mut data = std::io::Cursor::new(vec![]);
    image::imageops::resize(&sq, side, side, image::imageops::FilterType::Lanczos3).write_to(&mut data, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(data.into_inner())
}

/// the game's picture as a Windows icon (a square PNG inside an .ico)
fn icon(png: &Path) -> Result<Vec<u8>, String> {
    let im = image::open(png).map_err(|e| e.to_string())?.to_rgba8();
    let side = im.width().max(im.height()).max(1);
    let mut sq = image::RgbaImage::new(side, side);
    image::imageops::overlay(&mut sq, &im, ((side - im.width()) / 2) as i64, ((side - im.height()) / 2) as i64);
    let mut head = vec![0u8, 0, 1, 0, 3, 0];
    let mut body: Vec<u8> = vec![];
    for s in [256u32, 48, 32] {
        let small = image::imageops::resize(&sq, s, s, image::imageops::FilterType::Lanczos3);
        let mut data = std::io::Cursor::new(vec![]);
        small.write_to(&mut data, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        let data = data.into_inner();
        head.extend([(s % 256) as u8, (s % 256) as u8, 0, 0, 1, 0, 32, 0]);
        head.extend((data.len() as u32).to_le_bytes());
        head.extend((6 + 16 * 3 + body.len() as u32).to_le_bytes());
        body.extend(data);
    }
    head.extend(body);
    Ok(head)
}

/// Writes a ready-made program as `exe`, with the game's icon put in
pub fn with_icon(program: &[u8], p: &Project, exe: &Path, tx: &Sender<Msg>) -> Result<(), String> {
    let made = (|| {
        let mut im = editpe::Image::parse(program).map_err(|e| e.to_string())?;
        let mut res = im.resource_directory().cloned().unwrap_or_default();
        res.set_main_icon(icon(&p.dir.join("icon.png"))?).map_err(|e| e.to_string())?;
        im.set_resource_directory(res).map_err(|e| e.to_string())?;
        Ok::<_, String>(im.data().to_vec())
    })();
    let data = made.unwrap_or_else(|e| {
        say(tx, format!("The .exe gets no icon of its own ({e})"), Kind::Warn);
        program.to_vec()
    });
    std::fs::write(exe, data).map_err(|e| format!("{}: {e} (is the game still running?)", exe.display()))
}

/// Makes ~/Games/PS3 Native/Windows/<game>. with_game: the game files are copied in, so the folder is complete.
pub fn export(p: &Project, with_game: bool, tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let boot = native::boot_file(p).ok_or("the game's EBOOT.BIN wasn't found next to the file that was added")?;
    let dir = export_dir(p);
    let exe = dir.join(format!("{}.exe", win_name(p)));
    let _ = tx.send(Msg::Stage("Exporting for Windows".into()));
    let rt = windows_runtime(tx)?;
    let _ = tx.send(Msg::Progress(0.1));
    if cancel.stop.load(Ordering::SeqCst) {
        return Err("stopped".into());
    }
    say(tx, "Putting the Windows runtime in place", Kind::Info);
    let out_rt = dir.join("runtime");
    copy_tree(&rt, &out_rt, cancel, &mut 0, &mut |_| {})?;
    // a "portable" folder keeps settings, saves and compiled code inside the export
    let own = out_rt.join("portable");
    std::fs::create_dir_all(own.join("config")).map_err(|e| e.to_string())?;
    let cfg = own.join("config/config.yml");
    if !cfg.exists() {
        std::fs::write(&cfg, native::first_settings(p)).map_err(|e| e.to_string())?;
    }
    native::no_welcome(&own);
    let fw = native::firmware_ready();
    if fw {
        copy_tree(&native::firmware_dir(), &own.join("dev_flash"), cancel, &mut 0, &mut |_| {})?;
    } else {
        say(tx, format!("The PS3 system software isn't installed in the Studio, so it isn't in the export: on Windows open runtime\\rpcs3.exe once and use File > Install Firmware ({})", native::FIRMWARE_PAGE), Kind::Warn);
    }
    let _ = tx.send(Msg::Progress(0.2));
    if with_game {
        let root = boot.parent().and_then(jobs::game_root).ok_or("the game's folder (with PARAM.SFO and USRDIR) wasn't found")?;
        let size = total(&root);
        // a disc keeps its PS3_GAME folder and the marker beside it (PS3_DISC.SFB); an installed game has neither
        let disc = root.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("PS3_GAME"));
        let to = if disc { dir.join("game/PS3_GAME") } else { dir.join("game") };
        let missing = size.saturating_sub(total(&to));
        if let Ok(free) = fs4::available_space(&dir) {
            if free < missing + (1 << 30) {
                return Err(format!("not enough space: the game needs {:.1} GB more, {:.1} GB are free", missing as f64 / 1e9, free as f64 / 1e9));
            }
        }
        say(tx, format!("Copying the game files ({:.1} GB)", size as f64 / 1e9), Kind::Info);
        if disc {
            let marker = root.parent().and_then(|d| jobs::find_ci(d, "PS3_DISC.SFB")).ok_or("PS3_DISC.SFB is missing next to PS3_GAME: the game can't start without it")?;
            std::fs::create_dir_all(dir.join("game")).map_err(|e| e.to_string())?;
            std::fs::copy(&marker, dir.join("game/PS3_DISC.SFB")).map_err(|e| e.to_string())?;
        }
        let tx2 = tx.clone();
        let mut last = 0u64;
        copy_tree(&root, &to, cancel, &mut 0, &mut |d| {
            if d - last > size / 200 {
                last = d;
                let _ = tx2.send(Msg::Progress(0.2 + 0.75 * d as f32 / size.max(1) as f32));
            }
        })?;
    }
    let complete = ["game/PS3_GAME/USRDIR/EBOOT.BIN", "game/USRDIR/EBOOT.BIN"].iter().any(|f| dir.join(f).exists());
    std::fs::write(dir.join("game.ini"), format!("title={}\r\nid={}\r\n", p.title, p.id)).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("README.txt"), format!(
        "{t}: exported for Windows by the PS3 Decomp Studio.\r\n\r\nStart \"{n}.exe\". Keep it together with the runtime folder. \"{n}.exe\" --window opens the game in a window.\r\n{g}\r\nThe first start takes longer: the game's PowerPC code is compiled for this PC and kept.\r\nNeeded: Windows 10 or 11 (64-bit), a graphics card with Vulkan, and Microsoft's Visual C++ Redistributable (x64).\r\n\r\nThe .exe starts the original game program in RPCS3 (https://rpcs3.net, GPL-2.0, source: https://github.com/RPCS3/rpcs3).\r\nIt is not built from the decompiled C code. For your own use: the game and the PS3 system software belong to their makers.\r\n",
        t = p.title, n = win_name(p),
        g = if complete { "The game files are in the game folder.\r\n" } else { "At the first start it asks for your game folder (the one with PS3_GAME) and remembers it. Or put everything from the disc folder (PS3_GAME and PS3_DISC.SFB) into a folder named game, next to the .exe.\r\n" }
    )).map_err(|e| e.to_string())?;
    with_icon(LAUNCHER_EXE, p, &exe, tx)?;
    say(tx, format!("Exported: {}", exe.display()), Kind::Ok);
    Ok(p.dir.clone())
}
