//! Copies of a finished decompile in other languages, for reading and editing:
//!   decomp-cpp/   C++ with a header that defines Ghidra's types and declares every function and global
//!   decomp-rust/  a mechanical translation into unsafe Rust
//! Neither is a buildable game: they are Ghidra's guesses, written in another language.

use crate::jobs::{Kind, Msg};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

// ---------- a small C tokenizer ----------

#[derive(Clone, Debug, PartialEq)]
pub enum T {
    Id(String),
    Num(String),
    Str(String),
    Chr(String),
    Punct(String),
    Comment(String),
    Space(String),
}

pub fn lex(s: &str) -> Vec<T> {
    let b = s.as_bytes();
    let mut v = vec![];
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            v.push(T::Comment(s[start..i].into()));
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            v.push(T::Comment(s[start..i].into()));
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            let t = s[start..i].to_string();
            v.push(if c == b'"' { T::Str(t) } else { T::Chr(t) });
        } else if c.is_ascii_whitespace() {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            v.push(T::Space(s[start..i].into()));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            v.push(T::Id(s[start..i].into()));
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || ((b[i] == b'+' || b[i] == b'-') && matches!(b[i - 1], b'e' | b'E') && !s[start..i].starts_with("0x"))) {
                i += 1;
            }
            v.push(T::Num(s[start..i].into()));
        } else {
            let three = s.get(i..i + 3).unwrap_or("");
            let two = s.get(i..i + 2).unwrap_or("");
            let n = if ["<<=", ">>="].contains(&three) {
                3
            } else if ["->", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "::"].contains(&two) {
                2
            } else {
                s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)
            };
            i += n;
            v.push(T::Punct(s[start..i].into()));
        }
    }
    v
}

pub const C_KEYWORDS: &[&str] = &[
    "if", "else", "while", "do", "for", "return", "goto", "switch", "case", "default", "break", "continue", "sizeof", "void", "true", "false", "struct", "union", "enum",
    "const", "volatile", "unsigned", "signed", "static", "extern", "typedef", "pragma", "once", "include", "NULL",
];

/// Ghidra's type names and what they mean (C type, Rust type)
pub const TYPES: &[(&str, &str, &str)] = &[
    ("undefined", "unsigned char", "u8"),
    ("undefined1", "unsigned char", "u8"),
    ("undefined2", "unsigned short", "u16"),
    ("undefined3", "unsigned int", "u32"),
    ("undefined4", "unsigned int", "u32"),
    ("undefined5", "unsigned long long", "u64"),
    ("undefined6", "unsigned long long", "u64"),
    ("undefined7", "unsigned long long", "u64"),
    ("undefined8", "unsigned long long", "u64"),
    ("undefined16", "unsigned __int128", "u128"),
    ("byte", "unsigned char", "u8"),
    ("uchar", "unsigned char", "u8"),
    ("sbyte", "signed char", "i8"),
    ("ushort", "unsigned short", "u16"),
    ("uint", "unsigned int", "u32"),
    ("uint3", "unsigned int", "u32"),
    ("uint5", "unsigned long long", "u64"),
    ("uint6", "unsigned long long", "u64"),
    ("uint7", "unsigned long long", "u64"),
    ("ulong", "unsigned long long", "u64"),
    ("longlong", "long long", "i64"),
    ("ulonglong", "unsigned long long", "u64"),
    ("code", "unsigned long long", "()"),
    ("wchar_t", "unsigned int", "u32"),
    ("size_t", "unsigned int", "u32"),
    ("ssize_t", "int", "i32"),
    ("socklen_t", "unsigned int", "u32"),
    ("in_addr_t", "unsigned int", "u32"),
];
const BUILTIN: &[(&str, &str)] = &[
    ("int", "i32"), ("char", "i8"), ("short", "i16"), ("long", "i64"), ("float", "f32"), ("double", "f64"), ("bool", "bool"), ("void", "()"),
];

fn is_type(name: &str, structs: &BTreeSet<String>) -> bool {
    TYPES.iter().any(|t| t.0 == name) || BUILTIN.iter().any(|t| t.0 == name) || structs.contains(name)
}

/// Ghidra's helpers: CONCAT44(a,b), ZEXT48(x), SEXT48, SUB41(x,off), CARRY4, SCARRY4, SBORROW4...
pub fn helper_sizes(name: &str) -> Option<(&'static str, usize, usize)> {
    for p in ["CONCAT", "ZEXT", "SEXT", "SUB"] {
        if let Some(r) = name.strip_prefix(p) {
            if r.is_empty() || !r.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            // the digits are two sizes; sizes can be 1-2 digits (16, 32)
            for k in 1..r.len() {
                let (a, b) = (r[..k].parse::<usize>().ok()?, r[k..].parse::<usize>().ok()?);
                let ok = |n: usize| matches!(n, 1..=8 | 10 | 12 | 16 | 32) && !(n > 8 && r.len() < 3);
                if ok(a) && ok(b) && (r[k..].len() == 1 || b >= 10) && (r[..k].len() == 1 || a >= 10) {
                    let pre = match p { "CONCAT" => "CONCAT", "ZEXT" => "ZEXT", "SEXT" => "SEXT", _ => "SUB" };
                    return Some((pre, a, b));
                }
            }
        }
    }
    None
}

pub fn bytes_type_cpp(n: usize) -> &'static str {
    match n {
        1 => "unsigned char",
        2 => "unsigned short",
        3 | 4 => "unsigned int",
        5..=8 => "unsigned long long",
        _ => "unsigned __int128",
    }
}
fn bytes_type_rust(n: usize) -> &'static str {
    match n {
        1 => "u8",
        2 => "u16",
        3 | 4 => "u32",
        5..=8 => "u64",
        _ => "u128",
    }
}

/// What every source file uses: called names, global names, struct names, helpers
#[derive(Default)]
struct Uses {
    called: BTreeSet<String>,
    globals: BTreeSet<String>,
    structs: BTreeSet<String>,
    helpers: BTreeSet<String>,
}

pub fn is_global(name: &str) -> bool {
    // Ghidra names globals after their kind and address: DAT_018fd274, PTR_s_Text_018fd274, s_Text_018fd274...
    let tail = name.rsplit('_').next().unwrap_or("");
    name.contains('_') && tail.len() >= 8 && tail.bytes().all(|c| c.is_ascii_hexdigit()) && !name.starts_with("FUN_") && !name.starts_with("LAB_") && !name.starts_with("thunk_FUN_")
}

fn scan(files: &[PathBuf], defined: &HashSet<String>) -> Uses {
    let mut u = Uses::default();
    for f in files {
        let t = std::fs::read_to_string(f).unwrap_or_default();
        let toks: Vec<T> = lex(&t).into_iter().filter(|t| !matches!(t, T::Space(_) | T::Comment(_))).collect();
        for (i, tk) in toks.iter().enumerate() {
            let T::Id(name) = tk else { continue };
            let next = toks.get(i + 1);
            let prev = if i > 0 { toks.get(i - 1) } else { None };
            if prev.is_some_and(|p| *p == T::Punct("->".into()) || *p == T::Punct(".".into())) {
                continue;
            }
            if helper_sizes(name).is_some() || ["CARRY1", "CARRY2", "CARRY4", "CARRY8", "SCARRY1", "SCARRY2", "SCARRY4", "SCARRY8", "SBORROW1", "SBORROW2", "SBORROW4", "SBORROW8", "POPCOUNT", "LZCOUNT", "NAN", "ABS", "SQRT", "ROUND", "TRUNC", "FLOOR", "CEIL"].contains(&name.as_str()) {
                u.helpers.insert(name.clone());
            } else if next == Some(&T::Punct("(".into())) && !C_KEYWORDS.contains(&name.as_str()) && !is_type(name, &u.structs) {
                if !defined.contains(name) {
                    u.called.insert(name.clone());
                }
            } else if is_global(name) {
                u.globals.insert(name.clone());
            }
            // struct types: "sockaddr *p" with no typedef: a known non-type name followed by * and a name
            if ["sockaddr", "hostent", "in_addr", "timeval", "tm"].contains(&name.as_str()) {
                u.structs.insert(name.clone());
            }
        }
    }
    u.globals.retain(|g| !u.called.contains(g));
    u
}

pub fn sources(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p.join("decomp/src")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "c")).collect();
    v.sort();
    v
}

fn defined_functions(p: &Path) -> HashSet<String> {
    std::fs::read_to_string(p.join("decomp/game.h")).unwrap_or_default().lines().filter_map(|l| {
        let l = l.trim();
        if l.starts_with("//") || l.starts_with('#') || !l.ends_with(");") {
            return None;
        }
        let open = l.find('(')?;
        let name = l[..open].rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next()?;
        Some(name.to_string())
    }).collect()
}

fn say(tx: &Sender<Msg>, s: String, k: Kind) {
    let _ = tx.send(Msg::Line(s, k));
}

// ---------- C++ ----------

pub fn export_cpp(p: &Path, tx: &Sender<Msg>) -> Result<PathBuf, String> {
    let files = sources(p);
    if files.is_empty() {
        return Err("there is no decompiled C yet: press Decompile first".into());
    }
    let out = p.join("decomp-cpp");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("src")).map_err(|e| e.to_string())?;
    let _ = tx.send(Msg::Stage("Writing C++".into()));
    let defined = defined_functions(p);
    say(tx, format!("Reading {} C files ({} functions)", files.len(), defined.len()), Kind::Info);
    let u = scan(&files, &defined);
    let _ = tx.send(Msg::Progress(0.3));

    let mut h = String::new();
    h.push_str("// Ghidra's types and helpers, so the decompiled code reads (and mostly parses) as C++.\n// Written by the PS3 Decomp Studio. Not original source code.\n#pragma once\n\n");
    for (g, c, _) in TYPES {
        if *g == "code" {
            // code* is a pointer to code: calls through it take any arguments
            h.push_str("typedef unsigned long long code(...);\n");
        } else {
            h.push_str(&format!("typedef {c} {g};\n"));
        }
    }
    h.push_str("typedef unsigned char uchar;\n\n");
    for s in &u.structs {
        h.push_str(&format!("struct {s} {{ char *h_name; char **h_aliases; int h_addrtype; int h_length; char **h_addr_list; unsigned short sa_family; char sa_data[14]; }};\n"));
    }
    h.push_str("\n// Ghidra's helper operations (sizes in bytes)\n");
    for name in &u.helpers {
        if let Some((kind, a, b)) = helper_sizes(name) {
            let line = match kind {
                "CONCAT" => format!("static inline {} {name}({} hi, {} lo) {{ return (({})hi << {}) | ({})lo; }}\n", bytes_type_cpp(a + b), bytes_type_cpp(a), bytes_type_cpp(b), bytes_type_cpp(a + b), b * 8, bytes_type_cpp(a + b)),
                "ZEXT" => format!("static inline {} {name}({} x) {{ return ({})x; }}\n", bytes_type_cpp(b), bytes_type_cpp(a), bytes_type_cpp(b)),
                "SEXT" => format!("static inline {} {name}(long long x) {{ return ({})x; }}\n", bytes_type_cpp(b), bytes_type_cpp(b)),
                _ => format!("static inline {} {name}({} x, int byte_offset) {{ return ({})(x >> (byte_offset * 8)); }}\n", bytes_type_cpp(b), bytes_type_cpp(a), bytes_type_cpp(b)),
            };
            h.push_str(&line);
        } else {
            let line = match name.as_str() {
                n if n.starts_with("CARRY") || n.starts_with("SCARRY") || n.starts_with("SBORROW") => format!("static inline bool {n}(unsigned long long a, unsigned long long b) {{ return false; /* flag from the original add/sub */ }}\n"),
                "POPCOUNT" => "static inline int POPCOUNT(unsigned long long x) { return __builtin_popcountll(x); }\n".into(),
                "LZCOUNT" => "static inline int LZCOUNT(unsigned long long x) { return x ? __builtin_clzll(x) : 64; }\n".into(),
                "NAN" => "static inline bool NAN(double x) { return x != x; }\n".into(),
                n => format!("static inline double {n}(double x) {{ return x; }}\n"),
            };
            h.push_str(&line);
        }
    }
    h.push_str("\n// Every decompiled function\n");
    // each also gets a "(...)" twin: Ghidra often guesses fewer parameters than the callers pass
    let mut twins = String::new();
    for l in std::fs::read_to_string(p.join("decomp/game.h")).unwrap_or_default().lines().filter(|l| l.ends_with(");") && !l.starts_with("//")) {
        h.push_str(l);
        h.push('\n');
        if let Some(open) = l.find('(') {
            if !l[open..].starts_with("(void)") || true {
                twins.push_str(&format!("{}(...);\n", &l[..open]));
            }
        }
    }
    h.push_str("\n// The same functions taking any arguments\n");
    h.push_str(&twins);
    h.push_str("\n// PS3 library calls, kernel calls and the machine operations Ghidra could only name (sync, syscall...)\n");
    for c in &u.called {
        h.push_str(&format!("unsigned long long {c}(...);\n"));
    }
    h.push_str("\n// Globals, named after their address\n");
    for g in &u.globals {
        let ty = if g.starts_with("PTR_") { "unsigned char *" } else if g.starts_with("s_") || g.starts_with("u_") { "char " } else { "unsigned char " };
        let arr = if g.starts_with("s_") || g.starts_with("u_") || g.starts_with("DAT_") { "[]" } else { "" };
        h.push_str(&format!("extern {ty}{g}{arr};\n"));
    }
    std::fs::write(out.join("game.hpp"), h).map_err(|e| e.to_string())?;

    for (k, f) in files.iter().enumerate() {
        let t = std::fs::read_to_string(f).map_err(|e| e.to_string())?;
        let t = t.replacen("#include \"../game.h\"", "#include \"../game.hpp\"", 1).replacen("by the PS3 Decomp Studio.", "by the PS3 Decomp Studio, as C++.", 1);
        let t = cpp_fix(&t);
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        std::fs::write(out.join("src").join(format!("{name}.cpp")), t).map_err(|e| e.to_string())?;
        let _ = tx.send(Msg::Progress(0.3 + 0.7 * (k + 1) as f32 / files.len() as f32));
    }
    std::fs::write(out.join("README.txt"), "C++ copy of the decompiled game, written by the PS3 Decomp Studio.\n\nsrc/*.cpp   the functions (1000 per file)\ngame.hpp    Ghidra's types and helpers, every function, library call and global\n\nThis is Ghidra's reconstruction, for reading and editing in an IDE. It isn't the original source\nand doesn't build into the game. It is still the game maker's copyrighted code: keep it to yourself.\n").map_err(|e| e.to_string())?;
    say(tx, format!("Wrote {} C++ files, {} library and kernel calls and {} globals declared", files.len(), u.called.len(), u.globals.len()), Kind::Ok);
    Ok(p.to_path_buf())
}

/// 16-byte vector registers: Ghidra declares them "undefined1 auVar1 [16];" but uses them as numbers
fn cpp_fix(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for l in t.lines() {
        let tr = l.trim();
        if tr.ends_with(" [16];") && tr.starts_with("undefined1 ") && !tr.contains('*') {
            let name = tr["undefined1 ".len()..tr.len() - " [16];".len()].trim();
            out.push_str(&l.replace(tr, &format!("undefined16 {name};")));
        } else {
            out.push_str(l);
        }
        out.push('\n');
    }
    out
}

// ---------- Rust ----------

fn rust_type_name(name: &str) -> Option<String> {
    TYPES.iter().find(|t| t.0 == name).map(|t| t.2.to_string()).or_else(|| BUILTIN.iter().find(|t| t.0 == name).map(|t| t.1.to_string()))
}

/// Turn a C type (base name + stars) into a Rust type
fn rust_type(base: &str, stars: usize) -> String {
    let mut t = rust_type_name(base).unwrap_or_else(|| base.to_string());
    if stars > 0 && t == "()" {
        t = "u8".into(); // void* and code* become byte pointers
    }
    for _ in 0..stars {
        t = format!("*mut {t}");
    }
    t
}

struct Rw<'a> {
    toks: &'a [T],
    i: usize,
    structs: &'a BTreeSet<String>,
}

impl Rw<'_> {
    fn peek(&self, k: usize) -> Option<&T> {
        let mut i = self.i;
        let mut n = 0;
        while i < self.toks.len() {
            if !matches!(self.toks[i], T::Space(_)) {
                if n == k {
                    return Some(&self.toks[i]);
                }
                n += 1;
            }
            i += 1;
        }
        None
    }
    fn is_p(t: Option<&T>, s: &str) -> bool {
        matches!(t, Some(T::Punct(p)) if p == s)
    }
    /// a cast at the cursor: "(" type "*"* ")" ; returns (rust type, tokens used)
    fn cast_at(&self) -> Option<(String, usize)> {
        if !Self::is_p(self.peek(0), "(") {
            return None;
        }
        let mut k = 1;
        while matches!(self.peek(k), Some(T::Id(w)) if w == "const" || w == "volatile" || w == "unsigned" || w == "signed" || w == "struct") {
            k += 1;
        }
        let Some(T::Id(base)) = self.peek(k) else { return None };
        if !is_type(base, self.structs) {
            return None;
        }
        let base = base.clone();
        k += 1;
        let mut stars = 0;
        while Self::is_p(self.peek(k), "*") {
            stars += 1;
            k += 1;
        }
        if !Self::is_p(self.peek(k), ")") {
            return None;
        }
        Some((rust_type(&base, stars), k + 1))
    }
    fn skip(&mut self, n: usize) {
        let mut seen = 0;
        while self.i < self.toks.len() && seen < n {
            if !matches!(self.toks[self.i], T::Space(_)) {
                seen += 1;
            }
            self.i += 1;
        }
    }
    /// one operand for a cast or unary operator: a primary plus postfix parts
    fn operand(&mut self) -> String {
        let mut s = String::new();
        // prefix operators and nested casts
        if let Some((ty, n)) = self.cast_at() {
            self.skip(n);
            let inner = self.operand();
            return format!("({inner} as {ty})");
        }
        match self.peek(0).cloned() {
            Some(T::Punct(p)) if p == "*" || p == "-" || p == "!" || p == "~" || p == "&" => {
                self.skip(1);
                let inner = self.operand();
                return match p.as_str() {
                    "~" => format!("!{inner}"),
                    "&" => format!("&raw mut {inner}"),
                    _ => format!("{p}{inner}"),
                };
            }
            Some(T::Punct(p)) if p == "(" => {
                self.skip(1);
                s.push('(');
                s.push_str(&self.expr_until(&[")"]));
                self.skip(1);
                s.push(')');
            }
            Some(T::Id(w)) => {
                self.skip(1);
                s.push_str(&w);
            }
            Some(T::Num(n)) => {
                self.skip(1);
                s.push_str(&rust_num(&n));
            }
            Some(T::Str(t)) => {
                self.skip(1);
                s.push_str(&format!("c{t}.as_ptr()"));
            }
            Some(T::Chr(t)) => {
                self.skip(1);
                s.push_str(&format!("b{t}"));
            }
            _ => return s,
        }
        // postfix: calls, indexing, fields
        loop {
            if Self::is_p(self.peek(0), "(") {
                self.skip(1);
                s.push('(');
                s.push_str(&self.expr_until(&[")"]));
                self.skip(1);
                s.push(')');
            } else if Self::is_p(self.peek(0), "[") {
                self.skip(1);
                let idx = self.expr_until(&["]"]);
                self.skip(1);
                s = format!("*{s}.offset(({idx}) as isize)");
            } else if Self::is_p(self.peek(0), "->") {
                self.skip(1);
                if let Some(T::Id(f)) = self.peek(0).cloned() {
                    self.skip(1);
                    s = format!("(*{s}).{f}");
                }
            } else if Self::is_p(self.peek(0), ".") {
                self.skip(1);
                if let Some(T::Id(f)) = self.peek(0).cloned() {
                    self.skip(1);
                    s = format!("{s}.{f}");
                }
            } else {
                break;
            }
        }
        s
    }
    /// an expression up to (not including) one of the stop punctuations at nesting level 0
    fn expr_until(&mut self, stops: &[&str]) -> String {
        let mut s = String::new();
        let mut last_operand = false;
        while self.i < self.toks.len() {
            let t = self.peek(0).cloned();
            match &t {
                None => break,
                Some(T::Punct(p)) if stops.contains(&p.as_str()) => break,
                Some(T::Punct(p)) if p == "," => {
                    self.skip(1);
                    s.push_str(", ");
                    last_operand = false;
                }
                Some(T::Punct(p)) if last_operand && (p == "++" || p == "--") => {
                    self.skip(1);
                    s.push_str(if p == "++" { " += 1" } else { " -= 1" });
                }
                Some(T::Punct(p)) if last_operand && !["(", "["].contains(&p.as_str()) => {
                    self.skip(1);
                    s.push_str(&format!(" {p} "));
                    last_operand = false;
                }
                Some(T::Comment(c)) => {
                    self.i += 1;
                    s.push_str(c);
                }
                _ => {
                    let o = self.operand();
                    if o.is_empty() {
                        // something the translator doesn't know: keep it as it was
                        if let Some(T::Punct(p)) = &t {
                            s.push_str(p);
                        }
                        self.skip(1);
                    } else {
                        s.push_str(&o);
                    }
                    last_operand = true;
                }
            }
        }
        s
    }
}

fn rust_num(n: &str) -> String {
    let t = n.trim_end_matches(|c| c == 'U' || c == 'u' || c == 'L' || c == 'l');
    if t.contains('.') || (!t.starts_with("0x") && (t.contains('e') || t.contains('E'))) {
        let t = t.trim_end_matches(|c| c == 'f' || c == 'F');
        return if t.ends_with('.') { format!("{t}0") } else { t.to_string() };
    }
    t.to_string()
}

/// Translate one decompiled C function (as Ghidra prints it) into unsafe Rust, line by line
fn rust_function(c: &str, structs: &BTreeSet<String>) -> String {
    let mut out = String::new();
    let mut blocks: Vec<&'static str> = vec![]; // what each open brace is: fn, if, loop, do, switch, block
    let mut pending: Option<&'static str> = None;
    let mut in_body = false;
    let mut header = String::new();
    // Ghidra wraps long statements over several lines: join them first
    let mut joined: Vec<String> = vec![];
    let mut buf = String::new();
    for raw in c.lines() {
        if buf.is_empty() {
            buf.push_str(raw);
        } else {
            buf.push(' ');
            buf.push_str(raw.trim());
        }
        let depth: i32 = lex(&buf).iter().map(|t| match t { T::Punct(p) if p == "(" => 1, T::Punct(p) if p == ")" => -1, _ => 0 }).sum();
        if depth <= 0 {
            joined.push(std::mem::take(&mut buf));
        }
    }
    if !buf.is_empty() {
        joined.push(buf);
    }
    for raw in joined.iter().map(String::as_str) {
        let indent = &raw[..raw.len() - raw.trim_start().len()];
        let l = raw.trim();
        if !in_body {
            // "// FUN_x @ 0x...", blank lines, then the signature, then "{"
            if l.starts_with("//") || l.is_empty() {
                out.push_str(raw);
                out.push('\n');
                continue;
            }
            if l == "{" {
                out.push_str(&rust_signature(&header, structs));
                out.push_str(" {\n");
                header.clear();
                in_body = true;
                blocks.push("fn");
                continue;
            }
            header.push_str(l);
            header.push(' ');
            continue;
        }
        let toks = lex(l);
        let mut rw = Rw { toks: &toks, i: 0, structs };
        let line = rust_line(&mut rw, l, &mut blocks, &mut pending, structs);
        if !line.is_empty() || l.is_empty() {
            out.push_str(indent);
            out.push_str(&line.replace('\n', &format!("\n{indent}")));
        }
        out.push('\n');
        if blocks.is_empty() {
            in_body = false;
        }
    }
    out
}

fn rust_signature(h: &str, structs: &BTreeSet<String>) -> String {
    let h = h.trim();
    let Some(open) = h.find('(') else { return format!("// {h}") };
    let close = h.rfind(')').unwrap_or(h.len());
    let before = &h[..open];
    let (ret, name) = split_decl(before);
    let params = &h[open + 1..close];
    let ps: Vec<String> = if params.trim() == "void" || params.trim().is_empty() {
        vec![]
    } else if params.contains("...") {
        vec!["/* ... */".into()]
    } else {
        params.split(',').map(|p| {
            let (ty, n) = split_decl(p.trim());
            format!("{}: {}", if n.is_empty() { "_" } else { &n }, c_type_to_rust(&ty, structs))
        }).collect()
    };
    let r = c_type_to_rust(&ret, structs);
    let r = if r == "()" { String::new() } else { format!(" -> {r}") };
    format!("pub unsafe fn {name}({}){r}", ps.join(", "))
}

/// "unsigned int *p" -> ("unsigned int *", "p")
fn split_decl(s: &str) -> (String, String) {
    let s = s.trim();
    let name_start = s.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map(|i| i + 1).unwrap_or(0);
    (s[..name_start].trim().to_string(), s[name_start..].to_string())
}

fn c_type_to_rust(t: &str, _structs: &BTreeSet<String>) -> String {
    let stars = t.matches('*').count();
    let base = t.replace('*', " ").replace("const", " ").replace("struct", " ");
    let words: Vec<&str> = base.split_whitespace().collect();
    let base = match words.as_slice() {
        ["unsigned", "int"] | ["unsigned"] => "uint",
        ["unsigned", "char"] => "byte",
        ["unsigned", "short"] => "ushort",
        ["unsigned", "long", "long"] => "ulonglong",
        ["long", "long"] => "longlong",
        [w] => w,
        [.., w] => w,
        [] => "void",
    };
    rust_type(base, stars)
}

fn rust_line(rw: &mut Rw, l: &str, blocks: &mut Vec<&'static str>, pending: &mut Option<&'static str>, structs: &BTreeSet<String>) -> String {
    let first = rw.peek(0).cloned();
    let word = |t: &Option<T>| if let Some(T::Id(w)) = t { w.clone() } else { String::new() };
    let w0 = word(&first);
    // closing braces
    if l.starts_with('}') {
        let kind = blocks.pop().unwrap_or("block");
        let rest = l[1..].trim();
        // "} while (cond);" ends a do-loop
        if kind == "do" && rest.starts_with("while") {
            let toks = lex(rest);
            let mut r = Rw { toks: &toks, i: 0, structs };
            r.skip(2);
            let cond = r.expr_until(&[")"]);
            return format!("  if !({}) {{ break; }}\n}}", strip_parens(cond.trim()));
        }
        if rest.starts_with("else") {
            let toks = lex(rest);
            let mut r = Rw { toks: &toks, i: 0, structs };
            let t = rust_line(&mut r, rest, blocks, pending, structs);
            return format!("}} {t}");
        }
        return if kind == "switch" { "} // end of switch".into() } else { "}".into() };
    }
    if l == "{" {
        blocks.push(pending.take().unwrap_or("block"));
        return "{".into();
    }
    if l.starts_with("/*") || l.starts_with("//") {
        return l.to_string();
    }
    // labels: "LAB_00012345:"
    if l.ends_with(':') && !l.contains(' ') && !l.starts_with("default") {
        return format!("// {l} (a jump target in the C)");
    }
    if l.starts_with("case ") || l.starts_with("default:") {
        return format!("// {l}");
    }
    match w0.as_str() {
        "if" | "while" => {
            rw.skip(2);
            let cond = rw.expr_until(&[")"]);
            let cond = balance(&cond, rw);
            let rest = rest_after(rw);
            let kw = if w0 == "if" { "if" } else { "while" };
            let cond = if cond.trim() == "true" && kw == "while" { String::new() } else { cond };
            let head = if cond.is_empty() { "loop".to_string() } else { format!("{kw} {}", truthy(&cond)) };
            if rest.ends_with('{') {
                blocks.push(if kw == "if" { "if" } else { "loop" });
                return format!("{head} {{");
            }
            if rest.trim().is_empty() {
                *pending = Some(if kw == "if" { "if" } else { "loop" });
                return head;
            }
            // "if (c) goto LAB;" and other one-line bodies
            let toks = lex(rest.trim());
            let mut r = Rw { toks: &toks, i: 0, structs };
            let body = rust_line(&mut r, rest.trim(), blocks, pending, structs);
            return format!("{head} {{ {body} }}");
        }
        "else" => {
            let rest = l[4..].trim();
            if rest.starts_with("if") {
                let toks = lex(rest);
                let mut r = Rw { toks: &toks, i: 0, structs };
                return format!("else {}", rust_line(&mut r, rest, blocks, pending, structs));
            }
            if rest.ends_with('{') {
                blocks.push("if");
                return "else {".into();
            }
            *pending = Some("if");
            return "else".into();
        }
        "do" => {
            blocks.push("do");
            return "loop {".into();
        }
        "for" => {
            if l.starts_with("for (;;)") || l.starts_with("for ( ; ; )") {
                blocks.push("loop");
                return "loop {".into();
            }
            blocks.push("loop");
            return format!("/* {} */ loop {{", l.trim_end_matches('{').trim());
        }
        "switch" => {
            rw.skip(2);
            let v = rw.expr_until(&[")"]);
            blocks.push("switch");
            return format!("/* switch on */ match {} {{ _ => {{}} }} {{", strip_parens(&v));
        }
        "goto" => {
            if let Some(T::Id(lab)) = rw.peek(1).cloned() {
                return format!("goto!({lab});");
            }
        }
        "break" => {
            return if blocks.iter().rev().find(|b| **b != "if" && **b != "block").is_some_and(|b| *b == "switch") { "// break (end of case)".into() } else { "break;".into() };
        }
        "continue" => return "continue;".into(),
        "return" => {
            rw.skip(1);
            if Rw::is_p(rw.peek(0), ";") {
                return "return;".into();
            }
            let e = rw.expr_until(&[";"]);
            return format!("return {e};");
        }
        _ => {}
    }
    // a local declaration: "type [*]name[[N]];"
    if !w0.is_empty() && is_type(&w0, structs) && !Rw::is_p(rw.peek(1), "(") {
        let mut k = 1;
        let mut stars = 0;
        while Rw::is_p(rw.peek(k), "*") {
            stars += 1;
            k += 1;
        }
        if let Some(T::Id(name)) = rw.peek(k).cloned() {
            let ty = rust_type(&w0, stars);
            if Rw::is_p(rw.peek(k + 1), "[") {
                if let Some(T::Num(n)) = rw.peek(k + 2).cloned() {
                    return format!("let mut {name}: [{ty}; {n}] = [Default::default(); {n}];");
                }
            }
            if Rw::is_p(rw.peek(k + 1), ";") {
                return format!("let mut {name}: {ty} = zeroed();");
            }
        }
    }
    // an expression statement
    let e = rw.expr_until(&[";"]);
    if e.trim().is_empty() {
        return l.to_string();
    }
    format!("{};", e.trim())
}

fn rest_after(rw: &mut Rw) -> String {
    rw.skip(1); // the ")"
    let mut s = String::new();
    while rw.i < rw.toks.len() {
        match &rw.toks[rw.i] {
            T::Id(x) | T::Num(x) | T::Str(x) | T::Chr(x) | T::Punct(x) | T::Comment(x) | T::Space(x) => s.push_str(x),
        }
        rw.i += 1;
    }
    s
}

/// expr_until stops at the first ")" at its level; the caller already consumed "if (" so it's balanced
fn balance(cond: &str, _rw: &Rw) -> String {
    cond.trim().to_string()
}

fn strip_parens(s: &str) -> String {
    let t = s.trim();
    if t.starts_with('(') && t.ends_with(')') {
        let inner = &t[1..t.len() - 1];
        let mut d = 0;
        let ok = inner.chars().all(|c| {
            if c == '(' {
                d += 1;
            } else if c == ')' {
                d -= 1;
            }
            d >= 0
        });
        if ok && d == 0 {
            return inner.trim().to_string();
        }
    }
    t.to_string()
}

/// C conditions are numbers; Rust needs bools. Comparisons stay; a bare value becomes "x != 0"
fn truthy(c: &str) -> String {
    let c = strip_parens(c);
    let cmp = ["==", "!=", "<", ">", "&&", "||"].iter().any(|op| c.contains(op)) || c.starts_with('!') || c == "true" || c == "false";
    if cmp { c } else { format!("({c}) != 0") }
}

pub fn export_rust(p: &Path, tx: &Sender<Msg>) -> Result<PathBuf, String> {
    let files = sources(p);
    if files.is_empty() {
        return Err("there is no decompiled C yet: press Decompile first".into());
    }
    let out = p.join("decomp-rust");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("src")).map_err(|e| e.to_string())?;
    let _ = tx.send(Msg::Stage("Writing Rust".into()));
    let defined = defined_functions(p);
    say(tx, format!("Translating {} C files ({} functions) into unsafe Rust", files.len(), defined.len()), Kind::Info);
    let u = scan(&files, &defined);

    // the shared module: Ghidra's types, helpers, library calls and globals
    let mut g = String::new();
    g.push_str("//! Ghidra's types and helpers, the PS3 library and kernel calls, and the globals.\n//! Written by the PS3 Decomp Studio. Not original source code.\n#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, unused)]\n\n");
    for (gt, _, r) in TYPES {
        g.push_str(&format!("pub type {gt} = {r};\n"));
    }
    for s in &u.structs {
        g.push_str(&format!("#[repr(C)] pub struct {s} {{ pub h_name: *mut i8, pub h_addr_list: *mut *mut i8, pub sa_family: u16, pub sa_data: [i8; 14] }}\n"));
    }
    g.push_str("\npub unsafe fn zeroed<T>() -> T { core::mem::zeroed() }\n");
    g.push_str("/// A jump in the C (goto LAB_...). Rust has no goto: the label is marked with a comment where it was.\n#[macro_export] macro_rules! goto { ($l:ident) => { unimplemented!(concat!(\"goto \", stringify!($l))) }; }\n\n");
    for name in &u.helpers {
        if let Some((kind, a, b)) = helper_sizes(name) {
            let line = match kind {
                "CONCAT" => format!("pub fn {name}(hi: {}, lo: {}) -> {} {{ ((hi as {}) << {}) | lo as {} }}\n", bytes_type_rust(a), bytes_type_rust(b), bytes_type_rust(a + b), bytes_type_rust(a + b), b * 8, bytes_type_rust(a + b)),
                "ZEXT" => format!("pub fn {name}(x: {}) -> {} {{ x as {} }}\n", bytes_type_rust(a), bytes_type_rust(b), bytes_type_rust(b)),
                "SEXT" => format!("pub fn {name}(x: i64) -> {} {{ x as {} }}\n", bytes_type_rust(b), bytes_type_rust(b)),
                _ => format!("pub fn {name}(x: {}, byte_offset: u32) -> {} {{ (x >> (byte_offset * 8)) as {} }}\n", bytes_type_rust(a), bytes_type_rust(b), bytes_type_rust(b)),
            };
            g.push_str(&line);
        } else {
            g.push_str(&format!("pub fn {name}(a: u64, b: u64) -> bool {{ false }} // flag or math helper from the original code\n"));
        }
    }
    g.push_str("\n// PS3 library calls, kernel calls and machine operations (sync, syscall...)\nextern \"C\" {\n");
    for c in &u.called {
        g.push_str(&format!("    pub fn {c}(...) -> u64;\n"));
    }
    g.push_str("}\n\n// Globals, named after their address\nextern \"C\" {\n");
    for gl in &u.globals {
        let ty = if gl.starts_with("PTR_") { "*mut u8" } else { "u8" };
        g.push_str(&format!("    pub static mut {gl}: {ty};\n"));
    }
    g.push_str("}\n");
    std::fs::write(out.join("src/ghidra.rs"), g).map_err(|e| e.to_string())?;

    let mut mods = String::new();
    let mut n = 0usize;
    for (k, f) in files.iter().enumerate() {
        let t = std::fs::read_to_string(f).map_err(|e| e.to_string())?;
        let stem = f.file_stem().unwrap().to_string_lossy().into_owned();
        let mut o = String::from("// Translated from Ghidra's C by the PS3 Decomp Studio. Not original source code.\n#![allow(non_snake_case, unused, unreachable_code)]\nuse crate::ghidra::*;\nuse crate::*;\n\n");
        // functions start at "// NAME @ 0x..." lines
        let mut chunks: Vec<&str> = vec![];
        let mut starts: Vec<usize> = t.match_indices("\n// ").filter(|(i, _)| t[i + 4..].split('\n').next().is_some_and(|l| l.contains(" @ 0x"))).map(|(i, _)| i + 1).collect();
        starts.push(t.len());
        for w in starts.windows(2) {
            chunks.push(&t[w[0]..w[1]]);
        }
        for c in chunks {
            o.push_str(&rust_function(c, &u.structs));
            n += 1;
        }
        let m = format!("f{stem}");
        std::fs::write(out.join("src").join(format!("{m}.rs")), o).map_err(|e| e.to_string())?;
        mods.push_str(&format!("pub mod {m};\npub use {m}::*;\n"));
        let _ = tx.send(Msg::Progress((k + 1) as f32 / files.len() as f32));
    }
    std::fs::write(out.join("src/lib.rs"), format!("//! The decompiled game, translated into unsafe Rust by the PS3 Decomp Studio.\n//! For reading and editing: it isn't original source, and it doesn't build into the game.\n#![allow(warnings)]\npub mod ghidra;\n{mods}")).map_err(|e| e.to_string())?;
    std::fs::write(out.join("Cargo.toml"), "[package]\nname = \"decompiled-game\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n# For reading in an IDE: the translation is mechanical and won't build as a game.\n[lib]\npath = \"src/lib.rs\"\n").map_err(|e| e.to_string())?;
    std::fs::write(out.join("README.txt"), "Rust copy of the decompiled game, written by the PS3 Decomp Studio.\n\nsrc/f*.rs     the functions, as unsafe Rust (1000 per file)\nsrc/ghidra.rs Ghidra's types and helpers, every library call and global\n\nThe translation is mechanical: C casts become `as`, pointer reads stay pointer reads, and C's\ngoto (which Rust doesn't have) is kept as goto!(LABEL) with the label marked in a comment.\nIt's for reading and editing, not for building the game. It is still the game maker's\ncopyrighted code: keep it to yourself.\n").map_err(|e| e.to_string())?;
    say(tx, format!("Wrote {n} functions as unsafe Rust in {} files", files.len()), Kind::Ok);
    let _ = BTreeMap::<u8, u8>::new();
    Ok(p.to_path_buf())
}
