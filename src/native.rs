//! Native games: a PS3 game packed as its own app in ~/Games/PS3 Native/<game>, run by a
//! runtime built from RPCS3's source. The game's PowerPC code is compiled to x86-64 machine
//! code once, when the game is built (RPCS3's LLVM recompiler, ahead of time), so Play starts
//! straight into the game. Graphics (RSX) and the SPU programs still go through RPCS3.

use crate::jobs::{self, Cancel, Kind, Msg, Project};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;

/// The RPCS3 version the runtime is built from, and the Studio's small patch on top (--precompile)
const RPCS3_REPO: &str = "https://github.com/RPCS3/rpcs3.git";
const RPCS3_COMMIT: &str = "ee50b804ac62483b452daa1e6df80ffed1e72c99";
const PATCH: &str = include_str!("../assets/ps3native.patch");
const VULKAN_HEADERS: &str = "https://github.com/KhronosGroup/Vulkan-Headers.git";
pub const FIRMWARE_PAGE: &str = "https://www.playstation.com/en-us/support/hardware/ps3/system-software/";

pub fn root() -> PathBuf {
    std::env::var_os("PS3DS_NATIVE").map(PathBuf::from).unwrap_or_else(|| jobs::home().join("Games/PS3 Native"))
}
fn runtime() -> PathBuf {
    root().join(".runtime")
}
pub fn runtime_bin() -> PathBuf {
    runtime().join("bin/rpcs3")
}
/// Where the runtime's shared firmware lives (its own config folder)
pub fn runtime_home() -> PathBuf {
    runtime().join("home")
}
fn build_dir() -> PathBuf {
    jobs::home().join(".cache/ps3native")
}
pub fn runtime_ready() -> bool {
    runtime_bin().exists()
}
/// The installed PS3 system software: the native runtime's, or on Windows the export's own copy
pub fn firmware_dir() -> PathBuf {
    if supported() { runtime_home().join("rpcs3/dev_flash") } else { crate::winexport::base().join("firmware/dev_flash") }
}
pub fn firmware_ready() -> bool {
    firmware_dir().join("sys/external/liblv2.sprx").exists()
}
pub fn supported() -> bool {
    cfg!(target_os = "linux")
}

/// The game's folder in ~/Games/PS3 Native
pub fn game_dir(p: &Project) -> PathBuf {
    let name: String = p.title.chars().map(|c| if c.is_alphanumeric() || " -'!&".contains(c) { c } else { '_' }).collect();
    root().join(format!("{} ({})", name.trim(), if p.id.is_empty() { "PS3" } else { &p.id }))
}
pub fn game_built(p: &Project) -> bool {
    game_dir(p).join("native.json").exists()
}

/// A game added from a drive that is now mounted somewhere else: the same path below another drive's folder
fn relocate(src: &Path) -> PathBuf {
    if src.exists() {
        return src.to_path_buf();
    }
    let parts: Vec<_> = src.components().collect();
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    for m in mounts.lines().filter_map(|l| l.split(' ').nth(1)).map(|m| m.replace("\\040", " ")).filter(|m| ["/mnt/", "/media/", "/run/media/"].iter().any(|d| m.starts_with(d))) {
        // at least two folders have to agree besides the file, so nothing else is taken for the game
        for i in 1..parts.len().saturating_sub(3) {
            let t = Path::new(&m).join(parts[i..].iter().collect::<PathBuf>().strip_prefix("/").unwrap_or(&parts[i..].iter().collect::<PathBuf>()));
            if t.exists() {
                return t;
            }
        }
    }
    src.to_path_buf()
}

/// The EBOOT.BIN RPCS3 boots: the original one next to the EBOOT.elf that was decompiled
pub fn boot_file(p: &Project) -> Option<PathBuf> {
    let src = relocate(Path::new(&p.source));
    let dir = src.parent()?;
    let bin = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|f| f.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("EBOOT.BIN")));
    bin.or_else(|| src.exists().then_some(src))
}

fn say(tx: &Sender<Msg>, s: impl Into<String>, k: Kind) {
    let _ = tx.send(Msg::Line(s.into(), k));
}

/// Run a command, sending its output lines through `filter`; Stop ends it
pub fn run(mut cmd: Command, tx: &Sender<Msg>, cancel: &Cancel, log: &Path, filter: impl Fn(&str) -> Option<(Kind, Option<f32>)>) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    jobs::hide(&mut cmd);
    let _ = std::fs::create_dir_all(log.parent().unwrap());
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).spawn().map_err(|e| format!("can't start {:?}: {e}", cmd.get_program()))?;
    cancel.pid.store(child.id(), Ordering::SeqCst);
    let (otx, orx) = std::sync::mpsc::channel::<String>();
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let o2 = otx.clone();
    let t1 = std::thread::spawn(move || BufReader::new(out).lines().map_while(Result::ok).for_each(|l| { let _ = o2.send(l); }));
    let t2 = std::thread::spawn(move || BufReader::new(err).lines().map_while(Result::ok).for_each(|l| { let _ = otx.send(l); }));
    let mut f = std::fs::File::create(log).map_err(|e| e.to_string())?;
    let mut tail: Vec<String> = vec![];
    for l in orx {
        use std::io::Write;
        let _ = writeln!(f, "{l}");
        if let Some((k, p)) = filter(&l) {
            match p {
                Some(p) => {
                    let _ = tx.send(Msg::Progress(p));
                }
                None => say(tx, l.trim().to_string(), k),
            }
        }
        tail.push(l);
        if tail.len() > 8 {
            tail.remove(0);
        }
    }
    let _ = (t1.join(), t2.join());
    let st = child.wait().map_err(|e| e.to_string())?;
    cancel.pid.store(0, Ordering::SeqCst);
    if cancel.stop.load(Ordering::SeqCst) {
        return Err("stopped".into());
    }
    if !st.success() {
        return Err(format!("{:?} failed ({st}): {}", cmd.get_program(), tail.join(" | ")));
    }
    Ok(())
}

fn quiet(_: &str) -> Option<(Kind, Option<f32>)> {
    None
}

/// Build the runtime from RPCS3's source: download, patch, configure, compile (once, about 30 minutes)
pub fn build_runtime(tx: &Sender<Msg>, cancel: &Cancel) -> Result<(), String> {
    let b = build_dir();
    std::fs::create_dir_all(&b).map_err(|e| e.to_string())?;
    let src = b.join("rpcs3-src");
    let log = b.join("logs/runtime.log");
    let _ = tx.send(Msg::Stage("Building the PS3 runtime".into()));
    say(tx, "The first native game builds the PS3 runtime from RPCS3's source code. It happens once and takes about 30 minutes.", Kind::Info);
    if !src.join("CMakeLists.txt").exists() {
        say(tx, "Downloading RPCS3's source code (about 1 GB with its parts)", Kind::Info);
        // exactly the version the Studio's patch was made for
        std::fs::create_dir_all(&src).map_err(|e| e.to_string())?;
        for args in [vec!["init", "-q"], vec!["remote", "add", "origin", RPCS3_REPO], vec!["fetch", "--depth", "1", "origin", RPCS3_COMMIT], vec!["checkout", "-q", "FETCH_HEAD"]] {
            let mut c = Command::new("git");
            c.current_dir(&src).args(&args);
            run(c, tx, cancel, &b.join("logs/clone.log"), quiet)?;
        }
        let mut c = Command::new("git");
        c.current_dir(&src).args(["submodule", "update", "--init", "--depth", "1", "--jobs", "8"]);
        run(c, tx, cancel, &b.join("logs/submodules.log"), quiet)?;
    }
    // apply the Studio's patch once
    let patched = Command::new("git").current_dir(&src).args(["grep", "-q", "g_ps3native_quit_after_precompile"]).status().map(|s| s.success()).unwrap_or(false);
    if !patched {
        let pf = b.join("ps3native.patch");
        std::fs::write(&pf, PATCH).map_err(|e| e.to_string())?;
        let ok = Command::new("git").current_dir(&src).arg("apply").arg(&pf).status().map(|s| s.success()).unwrap_or(false);
        if !ok {
            return Err("couldn't apply the Studio's patch to RPCS3's source. Delete ~/.cache/ps3native/rpcs3-src and try again".into());
        }
        say(tx, "Patched RPCS3 with --precompile (compile a game ahead of time, then quit)", Kind::Info);
    }
    let mut args: Vec<String> = vec![
        "-G".into(), "Ninja".into(), "-DCMAKE_BUILD_TYPE=Release".into(), "-DUSE_LTO=OFF".into(), "-DUSE_NATIVE_INSTRUCTIONS=ON".into(),
        "-DUSE_DISCORD_RPC=OFF".into(), "-DUSE_OPENXR=OFF".into(), "-DBUILD_RPCS3_TESTS=OFF".into(),
        format!("-DCMAKE_INSTALL_PREFIX={}", runtime().display()),
    ];
    if !Path::new("/usr/include/vulkan/vulkan.h").exists() {
        let vk = b.join("Vulkan-Headers");
        if !vk.join("include").exists() {
            say(tx, "Downloading the Vulkan headers", Kind::Info);
            let mut c = Command::new("git");
            c.args(["clone", "--depth", "1", VULKAN_HEADERS]).arg(&vk);
            run(c, tx, cancel, &b.join("logs/vulkan.log"), quiet)?;
        }
        args.push(format!("-DVulkan_INCLUDE_DIR={}", vk.join("include").display()));
    }
    let build = b.join("build");
    std::fs::create_dir_all(&build).map_err(|e| e.to_string())?;
    if !build.join("build.ninja").exists() {
        say(tx, "Configuring the build", Kind::Info);
        let mut c = Command::new("cmake");
        c.current_dir(&build).arg(&src).args(&args);
        run(c, tx, cancel, &b.join("logs/cmake.log"), |l| (l.contains("CMake Error") || l.contains("Could NOT find")).then_some((Kind::Warn, None)))?;
    }
    // one compiler per 3 GB of RAM: RPCS3's biggest files need a lot
    let jobs_n = jobs::cpu_count().min(jobs::ram_gb().map(|g| (g / 3).max(2) as usize).unwrap_or(8));
    say(tx, format!("Compiling RPCS3 with {jobs_n} jobs"), Kind::Info);
    let mut c = Command::new("ninja");
    c.current_dir(&build).arg(format!("-j{jobs_n}"));
    run(c, tx, cancel, &log, |l| {
        // "[1234/2345] Building CXX object ..."
        let r = l.strip_prefix('[')?.split_once(']')?.0;
        let (a, t) = r.split_once('/')?;
        let (a, t) = (a.parse::<f32>().ok()?, t.parse::<f32>().ok()?);
        Some((Kind::Info, Some(0.05 + 0.9 * a / t.max(1.0))))
    })?;
    let mut c = Command::new("cmake");
    c.arg("--install").arg(&build);
    run(c, tx, cancel, &b.join("logs/install.log"), quiet)?;
    if !runtime_ready() {
        return Err(format!("the runtime built but {} is missing", runtime_bin().display()));
    }
    say(tx, "The PS3 runtime is ready", Kind::Ok);
    Ok(())
}

/// The first settings of a game's own RPCS3 folder: its title, and what a game is known to need
pub fn first_settings(p: &Project) -> String {
    let title = p.title.split_whitespace().collect::<Vec<_>>().join(" ").replace(['"', '\\'], "'");
    let own = match p.id.as_str() {
        // Gran Turismo 6
        "BCES01893" | "BCUS98296" | "BCAS20267" | "BCJS37016" => "Core:\n  SPU Block Size: Safe\n  Accurate RSX reservation access: true\nVideo:\n  Disable ZCull Occlusion Queries: true\n  Handle RSX Memory Tiling: true\n",
        _ => "",
    };
    format!("{own}Miscellaneous:\n  Window Title Format: \"{title}\"\n  Show PPU compilation hint: false\n")
}

/// Keeps RPCS3's welcome window from covering the game. `dir`: the folder with RPCS3's GuiConfigs
pub fn no_welcome(dir: &Path) {
    let f = dir.join("GuiConfigs/CurrentSettings.ini");
    let old = std::fs::read_to_string(&f).unwrap_or_default();
    let new = if old.is_empty() {
        "[main_window]\ninfoBoxEnabledWelcome=false\n".to_string()
    } else if old.contains("infoBoxEnabledWelcome=true") {
        old.replace("infoBoxEnabledWelcome=true", "infoBoxEnabledWelcome=false")
    } else if old.contains("infoBoxEnabledWelcome=") {
        return;
    } else if old.contains("[main_window]\n") {
        old.replacen("[main_window]\n", "[main_window]\ninfoBoxEnabledWelcome=false\n", 1)
    } else {
        format!("{}\n\n[main_window]\ninfoBoxEnabledWelcome=false\n", old.trim_end())
    };
    let _ = std::fs::create_dir_all(dir.join("GuiConfigs"));
    let _ = std::fs::write(f, new);
}

/// Environment for the runtime: its own config and cache folders, so it never touches RPCS3's
fn runtime_cmd(config: &Path, cache: &Path) -> Command {
    let mut c = Command::new(runtime_bin());
    c.env("XDG_CONFIG_HOME", config).env("XDG_CACHE_HOME", cache);
    c
}

/// Install the PS3 system software (PS3UPDAT.PUP from PlayStation's site) into the runtime
pub fn install_firmware(pup: &Path, tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    if !supported() {
        return crate::winexport::install_firmware(pup, tx, cancel);
    }
    if !runtime_ready() {
        return Err("build the PS3 runtime first (Build native game does it)".into());
    }
    let _ = tx.send(Msg::Stage("Installing the PS3 system software".into()));
    say(tx, format!("Installing {}", pup.display()), Kind::Info);
    let home = runtime_home();
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let mut c = runtime_cmd(&home, &home.join("cache"));
    c.arg("--headless").arg("--installfw").arg(pup);
    let r = run(c, tx, cancel, &home.join("logs/firmware.log"), |l| (l.contains("rror") || l.contains("nstall")).then_some((Kind::Info, None)));
    if firmware_ready() {
        say(tx, "The PS3 system software is installed", Kind::Ok);
        return Ok(home);
    }
    r?;
    Err("the firmware didn't install: make sure the file is PS3UPDAT.PUP from PlayStation's site".into())
}

/// Make the game's folder, compile its code ahead of time, and add it to the app menu
pub fn build_game(p: &Project, tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let boot = boot_file(p).ok_or("the game's EBOOT.BIN wasn't found next to the file that was added")?;
    if !runtime_ready() {
        build_runtime(tx, cancel)?;
    }
    if !firmware_ready() {
        return Err(format!("{}the PS3 system software isn't installed yet", FIRMWARE_MARK));
    }
    let dir = game_dir(p);
    let _ = tx.send(Msg::Stage("Building the native game".into()));
    let data = dir.join("data");
    let config = data.join("rpcs3");
    std::fs::create_dir_all(&config).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(data.join("cache")).map_err(|e| e.to_string())?;
    // firmware is shared by every native game; saves and settings are the game's own
    let link = config.join("dev_flash");
    if !link.exists() {
        #[cfg(unix)]
        std::os::unix::fs::symlink(runtime_home().join("rpcs3/dev_flash"), &link).map_err(|e| e.to_string())?;
    }
    let cfg = config.join("config.yml");
    if !cfg.exists() {
        std::fs::write(&cfg, first_settings(p)).map_err(|e| e.to_string())?;
    }
    no_welcome(&config);
    let _ = std::fs::copy(p.dir.join("icon.png"), dir.join("icon.png"));
    let _ = std::fs::copy(p.dir.join("pic.png"), dir.join("background.png"));
    let rt = runtime_bin();
    let play = format!(
        "#!/bin/sh\n# {title}: built by the PS3 Decomp Studio. Plays the game with its code compiled ahead of time.\nDIR=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\nGAME='{boot}'\nif [ ! -f \"$GAME\" ]; then\n  MSG=\"The game files aren't there: $GAME\\nConnect the drive they are on, then try again.\"\n  notify-send \"{title}\" \"$MSG\" 2>/dev/null || echo \"$MSG\" >&2\n  exit 1\nfi\nexport XDG_CONFIG_HOME=\"$DIR/data\" XDG_CACHE_HOME=\"$DIR/data/cache\"\nFS=--fullscreen\n[ -n \"$PS3_WINDOWED\" ] && FS=\nexec '{rt}' --no-gui $FS \"$GAME\" \"$@\"\n",
        title = p.title.replace('\'', ""), boot = boot.display().to_string().replace('\'', "'\\''"), rt = rt.display().to_string().replace('\'', "'\\''"),
    );
    let ps = dir.join("play");
    std::fs::write(&ps, play).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&ps, std::fs::Permissions::from_mode(0o755));
    }

    say(tx, "Compiling the game's PowerPC code to x86-64 ahead of time (RPCS3's LLVM recompiler). A big game takes several minutes.", Kind::Info);
    let mut c = runtime_cmd(&data, &data.join("cache"));
    c.arg("--headless").arg("--precompile").arg(&boot);
    let started = std::time::Instant::now();
    let tx2 = tx.clone();
    run(c, tx, cancel, &dir.join("logs/precompile.log"), move |l| {
        if l.contains("PS3 Native:") {
            return Some((if l.contains("failed") { Kind::Err } else { Kind::Ok }, None));
        }
        // no progress figures: creep forward
        let secs = started.elapsed().as_secs_f32();
        let _ = tx2.send(Msg::Progress(0.1 + 0.85 * (1.0 - (-secs / 600.0).exp())));
        None
    })?;
    let log = std::fs::read_to_string(dir.join("logs/precompile.log")).unwrap_or_default();
    if !log.contains("precompiling finished") {
        return Err("the runtime stopped before the game's code was compiled (see logs/precompile.log in the game's folder)".into());
    }
    // the compiled code lands in cache/rpcs3/cache/<title id>; almost nothing there means nothing compiled
    let cached = dir_size(&data.join("cache/rpcs3/cache"));
    if cached < 1 << 20 {
        return Err("the runtime finished but compiled almost nothing: it couldn't load the game's EBOOT.BIN (see logs/precompile.log and data/cache/rpcs3/RPCS3.log)".into());
    }
    say(tx, format!("Compiled {:.0} MB of native code", cached as f64 / 1048576.0), Kind::Ok);

    // the app menu entry
    let apps = jobs::home().join(".local/share/applications");
    let _ = std::fs::create_dir_all(&apps);
    let id = format!("ps3native-{}", jobs::safe_name(&format!("{} {}", p.id, p.title)).to_lowercase());
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment=PS3 game, built natively by the PS3 Decomp Studio\nExec=\"{}\"\nPath={}\nIcon={}\nTerminal=false\nCategories=Game;\n",
        p.title, ps.display(), dir.display(), dir.join("icon.png").display()
    );
    std::fs::write(apps.join(format!("{id}.desktop")), desktop).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("README.txt"), format!(
        "{}: built by the PS3 Decomp Studio.\n\nRun ./play (or pick it in your app menu). PS3_WINDOWED=1 ./play opens it in a window.\n\nThe game's PowerPC code was compiled to x86-64 ahead of time by a runtime built from RPCS3's\nsource (its LLVM recompiler). Graphics and the SPU programs still go through RPCS3.\n\nThe game files stay where they are:\n  {}\ndata/ holds this game's settings, saves and the compiled code.\n",
        p.title, boot.display()
    )).map_err(|e| e.to_string())?;
    let info = serde_json::json!({ "title": p.title, "id": p.id, "boot": boot.to_string_lossy(), "menu": id, "built": true });
    std::fs::write(dir.join("native.json"), serde_json::to_string_pretty(&info).unwrap()).map_err(|e| e.to_string())?;
    say(tx, format!("Built: {} (also in your app menu)", dir.display()), Kind::Ok);
    Ok(p.dir.clone())
}

/// The job error that means "show the firmware window"
pub const FIRMWARE_MARK: &str = "FIRMWARE: ";

fn dir_size(d: &Path) -> u64 {
    std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| {
        let m = e.metadata();
        match m {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            _ => 0,
        }
    }).sum()
}

/// Start the native game (detached: it keeps running if the Studio closes)
pub fn play(p: &Project, windowed: bool) -> Result<(), String> {
    let ps = game_dir(p).join("play");
    if !ps.exists() {
        return Err("build the native game first".into());
    }
    no_welcome(&game_dir(p).join("data/rpcs3"));
    let mut c = Command::new(&ps);
    if windowed {
        c.env("PS3_WINDOWED", "1");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.spawn().map(|_| ()).map_err(|e| format!("couldn't start the game: {e}"))
}
