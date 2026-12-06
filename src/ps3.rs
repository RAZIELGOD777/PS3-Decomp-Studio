//! PS3 executable handling: take a decrypted Cell PPU executable (RPCS3's EBOOT.elf, a .prx, or a
//! debug/fake-signed SELF), find every function from its descriptor table (.opd), the TOC that r2 holds,
//! the import stubs of every PRX library call and the LV2 kernel calls, give the sections names,
//! and read PARAM.SFO.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
const SCE_MAGIC: [u8; 4] = [b'S', b'C', b'E', 0];
const EM_PPC64: u16 = 21;
const EM_SPU: u16 = 23;
const PT_LOAD: u32 = 1;
const PT_TLS: u32 = 7;
const PT_PROC_PARAM: u32 = 0x6000_0001;
const PT_PRX_PARAM: u32 = 0x6000_0002;
const PRX_MAGIC: u32 = 0x1b43_4cec;

/// LV2 kernel call numbers -> names, taken from RPCS3's syscall table (rpcs3/Emu/Cell/lv2/lv2.cpp)
const LV2_SYSCALLS: &str = include_str!("../assets/lv2_syscalls.tsv");

pub fn syscall_name(n: u32) -> Option<&'static str> {
    LV2_SYSCALLS.lines().find_map(|l| {
        let (k, v) = l.split_once('\t')?;
        (k.parse::<u32>().ok()? == n).then_some(v)
    })
}

fn rd<const N: usize>(d: &[u8], o: usize) -> [u8; N] {
    d.get(o..o + N).map(|b| b.try_into().unwrap()).unwrap_or([0; N])
}
fn u16be(d: &[u8], o: usize) -> u16 {
    u16::from_be_bytes(rd(d, o))
}
fn u32be(d: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(rd(d, o))
}
fn u64be(d: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(rd(d, o))
}
fn u16le(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(rd(d, o))
}
fn u32le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(rd(d, o))
}
fn put32(d: &mut [u8], o: usize, v: u32) {
    if let Some(b) = d.get_mut(o..o + 4) {
        b.copy_from_slice(&v.to_be_bytes());
    }
}
fn put64(d: &mut [u8], o: usize, v: u64) {
    if let Some(b) = d.get_mut(o..o + 8) {
        b.copy_from_slice(&v.to_be_bytes());
    }
}
fn cstr(d: &[u8], o: usize) -> String {
    d.get(o..).map(|s| String::from_utf8_lossy(&s[..s.iter().position(|&b| b == 0).unwrap_or(s.len()).min(256)]).into_owned()).unwrap_or_default()
}

#[derive(Clone, Debug)]
pub struct Phdr {
    pub kind: u32,
    pub flags: u32,
    pub offset: u64,
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
}

/// One row for the Ghidra pre-script. kind:
///   func     a named function          entry  a function start from the descriptor table
///   slot     an import's pointer slot  label  a named address
///   opd      a function descriptor     comment  a note above an instruction (name holds the text)
///   toc      the TOC value r2 holds    sys    an LV2 kernel call at that instruction (name = call)
pub struct Sym {
    pub addr: u64,
    pub name: String,
    pub kind: &'static str,
    pub lib: String,
}

pub struct Converted {
    pub elf: Vec<u8>,
    pub syms: Vec<Sym>,
    pub entry: u64,
    pub toc: u64,
    pub code_bytes: u64,
    pub imports: usize,
    pub named_imports: usize,
    pub libs: Vec<String>,
    pub kind: &'static str,
    pub functions: usize,
    pub syscalls: usize,
    pub sdk: String,
}

/// PRX library + NID -> name, from the open PS3 NID list (ps3.xml)
#[derive(Default)]
pub struct NidDb {
    by_lib: HashMap<(String, u32), String>,
    by_nid: HashMap<u32, String>,
}
impl NidDb {
    pub fn len(&self) -> usize {
        self.by_nid.len()
    }
    pub fn lookup(&self, lib: &str, nid: u32) -> Option<&str> {
        self.by_lib.get(&(lib.to_string(), nid)).or_else(|| self.by_nid.get(&nid)).map(|s| s.as_str())
    }
}

/// Parse ps3.xml: `<Group name="lib">` then `<Entry id="0x..." name="..."/>` lines
pub fn load_nids(path: &Path) -> NidDb {
    let mut db = NidDb::default();
    let Ok(text) = std::fs::read_to_string(path) else { return db };
    let mut lib = String::new();
    for l in text.lines().map(str::trim) {
        if let Some(r) = l.strip_prefix("<Group name=\"") {
            lib = r.split('"').next().unwrap_or("").to_string();
        } else if let Some(r) = l.strip_prefix("<Entry id=\"") {
            let Some((id, rest)) = r.split_once('"') else { continue };
            let Some((_, rest)) = rest.split_once("name=\"") else { continue };
            let Some((name, _)) = rest.split_once('"') else { continue };
            let Ok(nid) = u32::from_str_radix(id.trim_start_matches("0x").trim_start_matches("0X"), 16) else { continue };
            if !lib.is_empty() {
                db.by_lib.insert((lib.clone(), nid), name.to_string());
            }
            db.by_nid.entry(nid).or_insert_with(|| name.to_string());
        }
    }
    db
}

fn read_phdrs(e: &[u8], phoff: usize, phnum: usize) -> Vec<Phdr> {
    (0..phnum)
        .map(|i| {
            let o = phoff + i * 56;
            Phdr { kind: u32be(e, o), flags: u32be(e, o + 4), offset: u64be(e, o + 8), vaddr: u64be(e, o + 16), filesz: u64be(e, o + 32), memsz: u64be(e, o + 40) }
        })
        .collect()
}

/// What `unwrap_self` says about a file that can't be read: the UI shows the RPCS3 steps for it
pub const ENCRYPTED: &str = "ENCRYPTED: ";

/// Plain ELF as is; a debug / fake-signed SELF (plaintext segments) unwrapped into a plain ELF.
/// A retail SELF is encrypted: the error starts with ENCRYPTED so the UI can explain how to decrypt it.
pub fn unwrap_self(d: &[u8]) -> Result<Vec<u8>, String> {
    if d.len() >= 4 && d[0..4] == ELF_MAGIC {
        return Ok(d.to_vec());
    }
    if d.len() < 0x80 || d[0..4] != SCE_MAGIC {
        return Err("this isn't a PS3 executable (it has neither an ELF nor a SELF header)".into());
    }
    let encrypted = || format!("{ENCRYPTED}this EBOOT.BIN / SELF is encrypted. Decrypt it with RPCS3 first (Utilities > Decrypt PS3 Binaries), then add the EBOOT.elf it writes.");
    let key_rev = u16be(d, 0x08);
    let elf_off = u64be(d, 0x30) as usize;
    let phdr_off = u64be(d, 0x38) as usize;
    let seg_off = u64be(d, 0x48) as usize;
    if key_rev != 0x8000 || d.get(elf_off..elf_off + 4) != Some(&ELF_MAGIC[..]) {
        return Err(encrypted());
    }
    let phnum = u16be(d, elf_off + 0x38) as usize;
    let ph = read_phdrs(d, phdr_off, phnum);
    let end = ph.iter().map(|p| p.offset + p.filesz).max().unwrap_or(0).max(64 + phnum as u64 * 56) as usize;
    if end > 1 << 30 {
        return Err("the program headers describe an impossibly large ELF".into());
    }
    let mut out = vec![0u8; end];
    out[..64].copy_from_slice(&d[elf_off..elf_off + 64]);
    put64(&mut out, 0x20, 64);
    put64(&mut out, 0x28, 0); // no section headers in a SELF
    out[0x3c..0x40].fill(0);
    if let Some(src) = d.get(phdr_off..phdr_off + phnum * 56) {
        out[64..64 + phnum * 56].copy_from_slice(src);
    }
    for (i, p) in ph.iter().enumerate() {
        let si = seg_off + i * 32;
        let (off, size) = (u64be(d, si) as usize, u64be(d, si + 8) as usize);
        let (compressed, enc) = (u32be(d, si + 16), u32be(d, si + 28));
        if enc == 1 {
            return Err(encrypted());
        }
        if compressed == 2 {
            return Err(format!("{ENCRYPTED}this SELF has compressed segments. Decrypt it with RPCS3 (Utilities > Decrypt PS3 Binaries) to get a plain EBOOT.elf."));
        }
        let n = size.min(p.filesz as usize).min(d.len().saturating_sub(off));
        let dst = p.offset as usize;
        if p.filesz > 0 && dst + n <= out.len() {
            out[dst..dst + n].copy_from_slice(&d[off..off + n]);
        }
    }
    Ok(out)
}

struct Img<'a> {
    e: &'a [u8],
    ph: Vec<Phdr>,
}
impl Img<'_> {
    fn off(&self, va: u64, n: usize) -> Option<usize> {
        self.ph.iter().find(|p| p.kind == PT_LOAD && p.filesz > 0 && va >= p.vaddr && va + n as u64 <= p.vaddr + p.filesz).map(|p| (p.offset + va - p.vaddr) as usize)
    }
    fn w(&self, va: u64) -> Option<u32> {
        self.off(va, 4).map(|o| u32be(self.e, o))
    }
    fn is_code(&self, va: u64) -> bool {
        va % 4 == 0 && self.ph.iter().any(|p| p.kind == PT_LOAD && p.flags & 1 != 0 && va >= p.vaddr && va < p.vaddr + p.filesz)
    }
    fn code(&self) -> impl Iterator<Item = &Phdr> {
        self.ph.iter().filter(|p| p.kind == PT_LOAD && p.flags & 1 != 0 && p.filesz > 0)
    }
}

/// An import's library, name and pointer slot, before its stub code is found
struct Import {
    lib: String,
    name: String,
    named: bool,
    slot: u64,
}

/// Convert a decrypted PS3 PPU executable into a Ghidra-ready ELF and the symbol rows for the pre-script
pub fn convert(raw: &[u8], nids: &NidDb) -> Result<Converted, String> {
    let mut e = unwrap_self(raw)?;
    if e.len() < 64 || e[0..4] != ELF_MAGIC {
        return Err("the file is too small to be a PS3 executable".into());
    }
    let machine = u16be(&e, 0x12);
    if machine == EM_SPU {
        return Err("this is a Cell SPU program. The Studio decompiles the PPU (main processor) executable: add EBOOT.elf instead".into());
    }
    if e[4] != 2 || e[5] != 2 || machine != EM_PPC64 {
        return Err(format!("this isn't a 64-bit big-endian PowerPC executable (machine 0x{machine:x}), so it isn't PS3 PPU code"));
    }
    let kind = match u16be(&e, 0x10) {
        2 => "PPU executable",
        0xFFA4 => "PRX module",
        _ => "PPU program",
    };
    let phoff = u64be(&e, 0x20) as usize;
    let phnum = u16be(&e, 0x38) as usize;
    let img = Img { e: &e, ph: read_phdrs(&e, phoff, phnum) };

    // the entry point is a function descriptor { u32 code, u32 toc }; PRX modules have none
    let raw_entry = u64be(&e, 0x18);
    let (mut entry, mut toc) = (0u64, 0u64);
    if img.is_code(raw_entry) {
        entry = raw_entry;
    } else if let (Some(f), Some(t)) = (img.w(raw_entry), img.w(raw_entry + 4)) {
        if img.is_code(f as u64) {
            (entry, toc) = (f as u64, t as u64);
        }
    }

    let mut syms: Vec<Sym> = vec![];
    let mut libs: Vec<String> = vec![];
    let mut imports: Vec<Import> = vec![];
    let mut exports = 0;
    // address ranges of the PRX tables, used to name sections
    let mut marks: Vec<(u64, &'static str)> = vec![];

    if let Some(pp) = img.ph.iter().find(|p| p.kind == PT_PRX_PARAM).cloned() {
        marks.push((pp.vaddr, ".sys_proc_prx_param"));
        let po = pp.offset as usize;
        if u32be(&e, po + 4) == PRX_MAGIC {
            let (ent_s, ent_e) = (u32be(&e, po + 0x10) as u64, u32be(&e, po + 0x14) as u64);
            let (stub_s, stub_e) = (u32be(&e, po + 0x18) as u64, u32be(&e, po + 0x1c) as u64);
            marks.push((ent_s, ".lib.ent"));
            marks.push((stub_s, ".lib.stub"));
            // imports: one sceLibStub per library (size in its first byte)
            let mut cur = stub_s;
            while cur < stub_e {
                let Some(o) = img.off(cur, 0x2c) else { break };
                let size = (e[o] as u64).clamp(0x2c, 0x80);
                let (nf, nv) = (u16be(&e, o + 6) as usize, u16be(&e, o + 8) as usize);
                let lib = img.off(u32be(&e, o + 0x10) as u64, 1).map(|x| cstr(&e, x)).filter(|s| !s.is_empty()).unwrap_or_else(|| "unknown".into());
                let (fnid, ftab, vnid, vtab) = (u32be(&e, o + 0x14) as u64, u32be(&e, o + 0x18) as u64, u32be(&e, o + 0x1c) as u64, u32be(&e, o + 0x20) as u64);
                if !libs.contains(&lib) {
                    libs.push(lib.clone());
                }
                if nf > 0 {
                    marks.push((fnid, ".rodata.sceFNID"));
                    marks.push((ftab, ".data.sceFStub"));
                }
                for i in 0..nf.min(4096) {
                    let nid = img.w(fnid + 4 * i as u64).unwrap_or(0);
                    let found = nids.lookup(&lib, nid);
                    let name = found.map(str::to_string).unwrap_or_else(|| format!("{lib}_{nid:08X}"));
                    imports.push(Import { lib: lib.clone(), name, named: found.is_some(), slot: ftab + 4 * i as u64 });
                }
                for i in 0..nv.min(4096) {
                    let nid = img.w(vnid + 4 * i as u64).unwrap_or(0);
                    if let Some(va) = img.w(vtab + 4 * i as u64).filter(|&v| v != 0) {
                        let name = nids.lookup(&lib, nid).map(str::to_string).unwrap_or_else(|| format!("{lib}_var_{nid:08X}"));
                        syms.push(Sym { addr: va as u64, name, kind: "label", lib: lib.clone() });
                    }
                }
                cur += size;
            }
            // exports: one sceLibEnt per library; the address table holds function descriptors
            let mut cur = ent_s;
            while cur < ent_e {
                let Some(o) = img.off(cur, 0x1c) else { break };
                let size = (e[o] as u64).clamp(0x1c, 0x80);
                let nf = u16be(&e, o + 6) as usize;
                let lib = img.off(u32be(&e, o + 0x10) as u64, 1).map(|x| cstr(&e, x)).filter(|s| !s.is_empty()).unwrap_or_default();
                let (nidt, addt) = (u32be(&e, o + 0x14) as u64, u32be(&e, o + 0x18) as u64);
                for i in 0..nf.min(4096) {
                    let nid = img.w(nidt + 4 * i as u64).unwrap_or(0);
                    let Some(opd) = img.w(addt + 4 * i as u64) else { continue };
                    let f = img.w(opd as u64).map(|x| x as u64).filter(|&x| img.is_code(x)).unwrap_or(opd as u64);
                    if !img.is_code(f) {
                        continue;
                    }
                    let name = nids.lookup(&lib, nid).map(str::to_string).unwrap_or_else(|| format!("{}_{nid:08X}", if lib.is_empty() { "export" } else { &lib }));
                    syms.push(Sym { addr: f, name, kind: "func", lib: String::new() });
                    exports += 1;
                }
                cur += size;
            }
        }
    }
    if let Some(pp) = img.ph.iter().find(|p| p.kind == PT_PROC_PARAM) {
        marks.push((pp.vaddr, ".sys_proc_param"));
    }

    // import stubs: li r12,0 / oris r12,r12,HI / lwz r12,LO(r12) / std r2,40(r1) / lwz r0,0(r12) ... bctr
    // the HI:LO address is the import's slot, so each stub is matched to its import exactly
    let slot_of: HashMap<u64, usize> = imports.iter().enumerate().map(|(i, m)| (m.slot, i)).collect();
    let mut stub_at: Vec<Option<u64>> = vec![None; imports.len()];
    let mut sys_sites: Vec<(u64, u32)> = vec![];
    let mut code_bytes = 0u64;
    for p in img.code() {
        code_bytes += p.filesz;
        let o = p.offset as usize;
        let n = (p.filesz as usize / 4).saturating_sub(3);
        for k in 0..n {
            let at = |j: usize| u32be(&e, o + 4 * (k + j));
            let w = at(0);
            if w & 0xffff_0000 == 0x658c_0000 && at(1) & 0xffff_0000 == 0x818c_0000 {
                let slot = (((w & 0xffff) as u64) << 16).wrapping_add((at(1) & 0xffff) as i16 as i64 as u64) & 0xffff_ffff;
                if let Some(&i) = slot_of.get(&slot) {
                    let start = if k > 0 && u32be(&e, o + 4 * (k - 1)) == 0x3980_0000 { k - 1 } else { k };
                    stub_at[i].get_or_insert(p.vaddr + 4 * start as u64);
                }
            }
            // li r11,N then sc: a direct LV2 kernel call
            if w & 0xffff_0000 == 0x3960_0000 && (w & 0xffff) < 1024 {
                for j in 1..=3 {
                    if at(j) == 0x4400_0002 {
                        sys_sites.push((p.vaddr + 4 * (k + j) as u64, w & 0xffff));
                        break;
                    }
                }
            }
        }
    }
    let mut named = 0;
    let mut stubs = 0;
    for (m, s) in imports.iter().zip(&stub_at) {
        named += m.named as usize;
        // older SDKs: the slot's first value points at the stub
        let s = s.or_else(|| img.w(m.slot).map(|x| x as u64).filter(|&x| img.is_code(x)));
        if let Some(a) = s {
            syms.push(Sym { addr: a, name: m.name.clone(), kind: "func", lib: m.lib.clone() });
            stubs += 1;
        }
        syms.push(Sym { addr: m.slot, name: format!("__imp_{}", m.name), kind: "slot", lib: m.lib.clone() });
    }
    if stubs > 0 {
        if let Some(a) = stub_at.iter().flatten().min() {
            marks.push((*a, ".sceStub.text"));
        }
    }

    // every function has a descriptor { u32 code, u32 toc } in .opd: that table lists the functions
    // exactly, and says which TOC each one uses (big games have several, so r2 differs per function)
    let data_va = |t: u64| img.ph.iter().any(|p| p.kind == PT_LOAD && p.flags & 1 == 0 && t >= p.vaddr && t < p.vaddr + p.memsz.max(p.filesz) + 0x8000);
    let valid = |va: u64| -> Option<(u64, u64)> {
        let (f, t) = (img.w(va)? as u64, img.w(va + 4)? as u64);
        (img.is_code(f) && data_va(t)).then_some((f, t))
    };
    // the run of descriptors around the entry's one; a PRX has no entry descriptor, so take the longest run
    let mut run: Option<(u64, u64)> = None;
    if entry != 0 && raw_entry != entry && valid(raw_entry).is_some() {
        let (mut lo, mut hi) = (raw_entry, raw_entry);
        while lo >= 8 && valid(lo - 8).is_some() {
            lo -= 8;
        }
        while valid(hi + 8).is_some() {
            hi += 8;
        }
        run = Some((lo, hi));
    } else {
        for p in img.ph.iter().filter(|p| p.kind == PT_LOAD && p.flags & 1 == 0 && p.filesz >= 8) {
            let mut va = p.vaddr;
            while va + 8 <= p.vaddr + p.filesz {
                if valid(va).is_some() {
                    let lo = va;
                    while va + 8 <= p.vaddr + p.filesz && valid(va).is_some() {
                        va += 8;
                    }
                    if run.map_or(true, |(a, b)| va - 8 - lo > b - a) {
                        run = Some((lo, va - 8));
                    }
                } else {
                    va += 4;
                }
            }
        }
        if run.is_some_and(|(a, b)| (b - a) / 8 < 3) {
            run = None;
        }
    }
    let mut toc_of: std::collections::BTreeMap<u64, u64> = std::collections::BTreeMap::new();
    let mut tocs: HashMap<u64, usize> = HashMap::new();
    if let Some((lo, hi)) = run {
        marks.push((lo, ".opd"));
        let mut va = lo;
        while va <= hi {
            if let Some((f, t)) = valid(va) {
                toc_of.entry(f).or_insert(t);
                *tocs.entry(t).or_default() += 1;
                syms.push(Sym { addr: va, name: String::new(), kind: "opd", lib: String::new() });
            }
            va += 8;
        }
    }
    if toc == 0 {
        toc = tocs.iter().max_by_key(|(_, &n)| n).map(|(&t, _)| t).unwrap_or(0);
    }
    // the main TOC first, then the others: TOC_2, TOC_3...
    let mut other: Vec<u64> = tocs.keys().copied().filter(|&t| t != toc).collect();
    other.sort();
    if toc != 0 {
        syms.push(Sym { addr: toc, name: "TOC".into(), kind: "toc", lib: String::new() });
        marks.push((toc.saturating_sub(0x8000), ".toc"));
    }
    for (i, t) in other.iter().enumerate() {
        syms.push(Sym { addr: *t, name: format!("TOC_{}", i + 2), kind: "label", lib: String::new() });
    }
    // r2 for each stretch of code: from a function's start to the next one's, merged where equal
    if !other.is_empty() {
        let code_end = img.code().map(|p| p.vaddr + p.filesz).max().unwrap_or(0);
        let v: Vec<(u64, u64)> = toc_of.iter().map(|(&f, &t)| (f, t)).collect();
        let mut i = 0;
        while i < v.len() {
            let (start, t) = v[i];
            let mut j = i + 1;
            while j < v.len() && v[j].1 == t {
                j += 1;
            }
            let end = if j < v.len() { v[j].0 } else { code_end };
            if t != toc {
                syms.push(Sym { addr: start, name: format!("0x{:x}", end - 1), kind: "r2", lib: format!("0x{t:x}") });
            }
            i = j;
        }
    }
    let mut starts: BTreeSet<u64> = toc_of.keys().copied().collect();
    if entry != 0 {
        syms.push(Sym { addr: entry, name: "_start".into(), kind: "func", lib: String::new() });
        starts.insert(entry);
    }
    let named_at: BTreeSet<u64> = syms.iter().filter(|s| s.kind == "func").map(|s| s.addr).collect();
    let functions = starts.len();
    for &a in &starts {
        if !named_at.contains(&a) {
            syms.push(Sym { addr: a, name: String::new(), kind: "entry", lib: String::new() });
        }
    }

    // LV2 kernel calls: a function that is only `li r11,N; sc; blr` gets the call's name,
    // and every other call site gets a note with it (the decompiler prints it above the line)
    let syscalls = sys_sites.len();
    for &(sc, n) in &sys_sites {
        let name = syscall_name(n).map(str::to_string).unwrap_or_else(|| format!("syscall_{n}"));
        if starts.contains(&(sc - 4)) && !named_at.contains(&(sc - 4)) && img.w(sc + 4) == Some(0x4e80_0020) {
            syms.push(Sym { addr: sc - 4, name: name.clone(), kind: "func", lib: String::new() });
        }
        syms.push(Sym { addr: sc, name, kind: "sys", lib: String::new() });
    }

    let sdk = img.ph.iter().find(|p| p.kind == PT_PROC_PARAM).and_then(|p| {
        let o = p.offset as usize;
        (p.filesz >= 0x14 && u32be(&e, o + 4) == 0x13bc_c5f6).then(|| {
            let v = u32be(&e, o + 0x0c);
            format!("{:x}.{:03x}", v >> 16, (v & 0xffff) >> 4)
        })
    }).unwrap_or_default();
    drop(img);
    // the ELF Ghidra loads: plain System V, executable type, entry at the code; keep LOAD and TLS only
    e[7] = 0;
    e[0x10..0x12].copy_from_slice(&2u16.to_be_bytes());
    put64(&mut e, 0x18, entry);
    for i in 0..phnum {
        let o = phoff + i * 56;
        let k = u32be(&e, o);
        if (k != PT_LOAD && k != PT_TLS) || u64be(&e, o + 40) == 0 {
            put32(&mut e, o, 0);
        }
    }
    name_sections(&mut e, &marks, entry);

    libs.sort();
    let imports_n = imports.len();
    let _ = exports;
    Ok(Converted { elf: e, syms, entry, toc, code_bytes, imports: imports_n, named_imports: named, libs, kind, functions, syscalls, sdk })
}

/// Decrypted PS3 ELFs keep their section headers but not the names: give them the usual ones,
/// so Ghidra's memory map reads .text / .rodata / .data / .opd / .toc / .bss.
fn name_sections(e: &mut Vec<u8>, marks: &[(u64, &'static str)], entry: u64) {
    let shoff = u64be(e, 0x28) as usize;
    let (shnum, shstrndx) = (u16be(e, 0x3c) as usize, u16be(e, 0x3e) as usize);
    if shoff == 0 || shnum == 0 || shstrndx >= shnum || shoff + shnum * 64 > e.len() {
        return;
    }
    let sh = |e: &[u8], i: usize, f: usize| -> u64 {
        let o = shoff + i * 64;
        match f {
            0 => u32be(e, o) as u64,      // name
            1 => u32be(e, o + 4) as u64,  // type
            2 => u64be(e, o + 8),         // flags
            3 => u64be(e, o + 16),        // addr
            _ => u64be(e, o + 32),        // size
        }
    };
    // leave files whose sections already have names alone
    let str_off = u64be(e, shoff + shstrndx * 64 + 24) as usize;
    if (1..shnum).any(|i| sh(e, i, 0) != 0 && !cstr(e, str_off + sh(e, i, 0) as usize).is_empty()) {
        return;
    }
    let biggest_text = (0..shnum).filter(|&i| sh(e, i, 2) & 4 != 0).max_by_key(|&i| sh(e, i, 4));
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut names: Vec<String> = vec![String::new(); shnum];
    for i in 1..shnum {
        let (ty, fl, addr, size) = (sh(e, i, 1), sh(e, i, 2), sh(e, i, 3), sh(e, i, 4));
        let inside = |a: u64| a >= addr && a < addr + size.max(1);
        let base: String = if i == shstrndx {
            ".shstrtab".into()
        } else if let Some((_, n)) = marks.iter().find(|(a, _)| *a != 0 && inside(*a) && fl & 2 != 0) {
            n.to_string()
        } else if fl & 0x400 != 0 {
            if ty == 8 { ".tbss".into() } else { ".tdata".into() }
        } else if ty == 8 {
            ".bss".into()
        } else if fl & 4 != 0 {
            match biggest_text {
                Some(b) if b == i => ".text".into(),
                Some(b) if i < b => ".init".into(),
                _ if inside(entry) => ".text".into(),
                _ => ".fini".into(),
            }
        } else if fl & 2 == 0 {
            ".comment".into()
        } else if fl & 1 != 0 {
            ".data".into()
        } else {
            ".rodata".into()
        };
        let k = used.entry(base.clone()).or_default();
        names[i] = if *k == 0 { base.clone() } else { format!("{base}.{k}") };
        *k += 1;
    }
    let mut tab = vec![0u8];
    let mut at = vec![0u32; shnum];
    for i in 1..shnum {
        at[i] = tab.len() as u32;
        tab.extend_from_slice(names[i].as_bytes());
        tab.push(0);
    }
    let new_off = e.len();
    e.extend_from_slice(&tab);
    for i in 1..shnum {
        put32(e, shoff + i * 64, at[i]);
    }
    let so = shoff + shstrndx * 64;
    put64(e, so + 24, new_off as u64);
    put64(e, so + 32, tab.len() as u64);
}

pub struct Sfo {
    pub title: String,
    pub id: String,
    pub version: String,
}

/// PARAM.SFO (`\0PSF`, little-endian)
pub fn parse_sfo(d: &[u8]) -> Option<Sfo> {
    if d.len() < 20 || &d[0..4] != b"\0PSF" {
        return None;
    }
    let (keys, data, n) = (u32le(d, 8) as usize, u32le(d, 12) as usize, u32le(d, 16) as usize);
    let mut s = Sfo { title: String::new(), id: String::new(), version: String::new() };
    for i in 0..n.min(512) {
        let o = 20 + i * 16;
        let key = cstr(d, keys + u16le(d, o) as usize);
        let (len, off) = (u32le(d, o + 4) as usize, u32le(d, o + 12) as usize);
        let Some(raw) = d.get(data + off..data + off + len) else { continue };
        let v = String::from_utf8_lossy(raw).trim_end_matches('\0').replace('\n', " ").trim().to_string();
        match key.as_str() {
            "TITLE" => s.title = v,
            "TITLE_ID" => s.id = v,
            "APP_VER" => s.version = v,
            "VERSION" if s.version.is_empty() => s.version = v,
            _ => {}
        }
    }
    Some(s)
}

/// Whether the Studio can't read this EBOOT.BIN / SELF as it is (anything but a plain ELF or a debug SELF):
/// RPCS3's "Decrypt PS3 Binaries" makes a readable copy
pub fn is_encrypted(path: &Path) -> bool {
    let mut h = [0u8; 0x40];
    use std::io::Read;
    let ok = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut h)).is_ok();
    !(ok && (h[0..4] == ELF_MAGIC || (h[0..4] == SCE_MAGIC && u16be(&h, 8) == 0x8000)))
}
