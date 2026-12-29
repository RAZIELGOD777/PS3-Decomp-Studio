//! Build from source: compiles the decompiled C in decomp/src (with the user's own edits) into build-source/game.a.
//! Ghidra's C isn't written for a compiler, so a cleaned-up copy is compiled: same lines, so messages point into the
//! user's files. Functions the compiler still refuses are left out and listed in build-source/report.txt.
//! The result is a library of compiled functions, not a game: nothing in it replaces the PS3's system or graphics chip.

use crate::convert::{bytes_type_cpp, helper_sizes, is_global, lex, sources, C_KEYWORDS, T, TYPES};
use crate::jobs::{self, Cancel, Kind, Msg};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

/// 32-bit pointers and 64-bit registers, like the PS3's PowerPC programs
const TARGET: &str = "--target=x86_64-unknown-linux-gnux32";
const FLAGS: &[&str] = &["-std=gnu17", "-O1", "-ffreestanding", "-fno-builtin", "-fno-strict-aliasing", "-fwrapv", "-w", "-Wno-error=int-conversion", "-Wno-error=incompatible-pointer-types", "-Wno-error=incompatible-function-pointer-types", "-Wno-error=return-mismatch", "-Wno-parentheses", "-Wno-error=implicit-function-declaration", "-ferror-limit=0", "-fno-caret-diagnostics", "-fno-color-diagnostics"];

fn say(tx: &Sender<Msg>, s: impl Into<String>, k: Kind) {
    let _ = tx.send(Msg::Line(s.into(), k));
}

pub fn dir(p: &Path) -> PathBuf {
    p.join("build-source")
}
pub fn report(p: &Path) -> PathBuf {
    dir(p).join("report.txt")
}
/// "13900 of 14786 functions" from the last build
pub fn summary(p: &Path) -> Option<String> {
    use std::io::BufRead;
    let l = std::io::BufReader::new(std::fs::File::open(report(p)).ok()?).lines().next()?.ok()?;
    l.strip_prefix("Compiled: ").map(str::to_string)
}

/// One function of a source file: its lines there, and its name
struct Func {
    name: String,
    first: usize,
    last: usize,
}
struct Unit {
    file: PathBuf,
    name: String,
    /// the cleaned-up text, one entry per line of the original
    lines: Vec<String>,
    funcs: Vec<Func>,
    /// the user's text, and the functions that got the second, harder clean-up
    src: Vec<String>,
    hard: BTreeSet<usize>,
    /// left out: index into funcs → first message
    out: BTreeMap<usize, (usize, String)>,
}

fn p(s: &str) -> T {
    T::Punct(s.into())
}
fn solid(t: &T) -> bool {
    !matches!(t, T::Space(_) | T::Comment(_))
}
fn text(t: &T) -> &str {
    match t {
        T::Id(s) | T::Num(s) | T::Str(s) | T::Chr(s) | T::Punct(s) | T::Comment(s) | T::Space(s) => s,
    }
}
fn number(t: Option<&T>) -> Option<usize> {
    match t {
        Some(T::Num(n)) => n.strip_prefix("0x").map(|h| usize::from_str_radix(h, 16).ok()).unwrap_or_else(|| n.parse().ok()),
        _ => None,
    }
}
/// "_4_2_": 2 bytes at offset 4
fn part(name: &str) -> Option<(usize, usize)> {
    let (a, b) = name.strip_prefix('_')?.strip_suffix('_')?.split_once('_')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}
fn wide(n: usize) -> &'static str {
    if n > 8 { "undefined16" } else { "undefined8" }
}

/// Where the expression starts that ends at the end of `out`: name, name[i], (…), a.b, a->b
fn base_start(out: &[String]) -> Option<usize> {
    let blank = |s: &String| s.trim().is_empty();
    let mut i = out.len();
    loop {
        while i > 0 && blank(&out[i - 1]) {
            i -= 1;
        }
        // a chain of (…) and […], then a name
        let mut any = false;
        while i > 0 && matches!(out[i - 1].as_str(), ")" | "]") {
            let mut depth = 0i32;
            while i > 0 {
                i -= 1;
                match out[i].as_str() {
                    ")" | "]" => depth += 1,
                    "(" | "[" => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
            }
            any = true;
        }
        if i > 0 && out[i - 1].bytes().next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') && !C_KEYWORDS.contains(&out[i - 1].as_str()) {
            i -= 1;
            any = true;
        }
        if !any {
            return None;
        }
        if i > 0 && matches!(out[i - 1].as_str(), "." | "->") {
            i -= 1;
            continue;
        }
        return Some(i);
    }
}

/// Where the operand of a cast ends (the token after it): unary signs and casts, a name or (…), then [..] (..) .x ->x
fn operand_end(t: &[T], next: &dyn Fn(usize) -> usize, mut i: usize) -> usize {
    let close = |mut i: usize| {
        let mut d = 0;
        while let Some(x) = t.get(i) {
            match x {
                T::Punct(s) if s == "(" || s == "[" => d += 1,
                T::Punct(s) if s == ")" || s == "]" => d -= 1,
                _ => {}
            }
            if d == 0 {
                break;
            }
            i = next(i);
        }
        i
    };
    loop {
        match t.get(i) {
            Some(T::Punct(s)) if ["-", "*", "&", "!", "~"].contains(&s.as_str()) => i = next(i),
            Some(T::Punct(s)) if s == "(" => {
                let e = close(i);
                let n = next(e);
                // "(…)" followed by another operand was a cast
                match t.get(n) {
                    Some(T::Id(_) | T::Num(_)) => i = n,
                    Some(T::Punct(s)) if s == "(" && is_cast(t, next, i) => i = n,
                    Some(T::Punct(s)) if (s == "*" || s == "&" || s == "-") && is_cast(t, next, i) => i = n,
                    _ => {
                        i = e;
                        break;
                    }
                }
            }
            _ => break,
        }
    }
    let mut last = i;
    loop {
        let n = next(last);
        match t.get(n) {
            Some(T::Punct(s)) if s == "[" || s == "(" => last = close(n),
            Some(T::Punct(s)) if s == "." || s == "->" => last = next(n),
            _ => break,
        }
    }
    (last + 1).min(t.len())
}

/// "(uint *)", "(float)": brackets with only type words and stars in them
fn is_cast(t: &[T], next: &dyn Fn(usize) -> usize, open: usize) -> bool {
    let mut i = next(open);
    if !matches!(t.get(i), Some(T::Id(n)) if TYPES.iter().any(|x| x.0 == n) || ["int", "char", "short", "long", "float", "double", "bool", "unsigned", "signed"].contains(&n.as_str())) {
        return false;
    }
    while matches!(t.get(i), Some(T::Id(_))) || t.get(i) == Some(&p("*")) {
        i = next(i);
    }
    t.get(i) == Some(&p(")"))
}

/// Names with a template in them, "PTR_s_vector<T>_too_long_018c8e3c", as one word. Ghidra puts spaces around real < and >.
fn join_names(t: Vec<T>) -> Vec<T> {
    let mut v: Vec<T> = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if let (Some(T::Id(a)), T::Punct(o), Some(T::Id(b)), Some(T::Punct(c)), Some(T::Id(d))) = (v.last(), &t[i], t.get(i + 1), t.get(i + 2), t.get(i + 3)) {
            if o == "<" && c == ">" {
                let one = format!("{a}_{b}_{d}");
                *v.last_mut().unwrap() = T::Id(one);
                i += 4;
                continue;
            }
        }
        v.push(t[i].clone());
        i += 1;
    }
    v
}

/// Rewrites one function for the compiler. Line breaks stay where they are. `hard`: the compiler refused it once, so
/// casts between numbers and pointers and whole byte arrays are spelled out too.
fn clean(src: &str, known: &HashSet<String>, hard: bool) -> String {
    let t = join_names(lex(src));
    let next = |mut i: usize| {
        i += 1;
        while i < t.len() && !solid(&t[i]) {
            i += 1;
        }
        i
    };
    let byte = |i: usize| matches!(t.get(i), Some(T::Id(s)) if s == "undefined1" || s == "undefined" || s == "byte");
    // registers Ghidra declares as byte arrays but uses as numbers: "undefined1 auVar1 [16];", "undefined1 (*pauVar1) [16];"
    let mut regs: HashSet<String> = HashSet::new();
    let mut ptrs: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::with_capacity(t.len());
    let mut depth = 0i32;
    // open "[" of a register's byte: closed as the end of PART(…)
    let mut sq: Vec<bool> = vec![];
    let mut i = 0;
    // ends of F32( and the like: token index
    let mut ends: Vec<usize> = vec![];
    // byte arrays of 16 bytes, used as one value
    let mut arrays: HashMap<String, usize> = HashMap::new();
    let blanks = |a: usize, b: usize| -> String { t[a..b].iter().filter(|x| !solid(x)).map(text).collect() };
    while i < t.len() {
        while ends.last().is_some_and(|e| *e <= i) {
            ends.pop();
            out.push(")".into());
        }
        let tk = &t[i];
        match tk {
            T::Punct(s) if hard && s == "(" && depth > 0 && is_cast(&t, &next, i) => {
                let before = out.iter().rev().find(|x| !x.trim().is_empty()).cloned().unwrap_or_default();
                let a = next(i);
                let mut e = a;
                while t.get(e) != Some(&p(")")) {
                    e = next(e);
                }
                let star = (a..e).any(|k| t[k] == p("*"));
                let real = matches!(&t[a], T::Id(n) if n == "float" || n == "double");
                out.push("(".into());
                if before != "sizeof" && (star || real) {
                    // the type itself goes through the usual rules
                    let ty: String = t[a..e].iter().map(text).collect();
                    out.push(clean(&ty, known, false));
                    out.push(")".into());
                    out.push(if star { "ADDRESS" } else { "REAL" }.into());
                    out.push("(".into());
                    ends.push(operand_end(&t, &next, next(e)));
                    i = e + 1;
                    continue;
                }
            }
            T::Id(s) if hard && arrays.contains_key(s) && matches!(t.get(next(i)), Some(T::Punct(o)) if ["=", "<<", ">>", "&", "|", "^", "."].contains(&o.as_str())) => {
                out.push(format!("WHOLE_{}({s})", arrays[s]));
            }
            T::Id(_) if byte(i) => {
                let a = next(i);
                if hard {
                    if let (Some(T::Id(v)), Some(n)) = (t.get(a), number(t.get(next(next(a))))) {
                        if t.get(next(a)) == Some(&p("[")) && [2, 4, 8, 16].contains(&n) && !v.starts_with("auVar") {
                            arrays.insert(v.clone(), n);
                        }
                    }
                }
                let (b, c) = (next(a), next(next(a)));
                // a cast or a result: undefined1 [16]
                if t.get(a) == Some(&p("[")) && t.get(c) == Some(&p("]")) {
                    if let Some(n) = number(t.get(b)) {
                        out.push(wide(n).into());
                        out.push(blanks(i, c));
                        i = c + 1;
                        continue;
                    }
                }
                // undefined1 (*) [16]   undefined1 (*pauVar1) [16]
                if t.get(a) == Some(&p("(")) && t.get(b) == Some(&p("*")) {
                    let mut e = b;
                    while t.get(e) == Some(&p("*")) {
                        e = next(e);
                    }
                    let name = if let Some(T::Id(n)) = t.get(e) { let n = n.clone(); e = next(e); Some(n) } else { None };
                    let (o, n, z) = (next(e), next(next(e)), next(next(next(e))));
                    if t.get(e) == Some(&p(")")) && t.get(o) == Some(&p("[")) && t.get(z) == Some(&p("]")) {
                        if let Some(n) = number(t.get(n)) {
                            out.push(wide(n).into());
                            out.push(" ".into());
                            out.push(blanks(i, a));
                            out.extend(t[a + 1..e].iter().map(|x| text(x).to_string()));
                            out.push(blanks(e, z));
                            ptrs.extend(name);
                            i = z + 1;
                            continue;
                        }
                    }
                }
                // undefined1 auVar1 [16];
                if let (Some(T::Id(v)), Some(n)) = (t.get(a), number(t.get(next(next(a))))) {
                    let z = next(next(next(a)));
                    if v.starts_with("auVar") && t.get(b) == Some(&p("[")) && t.get(z) == Some(&p("]")) && n <= 16 {
                        regs.insert(v.clone());
                        out.push(format!("{} {v}", wide(n)));
                        out.push(blanks(i, z));
                        i = z + 1;
                        continue;
                    }
                }
                out.push(text(tk).into());
            }
            // the PS3's long has 64 bits
            T::Id(s) if s == "long" => {
                let double = matches!(t.get(next(i)), Some(T::Id(n)) if n == "long" || n == "double") || out.iter().rev().find(|x| !x.trim().is_empty()).is_some_and(|x| x == "long" || x == "unsigned");
                out.push(if double { "long" } else { "longlong" }.into());
            }
            // calls go through a declaration that takes any arguments: Ghidra's guesses differ between caller and function
            T::Id(s) if depth > 0 && known.contains(s) => out.push(format!("{s}__f")),
            T::Id(s) if depth > 0 && s.starts_with('_') && part(s).is_some() && out.last().is_some_and(|x| x == ".") => {
                let (off, n) = part(s).unwrap();
                out.pop();
                match base_start(&out) {
                    Some(b) => {
                        out.insert(b, "PART(".into());
                        out.push(format!(",{off},{n}"));
                        out.push(")".into());
                        // for a second part of this one the pieces have to be one expression
                        let one: String = out.drain(b..).collect();
                        out.push(one);
                    }
                    None => out.push(format!(".{s}")),
                }
            }
            T::Punct(s) => {
                match s.as_str() {
                    "{" => depth += 1,
                    "}" => depth -= 1,
                    _ => {}
                }
                if s == "[" {
                    // auVar1[3], (*pauVar1)[3]: a byte of a register
                    let b = base_start(&out);
                    let of_reg = b.is_some_and(|b| {
                        let e: String = out[b..].concat().chars().filter(|c| !c.is_whitespace()).collect();
                        regs.contains(&e) || e.strip_prefix("(*").and_then(|x| x.strip_suffix(')')).is_some_and(|x| ptrs.contains(x))
                    });
                    sq.push(of_reg);
                    if of_reg {
                        out.insert(b.unwrap(), "PART(".into());
                        out.push(",(".into());
                    } else {
                        out.push("[".into());
                    }
                } else if s == "]" {
                    out.push(if sq.pop() == Some(true) { "),1)" } else { "]" }.into());
                } else if s == "::" {
                    out.push("__".into());
                } else {
                    out.push(s.clone());
                }
            }
            _ => out.push(text(tk).into()),
        }
        i += 1;
    }
    out.extend(ends.iter().map(|_| ")".to_string()));
    out.concat()
}

/// "// NAME @ 0x00010200  (44 bytes)" stands above every function
fn title(l: &str) -> Option<&str> {
    let (n, r) = l.strip_prefix("// ")?.split_once(" @ 0x")?;
    (r.contains(" bytes)")).then_some(n.trim())
}

/// A function's text as exactly `n` lines, so that no other function moves
fn same_lines(body: String, n: usize) -> Vec<String> {
    let mut v: Vec<String> = body.split('\n').map(str::to_string).collect();
    if v.len() > n {
        let rest = v.split_off(n - 1).join(" ");
        v.push(rest);
    }
    v.resize(n, String::new());
    v
}

fn read_unit(f: &Path, known: &HashSet<String>) -> Result<Unit, String> {
    let s = String::from_utf8_lossy(&std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?).replace("\r\n", "\n");
    let src: Vec<&str> = s.split('\n').collect();
    let mut starts: Vec<usize> = src.iter().enumerate().filter(|(_, l)| title(l).is_some()).map(|(i, _)| i).collect();
    let mut lines: Vec<String> = src[..starts.first().copied().unwrap_or(src.len())].iter().map(|l| if l.contains("game.h") { String::new() } else { l.to_string() }).collect();
    let mut funcs = vec![];
    starts.push(src.len());
    for w in starts.windows(2) {
        lines.extend(same_lines(clean(&src[w[0]..w[1]].join("\n"), known, false), w[1] - w[0]));
        funcs.push(Func { name: title(src[w[0]]).unwrap().to_string(), first: w[0], last: w[1] });
    }
    Ok(Unit { file: f.to_path_buf(), name: f.file_stem().unwrap_or_default().to_string_lossy().into_owned(), lines, funcs, src: src.iter().map(|l| l.to_string()).collect(), hard: BTreeSet::new(), out: BTreeMap::new() })
}

/// name → result type, from decomp/game.h
fn functions(dir: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(dir.join("decomp/game.h")).unwrap_or_default().lines().filter(|l| l.ends_with(");") && !l.starts_with("//")).filter_map(|l| {
        let head = l[..l.find('(')?].trim_end();
        let at = head.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
        let ret = clean(head[..at].trim(), &HashSet::new(), false);
        let ret = ret.trim();
        // callers use the result even where Ghidra found none
        Some((head[at..].to_string(), if ret.is_empty() || ret == "void" { "undefined8".into() } else { ret.to_string() }))
    }).collect()
}

/// a name's type from Ghidra's first letters: iRam…, puRam…, fRam…
fn guess(name: &str) -> &'static str {
    let n = name.trim_start_matches('_');
    let kind: String = n.chars().take_while(|c| c.is_ascii_lowercase()).collect();
    match kind.as_str() {
        "i" => "int",
        "u" => "uint",
        "f" => "float",
        "d" => "double",
        "c" => "char",
        "s" => "short",
        "b" => "byte",
        "l" => "longlong",
        "au" => "undefined16",
        k if k.starts_with('p') && k.len() <= 3 => "undefined1 *",
        _ => "undefined8",
    }
}

fn header(units: &[Unit], funcs: &HashMap<String, String>, extra: &BTreeSet<String>) -> String {
    let mut called: BTreeSet<&str> = BTreeSet::new();
    let mut helpers: BTreeSet<&str> = BTreeSet::new();
    // global → used as a value, indexed, pointed through (*DAT_…)
    let mut globals: BTreeMap<&str, (bool, bool, bool)> = BTreeMap::new();
    let toks: Vec<Vec<T>> = units.iter().map(|u| lex(&u.lines.join("\n")).into_iter().filter(solid).collect()).collect();
    for t in &toks {
        for (i, tk) in t.iter().enumerate() {
            let T::Id(n) = tk else { continue };
            let prev = i.checked_sub(1).and_then(|k| t.get(k));
            if ["PART", "REAL", "ADDRESS"].contains(&n.as_str()) || n.starts_with("WHOLE_") || n.ends_with("__f") || funcs.contains_key(n) || prev == Some(&p(".")) || prev == Some(&p("->")) {
                continue;
            }
            let call = t.get(i + 1) == Some(&p("("));
            if helper_sizes(n).is_some() {
                helpers.insert(n);
            } else if call && !C_KEYWORDS.contains(&n.as_str()) && !TYPES.iter().any(|x| x.0 == n) && !["int", "char", "short", "float", "double", "bool"].contains(&n.as_str()) {
                called.insert(n);
            } else if is_global(n) {
                let g = globals.entry(n).or_default();
                let index = t.get(i + 1) == Some(&p("["));
                g.1 |= index;
                g.0 |= !index && prev != Some(&p("&"));
                // "*x" after an operator is a pointer, after a value it's a multiplication
                let before = i.checked_sub(2).and_then(|k| t.get(k));
                g.2 |= prev == Some(&p("*")) && matches!(before, Some(T::Punct(b)) if b != ")" && b != "]");
            }
        }
    }
    let mut h = String::from("// Written by the PS3 Decomp Studio for \"Build from source\". It is written again at every build.\n#pragma once\n\n");
    for (g, c, _) in TYPES {
        let _ = match *g {
            "code" => writeln!(h, "typedef undefined8 code();"),
            _ => writeln!(h, "typedef {c} {g};"),
        };
    }
    h.push_str("typedef unsigned char bool;\n#define true 1\n#define false 0\n#define NULL 0\n");
    for s in ["sockaddr", "hostent", "in_addr", "timeval", "tm"] {
        let _ = writeln!(h, "typedef struct {s} {{ char *h_name; char **h_aliases; int h_addrtype; int h_length; char **h_addr_list; unsigned short sa_family; char sa_data[14]; }} {s};");
    }
    h.push_str("\n// PART(x, offset, size): Ghidra's x._offset_size_, counted from the high end as on the PS3\n");
    for n in 1..=16 {
        let _ = writeln!(h, "typedef {} PART_{n};", bytes_type_cpp(n));
    }
    h.push_str("#define PART(x, o, s) (*(PART_##s *)((char *)&(x) + sizeof(x) - (o) - (s)))\n\n\
// casts Ghidra writes between numbers and pointers: the bits stay the same\n\
#define IS_POINTER(v) (__builtin_classify_type(v) == 5)\n#define IS_REAL(v) (__builtin_classify_type(v) == 8)\n\
static inline float REAL_BITS(undefined4 x) { union { undefined4 i; float f; } u = { x }; return u.f; }\n\
static inline undefined4 BITS_REAL(float x) { union { float f; undefined4 i; } u = { x }; return u.i; }\n\
#define REAL(x) ({ __auto_type _v = (x); __builtin_choose_expr(IS_POINTER(_v), REAL_BITS((undefined4)_v), __builtin_choose_expr(IS_POINTER(_v), 0, _v)); })\n\
#define ADDRESS(x) ({ __auto_type _v = (x); __builtin_choose_expr(IS_REAL(_v), BITS_REAL(__builtin_choose_expr(IS_REAL(_v), _v, 0)), _v); })\n\
// a whole byte array as one number\n#define WHOLE_2(x) (*(undefined2 *)(x))\n#define WHOLE_4(x) (*(undefined4 *)(x))\n#define WHOLE_8(x) (*(undefined8 *)(x))\n#define WHOLE_16(x) (*(undefined16 *)(x))\n\n\
// Ghidra's helper operations (sizes in bytes)\n");
    for name in helpers {
        let (kind, a, b) = helper_sizes(name).unwrap();
        let (ta, tb, tab) = (bytes_type_cpp(a), bytes_type_cpp(b), bytes_type_cpp(a + b));
        let signed = |n: usize| match n { 1 => "signed char", 2 => "short", 3 | 4 => "int", 5..=8 => "long long", _ => "__int128" };
        let _ = match kind {
            "CONCAT" if a + b <= 16 => writeln!(h, "static inline {tab} {name}({ta} hi, {tb} lo) {{ return (({tab})hi << {}) | ({tab})lo; }}", b * 8),
            "CONCAT" => writeln!(h, "undefined16 {name}();"),
            // of addresses as well as numbers
            "ZEXT" => writeln!(h, "#define {name}(x) (({tb})({ta})(x))"),
            "SEXT" => writeln!(h, "#define {name}(x) (({})({})(x))", signed(b), signed(a)),
            _ => writeln!(h, "#define {name}(x, o) (({tb})(({ta})(x) >> ((o) * 8)))"),
        };
    }
    for (n, bits) in [("1", 8), ("2", 16), ("4", 32), ("8", 64)] {
        let (u, s) = (format!("PART_{n}"), match bits { 8 => "signed char", 16 => "short", 32 => "int", _ => "long long" });
        let _ = writeln!(h, "#define CARRY{n}(a, b) (({u})(({u})(a) + ({u})(b)) < ({u})(a))\nstatic inline bool SCARRY{n}({s} a, {s} b) {{ {s} r; return __builtin_add_overflow(a, b, &r); }}\nstatic inline bool SBORROW{n}({s} a, {s} b) {{ {s} r; return __builtin_sub_overflow(a, b, &r); }}");
    }
    h.push_str("#define POPCOUNT(x) __builtin_popcountll(x)\nstatic inline int LZCOUNT(undefined8 x) { return x ? __builtin_clzll(x) : 64; }\n#define NAN(x) __builtin_isnan(x)\n#define ABS(x) __builtin_fabs(x)\n#define SQRT(x) __builtin_sqrt(x)\n#define ROUND(x) __builtin_round(x)\n#define TRUNC(x) __builtin_trunc(x)\n#define FLOOR(x) __builtin_floor(x)\n#define CEIL(x) __builtin_ceil(x)\n");
    h.push_str("\n// The decompiled functions, taking any arguments\n");
    let sorted: BTreeMap<_, _> = funcs.iter().collect();
    for (n, r) in sorted {
        let _ = writeln!(h, "{r} {n}__f() __asm__(\"{n}\");");
    }
    h.push_str("\n// PS3 library calls, kernel calls and machine operations\n");
    let ready = ["POPCOUNT", "LZCOUNT", "NAN", "ABS", "SQRT", "ROUND", "TRUNC", "FLOOR", "CEIL"];
    for c in called.iter().filter(|c| !ready.contains(c) && !c.starts_with("CARRY") && !c.starts_with("SCARRY") && !c.starts_with("SBORROW")) {
        let _ = writeln!(h, "undefined8 {c}();");
    }
    h.push_str("\n// Globals, named after their address\n");
    for (g, (value, index, through)) in &globals {
        if extra.contains(*g) || called.contains(g) {
            continue;
        }
        let _ = if g.starts_with("PTR_") {
            writeln!(h, "extern undefined1 *{g};")
        } else if g.starts_with("s_") || g.starts_with("u_") {
            writeln!(h, "extern char {g}[];")
        } else if *index && !*value {
            writeln!(h, "extern undefined1 {g}[];")
        } else if *through {
            writeln!(h, "extern undefined4 *{g};")
        } else if *index {
            writeln!(h, "extern undefined1 *{g};")
        } else {
            writeln!(h, "extern {} {g};", if *value { "undefined4" } else { "undefined1" })
        };
    }
    h.push_str("\n// Names Ghidra uses without declaring them\n");
    for e in extra {
        let _ = writeln!(h, "extern {} {e};", guess(e));
    }
    h
}

/// The text the compiler gets: left-out functions are empty lines
fn unit_text(u: &Unit) -> String {
    let mut s = format!("#include \"../game.h\"\n#line 1 \"{}\"\n", u.file.display().to_string().replace('\\', "/"));
    let mut skip = vec![false; u.lines.len() + 1];
    for k in u.out.keys() {
        skip[u.funcs[*k].first..u.funcs[*k].last].fill(true);
    }
    for (i, l) in u.lines.iter().enumerate() {
        if !skip[i] {
            s.push_str(l);
        }
        s.push('\n');
    }
    s
}

fn tool(names: &[&str]) -> Option<PathBuf> {
    let extra: &[&str] = if cfg!(windows) { &["C:\\Program Files\\LLVM\\bin"] } else { &["/usr/bin", "/usr/local/bin"] };
    names.iter().find_map(|n| {
        [PathBuf::from(n)].into_iter().chain(extra.iter().map(|d| Path::new(d).join(if cfg!(windows) { format!("{n}.exe") } else { n.to_string() })))
            .find(|c| jobs::hide(Command::new(c).arg("--version")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()))
    })
}

/// "file.c:12:5: error: text" → (12, text); the file name may have colons itself
fn message(l: &str) -> Option<(usize, String)> {
    let (at, msg) = l.split_once(": error: ").or_else(|| l.split_once(": fatal error: "))?;
    let mut r = at.rsplit(':');
    let _col = r.next()?;
    Some((r.next()?.parse().ok()?, msg.to_string()))
}

pub fn build(dir_: &Path, tx: &Sender<Msg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let io = |e: std::io::Error| e.to_string();
    let stopped = || cancel.stop.load(Ordering::SeqCst);
    let files = sources(dir_);
    if files.is_empty() {
        return Err("there is no decompiled C yet: press Decompile first".into());
    }
    let need = if cfg!(windows) { "LLVM is needed: install it from https://releases.llvm.org (clang and llvm-ar)" } else { "clang and llvm are needed: install them with your package manager" };
    let clang = tool(&["clang"]).ok_or(need)?;
    let ar = tool(&["llvm-ar", "ar"]).ok_or(need)?;
    let b = dir(dir_);
    let _ = tx.send(Msg::Stage("Building from source".into()));
    for d in ["src", "obj"] {
        let _ = std::fs::remove_dir_all(b.join(d));
        std::fs::create_dir_all(b.join(d)).map_err(io)?;
    }
    let _ = std::fs::remove_file(report(dir_));
    let _ = std::fs::remove_file(b.join("game.a"));
    let funcs = functions(dir_);
    let known: HashSet<String> = funcs.keys().cloned().collect();
    say(tx, format!("Reading {} files", files.len()), Kind::Info);
    // the compiler runs on every core but one, with 1.5 GB of memory for each
    let workers = jobs::cpu_count().saturating_sub(1).clamp(1, 32).min(jobs::ram_gb().map_or(4, |g| (g * 2 / 3).max(1) as usize));
    let mut units: Vec<Unit> = on_all(workers, &files, |f| read_unit(f, &known)).into_iter().collect::<Result<_, _>>()?;
    let total: usize = units.iter().map(|u| u.funcs.len()).sum();
    if total == 0 {
        return Err("no functions found in decomp/src".into());
    }
    let mut extra: BTreeSet<String> = BTreeSet::new();
    const ROUNDS: usize = 12;
    let mut todo: Vec<usize> = (0..units.len()).collect();
    for round in 0..ROUNDS {
        std::fs::write(b.join("game.h"), header(&units, &funcs, &extra)).map_err(io)?;
        for &k in &todo {
            std::fs::write(b.join("src").join(format!("{}.c", units[k].name)), unit_text(&units[k])).map_err(io)?;
        }
        // first only looking for mistakes; the last run writes the objects
        say(tx, if round == 0 { format!("Checking {total} functions with clang") } else { format!("Checking again: {} files", todo.len()) }, Kind::Info);
        let check = on_all(workers, &todo, |&k| {
            if stopped() { Err("stopped".into()) } else { compile(&clang, &b, &units[k].name, true) }
        }).into_iter().collect::<Result<Vec<_>, String>>()?;
        let _ = tx.send(Msg::Progress((0.1 + 0.12 * (round + 1) as f32).min(0.6)));
        let found: Vec<(usize, Vec<(usize, String)>)> = todo.iter().copied().zip(check).filter(|x| !x.1.is_empty()).collect();
        let missing: BTreeSet<String> = found.iter().flat_map(|x| &x.1).filter_map(|m| m.1.strip_prefix("use of undeclared identifier '")?.split('\'').next().map(str::to_string)).filter(|n| !extra.contains(n)).collect();
        if !missing.is_empty() && round < 4 {
            extra.extend(missing);
            todo = (0..units.len()).collect();
            continue;
        }
        if found.is_empty() {
            break;
        }
        if round + 1 == ROUNDS {
            return Err("the compiler kept finding new mistakes (see build-source/src)".into());
        }
        todo.clear();
        for (k, msgs) in found {
            let u = &mut units[k];
            let mut known_place = false;
            let mut seen: BTreeSet<usize> = BTreeSet::new();
            for (line, m) in &msgs {
                let f = u.funcs.partition_point(|f| f.last < *line);
                if u.funcs.get(f).is_some_and(|f| f.first < *line) && seen.insert(f) {
                    known_place = true;
                    if u.hard.insert(f) {
                        // a second try with everything spelled out
                        let (a, b) = (u.funcs[f].first, u.funcs[f].last);
                        let body = same_lines(clean(&u.src[a..b].join("\n"), &known, true), b - a);
                        u.lines.splice(a..b, body);
                    } else {
                        u.out.insert(f, (*line, m.clone()));
                    }
                }
            }
            if !known_place {
                return Err(format!("{}: line {}: {}", u.file.display(), msgs[0].0, msgs[0].1));
            }
            todo.push(k);
        }
    }
    say(tx, "Compiling", Kind::Info);
    let all: Vec<usize> = (0..units.len()).collect();
    let n = AtomicUsize::new(0);
    let tx2 = Mutex::new(tx.clone());
    let left = on_all(workers, &all, |&k| {
        if stopped() {
            return Err("stopped".to_string());
        }
        let r = compile(&clang, &b, &units[k].name, false)?;
        let d = n.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = tx2.lock().unwrap().send(Msg::Progress(0.6 + 0.38 * d as f32 / units.len() as f32));
        match r.first() {
            Some((l, m)) => Err(format!("{}: line {l}: {m}", units[k].file.display())),
            None => Ok(()),
        }
    });
    left.into_iter().collect::<Result<Vec<_>, _>>()?;
    let mut c = Command::new(&ar);
    c.arg("rcs").arg(b.join("game.a"));
    for u in &units {
        c.arg(b.join("obj").join(format!("{}.o", u.name)));
    }
    let o = jobs::hide(&mut c).stdin(Stdio::null()).output().map_err(io)?;
    if !o.status.success() {
        return Err(format!("llvm-ar failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let bad: usize = units.iter().map(|u| u.out.len()).sum();
    let mut r = format!("Compiled: {} of {total} functions\nLeft out: {bad}\n\n", total - bad);
    r.push_str("game.a holds the compiled functions (x86-64 with 32-bit pointers). It is not a playable game: the decompiled C is\nGhidra's guess, and the PS3's system, graphics chip and SPU programs are not part of it.\n");
    let mut kinds: HashMap<String, usize> = HashMap::new();
    for u in &units {
        for (_, m) in u.out.values() {
            // the same message about other names is the same kind
            *kinds.entry(m.split('\'').step_by(2).collect::<Vec<_>>().join("…")).or_default() += 1;
        }
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if bad > 0 {
        r.push_str("\nWhy functions were left out:\n");
        for (m, n) in &kinds {
            let _ = writeln!(r, "{n:7}  {m}");
        }
        r.push_str("\nLeft-out functions (file:line, function, first message). Correct them in decomp/src and build again:\n");
        for u in &units {
            for (k, (l, m)) in &u.out {
                let _ = writeln!(r, "decomp/src/{}.c:{l}  {}  {m}", u.name, u.funcs[*k].name);
            }
        }
    }
    std::fs::write(report(dir_), r).map_err(io)?;
    say(tx, format!("Compiled {} of {total} functions ({:.1}%) into {}", total - bad, (total - bad) as f64 * 100.0 / total as f64, b.join("game.a").display()), Kind::Ok);
    if bad > 0 {
        say(tx, format!("{bad} functions were left out: see {}", report(dir_).display()), Kind::Warn);
    }
    Ok(dir_.to_path_buf())
}

/// Runs `f` for every item on several threads; the results keep the order
fn on_all<A: Sync, R: Send>(workers: usize, items: &[A], f: impl Fn(&A) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, R)>> = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..workers.min(items.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(a) = items.get(i) else { break };
                let r = f(a);
                done.lock().unwrap().push((i, r));
            });
        }
    });
    let mut v = done.into_inner().unwrap();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

fn compile(clang: &Path, b: &Path, name: &str, check: bool) -> Result<Vec<(usize, String)>, String> {
    let mut c = Command::new(clang);
    c.arg(TARGET).args(FLAGS);
    if check {
        c.arg("-fsyntax-only");
    } else {
        c.arg("-c").arg("-o").arg(b.join("obj").join(format!("{name}.o")));
    }
    c.arg(b.join("src").join(format!("{name}.c")));
    let o = jobs::hide(&mut c).stdin(Stdio::null()).output().map_err(|e| format!("can't start clang: {e}"))?;
    let e = String::from_utf8_lossy(&o.stderr);
    let v: Vec<_> = e.lines().filter_map(message).collect();
    if v.is_empty() && !o.status.success() {
        return Err(format!("clang stopped at {name}.c: {}", e.lines().last().unwrap_or("no message")));
    }
    Ok(v)
}
