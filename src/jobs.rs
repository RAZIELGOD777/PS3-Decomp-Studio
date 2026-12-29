//! Background work of the PS3 Decomp Studio: add a game, find and name its decrypted PPU executable,
//! run Ghidra headless to decompile every function, read the results back, and find RPCS3 and its games.

use crate::ps3;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Info,
    Ok,
    Warn,
    Err,
}

pub enum Msg {
    Line(String, Kind),
    Stage(String),
    Progress(f32),
    Done(Result<PathBuf, String>),
}

/// Shared between the UI and a running job so the Stop button can end it
#[derive(Clone, Default)]
pub struct Cancel {
    pub stop: Arc<AtomicBool>,
    pub pid: Arc<AtomicU32>,
}
impl Cancel {
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 {
            #[cfg(unix)]
            let _ = Command::new("kill").arg("-TERM").arg(format!("-{pid}")).status();
            #[cfg(windows)]
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).status();
        }
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// The Studio folder: the program sits in it, next to tools/ and Projects/
pub fn studio_dir() -> PathBuf {
    let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    if let Some(d) = exe.as_ref().and_then(|p| p.parent()) {
        if d.join("tools").exists() {
            return d.to_path_buf();
        }
    }
    exe.and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}
pub fn tools() -> PathBuf {
    studio_dir().join("tools")
}
pub fn projects_dir() -> PathBuf {
    std::env::var_os("PS3DS_PROJECTS").map(PathBuf::from).unwrap_or_else(|| studio_dir().join("Projects"))
}
pub fn cache_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home).join("PS3DS")
    } else {
        home().join(".cache/ps3")
    }
}
pub fn nid_file() -> PathBuf {
    cache_dir().join("ps3.xml")
}
const NID_URL: &str = "https://raw.githubusercontent.com/aerosoul94/ida_gel/master/src/ps3/ps3.xml";

fn newest_in(dir: &Path, prefix: &str, marker: &str) -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with(prefix)) && p.join(marker).exists())
        .collect();
    v.sort();
    v.pop()
}
fn headless_name() -> &'static str {
    if cfg!(windows) { "support/analyzeHeadless.bat" } else { "support/analyzeHeadless" }
}
/// The Options window's settings, kept in the cache folder as settings.json
#[derive(Clone, PartialEq)]
pub struct Settings {
    pub ghidra_dir: String,
    pub java_dir: String,
    pub mem_gb: u32,
    pub cores: u32,
    pub timeout: u32,
    pub mode: String,
    pub direct_calls: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Settings { ghidra_dir: String::new(), java_dir: String::new(), mem_gb: 0, cores: 0, timeout: 90, mode: "normal".into(), direct_calls: true }
    }
}
impl Settings {
    fn file() -> PathBuf {
        cache_dir().join("settings.json")
    }
    pub fn load() -> Settings {
        let d = Settings::default();
        let Some(v) = std::fs::read_to_string(Self::file()).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return d };
        let s = |k: &str, def: &str| v[k].as_str().unwrap_or(def).to_string();
        let n = |k: &str, def: u32| v[k].as_u64().map(|x| x as u32).unwrap_or(def);
        Settings {
            ghidra_dir: s("ghidra_dir", ""),
            java_dir: s("java_dir", ""),
            mem_gb: n("mem_gb", 0),
            cores: n("cores", 0),
            timeout: n("timeout", 90).clamp(10, 3600),
            mode: s("mode", "normal"),
            direct_calls: v["direct_calls"].as_bool().unwrap_or(true),
        }
    }
    pub fn save(&self) -> Result<(), String> {
        let _ = std::fs::create_dir_all(cache_dir());
        let v = serde_json::json!({
            "ghidra_dir": self.ghidra_dir, "java_dir": self.java_dir, "mem_gb": self.mem_gb, "cores": self.cores,
            "timeout": self.timeout, "mode": self.mode, "direct_calls": self.direct_calls,
        });
        std::fs::write(Self::file(), serde_json::to_string_pretty(&v).unwrap()).map_err(|e| e.to_string())
    }
}

pub fn is_ghidra_dir(d: &Path) -> bool {
    d.join(headless_name()).exists()
}
pub fn is_java_dir(d: &Path) -> bool {
    d.join(if cfg!(windows) { "bin/java.exe" } else { "bin/java" }).exists()
}
/// The Options folder when it is valid, else what the Studio finds by itself
pub fn ghidra_home() -> Option<PathBuf> {
    let set = Settings::load().ghidra_dir;
    if !set.is_empty() && is_ghidra_dir(Path::new(&set)) {
        return Some(PathBuf::from(set));
    }
    ghidra_home_auto()
}
pub fn java_home() -> Option<PathBuf> {
    let set = Settings::load().java_dir;
    if !set.is_empty() && is_java_dir(Path::new(&set)) {
        return Some(PathBuf::from(set));
    }
    java_home_auto()
}
pub fn ghidra_home_auto() -> Option<PathBuf> {
    let marker = headless_name();
    for v in ["GHIDRA_HOME", "GHIDRA_INSTALL_DIR"] {
        if let Some(d) = std::env::var_os(v).map(PathBuf::from).filter(|d| d.join(marker).exists()) {
            return Some(d);
        }
    }
    let mut places = vec![home().join(".local/opt"), PathBuf::from("/opt"), PathBuf::from("/usr/share"), home().join("Downloads"), home()];
    if cfg!(windows) {
        places = vec![PathBuf::from("C:\\"), PathBuf::from("C:\\Program Files"), PathBuf::from("C:\\Tools"), home().join("Downloads"), home()];
    }
    places.iter().find_map(|d| newest_in(d, "ghidra", marker))
}
pub fn java_home_auto() -> Option<PathBuf> {
    let java = if cfg!(windows) { "bin/java.exe" } else { "bin/java" };
    std::env::var_os("JAVA_HOME").map(PathBuf::from).filter(|d| d.join(java).exists())
        .or_else(|| newest_in(&home().join(".local/opt"), "jdk", java))
}
pub fn ram_gb() -> Option<u64> {
    std::fs::read_to_string("/proc/meminfo").ok()
        .and_then(|t| t.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()))
        .map(|k| k / 1024 / 1024)
}
/// one decompiler process per core, but no more than one per 2 GB of RAM
pub fn auto_cpus() -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    ram_gb().map(|g| cores.min((g as usize / 2).max(2))).unwrap_or(cores)
}
pub fn auto_mem_gb() -> u64 {
    ram_gb().map(|g| (g / 2).clamp(3, 24)).unwrap_or(8)
}
pub fn cpu_count() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

/// Forget the name list and download it again (new names reach a game when it is added again)
pub fn refresh_nids(tx: &Sender<Msg>) -> Result<PathBuf, String> {
    let _ = std::fs::remove_file(nid_file());
    ensure_nids(tx)?;
    let n = ps3::load_nids(&nid_file()).len();
    let _ = tx.send(Msg::Line(format!("Downloaded {n} PS3 library function names. Add a game again to use them."), Kind::Ok));
    Ok(nid_file())
}

pub fn safe_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' };
        if c == '_' && (out.is_empty() || out.ends_with('_')) {
            continue;
        }
        out.push(c);
    }
    out.trim_end_matches('_').chars().take(48).collect()
}

/// What the Studio knows about one added game
#[derive(Clone)]
pub struct Project {
    pub dir: PathBuf,
    pub title: String,
    pub id: String,
    pub version: String,
    pub file: String,
    pub source: String,
    pub kind: String,
    pub code_bytes: u64,
    pub imports: u64,
    pub named_imports: u64,
    pub libs: u64,
    pub functions: u64,
    pub found: u64,
    pub syscalls: u64,
    pub sdk: String,
    pub decompiled: bool,
}

pub fn read_project(dir: &Path) -> Option<Project> {
    let t = std::fs::read_to_string(dir.join("info.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    // rows with a source file are decompiled functions; the rest are import stubs and thunks
    let functions = std::fs::read_to_string(dir.join("decomp/functions.tsv")).map(|t| t.lines().filter(|l| l.split('\t').nth(3).is_some_and(|f| !f.is_empty())).count() as u64).unwrap_or(0);
    Some(Project {
        dir: dir.to_path_buf(),
        title: s("title"),
        id: s("id"),
        version: s("version"),
        file: s("file"),
        source: s("source"),
        kind: s("kind"),
        code_bytes: n("code_bytes"),
        imports: n("imports"),
        named_imports: n("named_imports"),
        libs: n("libs"),
        functions,
        found: n("functions_found"),
        syscalls: n("syscalls"),
        sdk: s("sdk"),
        decompiled: dir.join("decomp/functions.tsv").exists() && dir.join("decomp/done").exists(),
    })
}

pub fn list_projects() -> Vec<Project> {
    let mut v: Vec<Project> = std::fs::read_dir(projects_dir()).map(|r| r.flatten().filter_map(|e| read_project(&e.path())).collect()).unwrap_or_default();
    v.sort_by_key(|p| p.title.to_lowercase());
    v
}

fn ensure_nids(tx: &Sender<Msg>) -> Result<(), String> {
    let f = nid_file();
    if f.metadata().map(|m| m.len() > 100_000).unwrap_or(false) {
        return Ok(());
    }
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = tx.send(Msg::Line("Downloading the PS3 library function names (ps3.xml, 0.5 MB, once)".into(), Kind::Info));
    let tmp = f.with_extension("part");
    let ok = Command::new("curl").args(["-fsSL", "--retry", "2", "-o"]).arg(&tmp).arg(NID_URL).status().map(|s| s.success()).unwrap_or(false);
    if ok && tmp.metadata().map(|m| m.len() > 100_000).unwrap_or(false) {
        std::fs::rename(&tmp, &f).map_err(|e| e.to_string())?;
        Ok(())
    } else {
        let _ = std::fs::remove_file(&tmp);
        Err(format!("couldn't download the function name list. Download {NID_URL} yourself and save it as {}", f.display()))
    }
}

/// A file in `dir` whose name matches `name` in any letter case
pub fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let p = dir.join(name);
    if p.exists() {
        return Some(p);
    }
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// The folder holding PARAM.SFO and USRDIR for any folder the user picks:
/// the disc folder (with PS3_GAME), PS3_GAME itself, an installed game in dev_hdd0/game, or USRDIR
pub fn game_root(src: &Path) -> Option<PathBuf> {
    let mut tries = vec![src.to_path_buf()];
    if let Some(p) = find_ci(src, "PS3_GAME") {
        tries.insert(0, p);
    }
    if let Some(p) = src.parent() {
        tries.push(p.to_path_buf());
    }
    tries.into_iter().find(|d| find_ci(d, "PARAM.SFO").is_some() && find_ci(d, "USRDIR").is_some())
}

/// The game's real program when EBOOT.BIN is only a small starter for it (Gran Turismo 6: EBOOT.BIN 73 KB, EMAIN.SELF 9 MB)
pub fn main_self(usr: &Path) -> Option<PathBuf> {
    let size = |f: &Path| f.metadata().map(|m| m.len()).unwrap_or(0);
    let eboot = size(&find_ci(usr, "EBOOT.BIN")?);
    let big = std::fs::read_dir(usr).ok()?.flatten().map(|e| e.path())
        .filter(|f| f.extension().is_some_and(|x| x.eq_ignore_ascii_case("self")) && f.is_file()).max_by_key(|f| size(f))?;
    (size(&big) > 1 << 20 && size(&big) / 4 > eboot).then_some(big)
}

/// Lets RPCS3 decrypt a copy of an executable; the game's folder is only read. The result is kept for the next time.
pub fn rpcs3_decrypt(rpcs3: &Path, file: &Path, tx: &Sender<Msg>) -> Result<PathBuf, String> {
    let meta = file.metadata().map_err(|e| format!("{}: {e}", file.display()))?;
    let name = file.file_name().ok_or("no file name")?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&(file, meta.len(), meta.modified().ok()), &mut h);
    let dir = cache_dir().join("decrypted").join(format!("{:016x}", std::hash::Hasher::finish(&h)));
    let elf = dir.join(name).with_extension("elf");
    if elf.exists() {
        return Ok(elf);
    }
    let _ = tx.send(Msg::Line(format!("{} is encrypted: RPCS3 decrypts a copy of it", name.to_string_lossy()), Kind::Info));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("settings")).map_err(|e| e.to_string())?;
    let copy = dir.join(name);
    std::fs::copy(file, &copy).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut c = Command::new(rpcs3);
    c.arg("--headless").arg("--decrypt").arg(&copy);
    // settings of its own, gone afterwards: an installed RPCS3 is never touched
    let own = rpcs3.parent().map(|d| d.join("portable")).filter(|d| cfg!(windows) && !d.exists());
    if let Some(o) = &own {
        std::fs::create_dir_all(o).map_err(|e| e.to_string())?;
    }
    if !cfg!(windows) {
        c.env("XDG_CONFIG_HOME", dir.join("settings")).env("XDG_CACHE_HOME", dir.join("settings")).env("QT_QPA_PLATFORM", "offscreen");
    }
    let r = run_logged(c, tx, &Cancel::default(), &dir.join("rpcs3.log"), |_| None);
    if let Some(o) = &own {
        let _ = std::fs::remove_dir_all(o);
    }
    let _ = std::fs::remove_file(&copy);
    let _ = std::fs::remove_dir_all(dir.join("settings"));
    // RPCS3 names it <file>.elf, whatever the case of the old ending
    match std::fs::read_dir(&dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|f| f.extension().is_some_and(|x| x == "elf" || x == "prx"))) {
        Some(f) if !ps3::is_encrypted(&f) => {
            if f != elf {
                std::fs::rename(&f, &elf).map_err(|e| e.to_string())?;
            }
            Ok(elf)
        }
        _ => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(r.err().unwrap_or_else(|| "RPCS3 couldn't decrypt it".into()))
        }
    }
}

/// The decrypted executable for a game folder or file, or why there is none.
/// RPCS3's "Decrypt PS3 Binaries" writes EBOOT.elf next to EBOOT.BIN; that is what we want.
pub fn find_exe(src: &Path) -> Result<(PathBuf, Option<PathBuf>), String> {
    let lower = src.to_string_lossy().to_lowercase();
    if lower.ends_with(".iso") || lower.ends_with(".pkg") {
        return Err(format!(
            "{} is a {} file. Extract or install it first (RPCS3: File > Install Packages, or open the .iso in your file manager), then add the game folder.",
            src.display(),
            if lower.ends_with(".iso") { "disc image (.iso)" } else { "package (.pkg)" }
        ));
    }
    if src.is_dir() {
        let root = game_root(src).ok_or_else(|| format!("{} doesn't look like a PS3 game: pick the folder with PS3_GAME, or one with PARAM.SFO and USRDIR", src.display()))?;
        let usr = find_ci(&root, "USRDIR").unwrap();
        if let Some(m) = main_self(&usr) {
            return find_exe(&m);
        }
        if let Some(elf) = find_ci(&usr, "EBOOT.elf") {
            return Ok((elf, Some(root)));
        }
        let bin = find_ci(&usr, "EBOOT.BIN").ok_or_else(|| format!("{} has no EBOOT.BIN", usr.display()))?;
        if crate::ps3::is_encrypted(&bin) {
            return Err(format!("{}{}\n{}", crate::ps3::ENCRYPTED, "this game's EBOOT.BIN is encrypted. Decrypt it with RPCS3 first: Utilities > Decrypt PS3 Binaries, then pick the file below. RPCS3 writes EBOOT.elf next to it; then add the game again.", bin.display()));
        }
        return Ok((bin, Some(root)));
    }
    // one file: prefer RPCS3's decrypted copy next to it
    let root = src.parent().and_then(game_root);
    let name = src.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if name.ends_with(".bin") || name.ends_with(".self") || name.ends_with(".sprx") {
        let stem = src.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let elf = src.parent().and_then(|d| find_ci(d, &format!("{stem}.elf")).or_else(|| find_ci(d, &format!("{stem}.prx"))));
        if let Some(elf) = elf.filter(|e| e != src) {
            return Ok((elf, root));
        }
        if crate::ps3::is_encrypted(src) {
            return Err(format!("{}{}\n{}", crate::ps3::ENCRYPTED, "this file is encrypted. Decrypt it with RPCS3 first: Utilities > Decrypt PS3 Binaries, then pick the file below. RPCS3 writes a decrypted .elf (or .prx) next to it; then add that.", src.display()));
        }
    }
    Ok((src.to_path_buf(), root))
}

/// Add a game: a PS3 game folder (disc or installed) or one decrypted executable.
/// Converts the executable at once, so a bad file is reported here and not after a long wait.
pub fn add_game(src: &Path, tx: &Sender<Msg>) -> Result<PathBuf, String> {
    let say = |s: String, k: Kind| {
        let _ = tx.send(Msg::Line(s, k));
    };
    // `exe` is what gets read; `source` is the file in the game's folder that it belongs to
    let (exe, root, source) = match find_exe(src) {
        Ok((e, r)) => (e.clone(), r, e),
        Err(e) => {
            let Some(file) = e.strip_prefix(ps3::ENCRYPTED).and_then(|m| m.split_once('\n')).map(|m| PathBuf::from(m.1)) else { return Err(e) };
            let Some(r) = crate::recomp::rpcs3(tx) else { return Err(e) };
            match rpcs3_decrypt(&r, &file, tx) {
                Ok(elf) => (elf, file.parent().and_then(game_root), file),
                Err(why) => {
                    say(format!("RPCS3 couldn't do it by itself: {why}"), Kind::Warn);
                    return Err(e);
                }
            }
        }
    };
    let sfo = root.as_ref().and_then(|r| find_ci(r, "PARAM.SFO")).and_then(|f| std::fs::read(f).ok()).and_then(|d| ps3::parse_sfo(&d));
    let fname = exe.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let real = source.parent().and_then(main_self);
    let is_main = fname.to_lowercase().starts_with("eboot.") || real.as_ref().is_some_and(|m| m.file_stem() == source.file_stem());
    if let Some(m) = real.filter(|_| is_main) {
        say(format!("EBOOT.BIN is only a small starter here: the game's program is {}", m.file_name().unwrap_or_default().to_string_lossy()), Kind::Info);
    }
    let (mut title, id, version) = match &sfo {
        Some(s) => (s.title.clone(), s.id.clone(), s.version.clone()),
        None => (exe.file_stem().unwrap_or_default().to_string_lossy().into_owned(), String::new(), String::new()),
    };
    if !is_main && sfo.is_some() {
        title = format!("{title} - {fname}");
    }
    ensure_nids(tx)?;
    say(format!("Reading {}", exe.display()), Kind::Info);
    let raw = std::fs::read(&exe).map_err(|e| format!("can't read {}: {e}", exe.display()))?;
    let nids = ps3::load_nids(&nid_file());
    let c = ps3::convert(&raw, &nids)?;
    drop(raw);
    let mut base = safe_name(&if id.is_empty() { title.clone() } else if is_main { format!("{id} {title}") } else { format!("{id} {fname}") });
    if base.is_empty() {
        base = "game".into();
    }
    let dir = projects_dir().join(&base);
    std::fs::create_dir_all(dir.join("logs")).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    std::fs::write(dir.join("program.elf"), &c.elf).map_err(|e| e.to_string())?;
    let mut tsv = String::new();
    let mut imp = String::new();
    for s in &c.syms {
        tsv.push_str(&format!("0x{:x}\t{}\t{}\t{}\n", s.addr, s.name, s.kind, s.lib));
        if s.kind == "func" && !s.lib.is_empty() {
            imp.push_str(&format!("0x{:x}\t{}\t{}\n", s.addr, s.name, s.lib));
        }
    }
    std::fs::write(dir.join("symbols.tsv"), tsv).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("imports.tsv"), imp).map_err(|e| e.to_string())?;
    if let Some(r) = &root {
        for (from, to) in [("ICON0.PNG", "icon.png"), ("PIC1.PNG", "pic.png"), ("PIC0.PNG", "pic.png")] {
            if !dir.join(to).exists() {
                if let Some(f) = find_ci(r, from) {
                    let _ = std::fs::copy(f, dir.join(to));
                }
            }
        }
    }
    let info = serde_json::json!({
        "title": title, "id": id, "version": version, "file": fname,
        "source": source.to_string_lossy(), "kind": c.kind, "entry": format!("0x{:x}", c.entry), "toc": format!("0x{:x}", c.toc),
        "code_bytes": c.code_bytes, "imports": c.imports, "named_imports": c.named_imports, "libs": c.libs.len(),
        "lib_names": c.libs, "functions_found": c.functions, "syscalls": c.syscalls, "sdk": c.sdk,
    });
    std::fs::write(dir.join("info.json"), serde_json::to_string_pretty(&info).unwrap()).map_err(|e| e.to_string())?;
    say(
        format!(
            "Added {title}: {:.1} MB of code, {} functions listed, {} library calls ({} named) from {} libraries, {} kernel calls",
            c.code_bytes as f64 / 1048576.0, c.functions, c.imports, c.named_imports, c.libs.len(), c.syscalls
        ),
        Kind::Ok,
    );
    Ok(dir)
}

// ---------- RPCS3 ----------

/// RPCS3's program: its menu entry, the usual AppImage folder, PATH, or the Flatpak
pub fn rpcs3_command() -> Option<Command> {
    let apps = [home().join(".local/share/applications"), PathBuf::from("/usr/share/applications")];
    for d in &apps {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if !n.contains("rpcs3") || !n.ends_with(".desktop") {
                continue;
            }
            let t = std::fs::read_to_string(e.path()).unwrap_or_default();
            if let Some(exec) = t.lines().find_map(|l| l.strip_prefix("Exec=")) {
                let exec = exec.replace("%f", "").replace("%F", "").replace("%u", "").replace("%U", "");
                let exec = exec.trim();
                let prog = if let Some(r) = exec.strip_prefix('"') { r.split('"').next().unwrap_or("").to_string() } else { exec.split_whitespace().next().unwrap_or("").to_string() };
                let rest: Vec<String> = if exec.starts_with('"') { exec.splitn(3, '"').nth(2).unwrap_or("").split_whitespace().map(str::to_string).collect() } else { exec.split_whitespace().skip(1).map(str::to_string).collect() };
                if Path::new(&prog).exists() || (!prog.contains('/') && !prog.is_empty()) {
                    let mut c = Command::new(prog);
                    c.args(rest);
                    return Some(c);
                }
            }
        }
    }
    for d in [home().join("Applications/RPCS3"), home().join("Applications"), home().join("Downloads")] {
        let found = std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| { let n = n.to_string_lossy().to_lowercase(); n.starts_with("rpcs3") && n.ends_with(".appimage") }));
        if let Some(p) = found {
            return Some(Command::new(p));
        }
    }
    if cfg!(windows) {
        for d in [PathBuf::from("C:\\RPCS3"), home().join("Downloads\\rpcs3"), home().join("Desktop\\rpcs3")] {
            if d.join("rpcs3.exe").exists() {
                return Some(Command::new(d.join("rpcs3.exe")));
            }
        }
    }
    None
}

pub fn open_rpcs3() -> Result<(), String> {
    let mut c = rpcs3_command().ok_or("RPCS3 wasn't found. Open it yourself, then use Utilities > Decrypt PS3 Binaries.")?;
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.spawn().map(|_| ()).map_err(|e| format!("couldn't start RPCS3: {e}"))
}

/// One game in RPCS3's game list
#[derive(Clone)]
pub struct Rpcs3Game {
    pub id: String,
    pub title: String,
    pub dir: PathBuf,
    /// "ready" (decrypted file found), "encrypted" (needs RPCS3's decrypt), "added", or "missing"
    pub state: &'static str,
    pub eboot: PathBuf,
}

fn rpcs3_config_dir() -> PathBuf {
    if cfg!(windows) {
        rpcs3_command().and_then(|c| Path::new(c.get_program()).parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("C:\\RPCS3"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("rpcs3")
    }
}

/// RPCS3's games: the disc games in games.yml and the installed ones in dev_hdd0/game
pub fn rpcs3_games() -> Vec<Rpcs3Game> {
    let cfg = rpcs3_config_dir();
    let mut dirs: Vec<(String, PathBuf)> = vec![];
    for l in std::fs::read_to_string(cfg.join("games.yml")).unwrap_or_default().lines() {
        let Some((id, path)) = l.split_once(": ") else { continue };
        let path = path.trim().trim_matches('"').trim_matches('\'');
        dirs.push((id.trim().to_string(), PathBuf::from(path)));
    }
    for e in std::fs::read_dir(cfg.join("dev_hdd0/game")).into_iter().flatten().flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        if find_ci(&e.path(), "USRDIR").and_then(|u| find_ci(&u, "EBOOT.BIN")).is_some() {
            dirs.push((id, e.path()));
        }
    }
    let added: Vec<String> = list_projects().into_iter().map(|p| p.id).collect();
    let mut v: Vec<Rpcs3Game> = dirs.into_iter().map(|(id, dir)| {
        let root = if dir.is_dir() { game_root(&dir) } else { None };
        let sfo = root.as_ref().and_then(|r| find_ci(r, "PARAM.SFO")).and_then(|f| std::fs::read(f).ok()).and_then(|d| ps3::parse_sfo(&d));
        let usr = root.as_ref().and_then(|r| find_ci(r, "USRDIR"));
        let real = usr.as_ref().and_then(|u| main_self(u));
        let elf = match &real {
            Some(m) => find_ci(m.parent().unwrap(), &m.with_extension("elf").file_name().unwrap().to_string_lossy()),
            None => usr.as_ref().and_then(|u| find_ci(u, "EBOOT.elf")),
        };
        let bin = real.or_else(|| usr.as_ref().and_then(|u| find_ci(u, "EBOOT.BIN")));
        let state = if root.is_none() || bin.is_none() && elf.is_none() {
            "missing"
        } else if added.contains(&id) {
            "added"
        } else if elf.is_some() || bin.as_ref().is_some_and(|b| !ps3::is_encrypted(b)) {
            "ready"
        } else {
            "encrypted"
        };
        let title = sfo.map(|s| s.title).filter(|t| !t.is_empty()).unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
        Rpcs3Game { id, title, dir, state, eboot: elf.or(bin).unwrap_or_default() }
    }).collect();
    v.sort_by(|a, b| (a.state == "missing").cmp(&(b.state == "missing")).then(a.title.to_lowercase().cmp(&b.title.to_lowercase())));
    v.dedup_by(|a, b| a.id == b.id);
    v
}

fn run_logged(mut cmd: Command, tx: &Sender<Msg>, cancel: &Cancel, log: &Path, filter: impl Fn(&str) -> Option<(Kind, Option<f32>)>) -> Result<(), String> {
    let _ = std::fs::create_dir_all(log.parent().unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).spawn().map_err(|e| format!("can't start {:?}: {e}", cmd.get_program()))?;
    cancel.pid.store(child.id(), Ordering::SeqCst);
    let err = child.stderr.take().unwrap();
    let t = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = BufReader::new(err).read_to_string(&mut s);
        s
    });
    let mut all = std::fs::File::create(log).map_err(|e| e.to_string())?;
    for line in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if let Some((k, p)) = filter(&line) {
            if let Some(p) = p {
                let _ = tx.send(Msg::Progress(p));
            } else {
                let _ = tx.send(Msg::Line(tidy(&line), k));
            }
        }
        use std::io::Write;
        let _ = writeln!(all, "{line}");
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    cancel.pid.store(0, Ordering::SeqCst);
    let errs = t.join().unwrap_or_default();
    let _ = std::fs::write(log.with_extension("err.log"), &errs);
    if cancel.stopped() {
        return Err("stopped".into());
    }
    if !st.success() {
        let tail: Vec<&str> = errs.lines().rev().take(6).collect();
        return Err(format!("Ghidra failed ({st}): {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | ")));
    }
    Ok(())
}

/// "INFO  PS3Symbols.java> PS3Symbols: 49 functions (GhidraScript)" -> "49 functions"
fn tidy(l: &str) -> String {
    let mut t = l.trim();
    for p in ["INFO ", "WARN ", "ERROR "] {
        t = t.strip_prefix(p).unwrap_or(t).trim_start();
    }
    if let Some((_, rest)) = t.split_once(".java> ") {
        t = rest;
    }
    for p in ["PS3Symbols: ", "PS3DecompileAll: ", "PS3Stage: ", "REPORT: "] {
        t = t.strip_prefix(p).unwrap_or(t);
    }
    let t = t.trim_end();
    let t = t.rsplit_once(" (").filter(|(_, r)| r.ends_with(')') && !r.contains(' ')).map(|(a, _)| a).unwrap_or(t);
    let mut s = t.to_string();
    if let Some(c) = s.get(0..1) {
        s.replace_range(0..1, &c.to_uppercase());
    }
    s
}

/// The readable lines of a finished Ghidra log (for jobs run from the command line)
pub fn log_summary(p: &Path) -> Vec<(String, Kind)> {
    std::fs::read_to_string(p.join("logs/ghidra.log")).unwrap_or_default().lines()
        .filter_map(|l| ghidra_filter(l).filter(|(_, prog)| prog.is_none()).map(|(k, _)| (tidy(l), k)))
        .collect()
}

pub fn ghidra_filter(l: &str) -> Option<(Kind, Option<f32>)> {
    if let Some(r) = l.split("PS3DecompileAll: ").nth(1) {
        if let Some((a, b)) = r.split_once('/') {
            if let (Ok(a), Ok(b)) = (a.trim().parse::<f32>(), b.split_whitespace().next().unwrap_or("").parse::<f32>()) {
                return Some((Kind::Info, Some(0.5 + 0.5 * a / b.max(1.0))));
            }
        }
        return Some((Kind::Info, None));
    }
    if l.contains("PS3Symbols:") || l.contains("PS3Stage:") {
        Some((Kind::Info, None))
    } else if l.contains("REPORT: Analysis succeeded") {
        Some((Kind::Ok, None))
    } else if l.contains("ERROR") && !l.contains("Failed to apply") {
        Some((Kind::Warn, None))
    } else {
        None
    }
}

/// Some Ghidra unpackers drop the exec bit of the C++ demangler; without it C++ names stay mangled
fn fix_demangler(gh: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let d = gh.join("GPL/DemanglerGnu/os/linux_x86_64");
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if let Ok(m) = e.metadata() {
                let mut p = m.permissions();
                if m.is_file() && p.mode() & 0o111 == 0 {
                    p.set_mode(p.mode() | 0o755);
                    let _ = std::fs::set_permissions(e.path(), p);
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = gh;
}

/// Ghidra: analyse program.elf, then decompile every function into decomp/
/// `export_only` keeps Ghidra's finished analysis and only writes the C again
pub fn decompile(p: &Path, tx: &Sender<Msg>, cancel: &Cancel, export_only: bool) -> Result<PathBuf, String> {
    // Ghidra gets absolute paths: its scripts don't run in our folder
    let abs = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let p = abs.as_path();
    let set = Settings::load();
    let say = |s: String, k: Kind| {
        let _ = tx.send(Msg::Line(s, k));
    };
    let gh = ghidra_home().ok_or("Ghidra 11.2 or newer was not found. Unpack it into ~/.local/opt or pick its folder in Options, and install a JDK 21+.")?;
    if export_only && !p.join("ghidra/ps3.gpr").exists() {
        return Err("there is no finished Ghidra analysis to reuse: press Decompile first".into());
    }
    if let Some(c) = p.canonicalize().unwrap_or_else(|_| p.to_path_buf()).components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned()).find(|c| c.starts_with('.') && c != "." && c != "..")
    {
        return Err(format!("Ghidra can't use a project inside a hidden folder ({c}): move the Studio to a folder without a leading dot."));
    }
    if !p.join("program.elf").exists() {
        return Err("program.elf is missing: add the game again".into());
    }
    let info: serde_json::Value = std::fs::read_to_string(p.join("info.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mb = info["code_bytes"].as_u64().unwrap_or(0) as f64 / 1048576.0;
    let mem = if set.mem_gb > 0 { set.mem_gb as u64 } else { auto_mem_gb() };
    let cores = if set.cores > 0 { set.cores as usize } else { auto_cpus() };
    if export_only {
        let _ = tx.send(Msg::Stage("Writing the C again".into()));
        say(format!("Reusing Ghidra's analysis; {} s per function, {cores} cores, {mem} GB", set.timeout), Kind::Info);
    } else {
        let _ = tx.send(Msg::Stage("Analysing with Ghidra".into()));
        say(format!("Ghidra analysis ({} mode) of {mb:.1} MB of Cell PPU code: a small module takes minutes, a big game an hour or more", set.mode), Kind::Info);
        say(format!("Using {mem} GB of memory, {cores} cores, {} s per function", set.timeout), Kind::Info);
        let _ = std::fs::remove_dir_all(p.join("ghidra"));
    }
    let _ = std::fs::remove_dir_all(p.join("decomp"));
    std::fs::create_dir_all(p.join("ghidra")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(p.join("decomp")).map_err(|e| e.to_string())?;
    fix_demangler(&gh);
    let mut c = Command::new(gh.join(headless_name()));
    if let Some(j) = java_home() {
        c.env("JAVA_HOME", j);
    }
    c.env("GHIDRA_HEADLESS_MAXMEM", format!("{mem}G"));
    c.arg(p.join("ghidra")).arg("ps3");
    c.arg("-scriptPath").arg(tools().join("ghidra"));
    if export_only {
        c.arg("-process").arg("program.elf").arg("-noanalysis");
    } else {
        c.arg("-import").arg(p.join("program.elf")).arg("-overwrite");
        c.arg("-processor").arg("PowerPC:BE:64:64-32addr").arg("-cspec").arg("default");
        c.arg("-preScript").arg("PS3Symbols.java").arg(p.join("symbols.tsv")).arg(&set.mode).arg(if set.direct_calls { "1" } else { "0" });
    }
    c.arg("-postScript").arg("PS3DecompileAll.java").arg(p.join("decomp")).arg(set.timeout.to_string());
    c.arg("-analysisTimeoutPerFile").arg("86400");
    c.arg("-max-cpu").arg(cores.to_string());
    let _ = tx.send(Msg::Progress(0.02));
    run_logged(c, tx, cancel, &p.join("logs/ghidra.log"), ghidra_filter)?;
    if !p.join("decomp/done").exists() {
        return Err("Ghidra finished without writing the decompiled code (see logs/ghidra.log)".into());
    }
    let n = std::fs::read_to_string(p.join("decomp/done")).unwrap_or_default();
    say(format!("Decompiled {} into decomp/src", n.trim()), Kind::Ok);
    let _ = tx.send(Msg::Progress(1.0));
    Ok(p.to_path_buf())
}

// ---------- reading the results ----------

#[derive(Clone)]
pub struct Func {
    pub addr: u64,
    pub name: String,
    pub size: u64,
    pub file: String,
    pub off: u64,
    pub len: u64,
    pub sig: String,
}

pub struct Decomp {
    pub dir: PathBuf,
    pub funcs: Vec<Func>,
    pub by_name: std::collections::HashMap<String, usize>,
    pub by_addr: std::collections::HashMap<u64, usize>,
    pub calls: Vec<Vec<usize>>,
    pub callers: Vec<Vec<usize>>,
    pub imports: Vec<(u64, String, String)>,
}

/// Kernel calls have no address of their own; they get made-up ones above all PS3 code
pub const KERNEL_BASE: u64 = 0x1_0000_0000;

fn hex(s: &str) -> u64 {
    u64::from_str_radix(s.trim().trim_start_matches("0x"), 16).unwrap_or(0)
}

pub fn load_decomp(p: &Path) -> Option<Decomp> {
    let d = p.join("decomp");
    let t = std::fs::read_to_string(d.join("functions.tsv")).ok()?;
    let mut funcs = vec![];
    for l in t.lines() {
        let c: Vec<&str> = l.split('\t').collect();
        if c.len() < 6 {
            continue;
        }
        funcs.push(Func {
            addr: hex(c[0]),
            name: c[1].to_string(),
            size: c[2].parse().unwrap_or(0),
            file: c[3].to_string(),
            off: c[4].parse().unwrap_or(0),
            len: c[5].parse().unwrap_or(0),
            sig: c.get(6).unwrap_or(&"").to_string(),
        });
    }
    // LV2 kernel calls made straight from game code (sc): one entry per call, linked to its callers
    let mut kernel: Vec<(u64, String)> = vec![];
    let mut kernel_edges: Vec<(u64, u64)> = vec![];
    if let Ok(t) = std::fs::read_to_string(d.join("syscalls.tsv")) {
        let mut ids: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
        for l in t.lines() {
            let Some((from, name)) = l.split_once('\t') else { continue };
            let n = ids.len() as u64;
            let a = *ids.entry(name.to_string()).or_insert(KERNEL_BASE + n);
            kernel_edges.push((hex(from), a));
        }
        for (name, a) in ids {
            funcs.push(Func { addr: a, name: name.clone(), size: 0, file: String::new(), off: 0, len: 0, sig: String::new() });
            kernel.push((a, name));
        }
    }
    let by_addr: std::collections::HashMap<u64, usize> = funcs.iter().enumerate().map(|(i, f)| (f.addr, i)).collect();
    let mut by_name = std::collections::HashMap::new();
    for (i, f) in funcs.iter().enumerate() {
        by_name.entry(f.name.clone()).or_insert(i);
    }
    let mut calls = vec![vec![]; funcs.len()];
    let mut callers = vec![vec![]; funcs.len()];
    if let Ok(t) = std::fs::read_to_string(d.join("calls.tsv")) {
        for l in t.lines() {
            let mut it = l.split('\t');
            let Some(&from) = it.next().and_then(|a| by_addr.get(&hex(a))) else { continue };
            for to in it.filter_map(|a| by_addr.get(&hex(a)).copied()) {
                if !calls[from].contains(&to) {
                    calls[from].push(to);
                    callers[to].push(from);
                }
            }
        }
    }
    for (from, to) in kernel_edges {
        if let (Some(&f), Some(&t)) = (by_addr.get(&from), by_addr.get(&to)) {
            if !calls[f].contains(&t) {
                calls[f].push(t);
                callers[t].push(f);
            }
        }
    }
    let mut imports: Vec<(u64, String, String)> = std::fs::read_to_string(p.join("imports.tsv")).unwrap_or_default().lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c.len() >= 3).then(|| (hex(c[0]), c[1].to_string(), c[2].to_string()))
        })
        .collect();
    imports.extend(kernel.into_iter().map(|(a, n)| (a, n, "LV2 kernel".to_string())));
    Some(Decomp { dir: d, funcs, by_name, by_addr, calls, callers, imports })
}

impl Decomp {
    pub fn code(&self, i: usize) -> String {
        let f = &self.funcs[i];
        if f.file.is_empty() {
            return String::new();
        }
        let mut buf = vec![0u8; f.len as usize];
        let ok = std::fs::File::open(self.dir.join(&f.file)).and_then(|mut fh| {
            fh.seek(SeekFrom::Start(f.off))?;
            fh.read_exact(&mut buf)
        });
        match ok {
            Ok(()) => String::from_utf8_lossy(&buf).into_owned(),
            Err(e) => format!("// can't read {}: {e}", f.file),
        }
    }
}

/// no console window flashing up on Windows
pub fn hide(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

pub fn open_folder(p: &Path) {
    #[cfg(windows)]
    {
        // explorer needs backslashes in folders; web pages stay as they are
        let s = p.to_string_lossy();
        let s = if s.starts_with("http") { s.into_owned() } else { s.replace('/', "\\") };
        let _ = Command::new("explorer").arg(s).spawn();
    }
    #[cfg(not(windows))]
    let _ = Command::new("xdg-open").arg(p).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}
