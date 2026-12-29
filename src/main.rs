//! PS3 Decomp Studio: add a decrypted PS3 game, decompile it with Ghidra, and browse the C code.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod convert;
mod jobs;
mod native;
mod recomp;
mod winexport;
mod appimage;
mod srcbuild;
mod ps3;

use eframe::egui;
use egui::{text::LayoutJob, Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, TextFormat, Vec2};
use jobs::{Cancel, Decomp, Kind, Msg, Project, Settings};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

// ---------- palette ----------
const BG: Color32 = Color32::from_rgb(9, 12, 20);
const PANEL: Color32 = Color32::from_rgb(15, 20, 32);
const CARD: Color32 = Color32::from_rgb(21, 28, 44);
const CARD_HI: Color32 = Color32::from_rgb(29, 39, 62);
const LINE: Color32 = Color32::from_rgb(36, 47, 72);
const TEXT: Color32 = Color32::from_rgb(230, 235, 245);
const DIM: Color32 = Color32::from_rgb(138, 150, 172);
const ACCENT: Color32 = Color32::from_rgb(59, 130, 246);
const ACCENT2: Color32 = Color32::from_rgb(6, 182, 212);
const GOOD: Color32 = Color32::from_rgb(34, 197, 94);
const WARN: Color32 = Color32::from_rgb(245, 158, 11);
const BAD: Color32 = Color32::from_rgb(239, 68, 68);

const C_KW: Color32 = Color32::from_rgb(199, 146, 234);
const C_TYPE: Color32 = Color32::from_rgb(130, 170, 255);
const C_NUM: Color32 = Color32::from_rgb(247, 140, 108);
const C_STR: Color32 = Color32::from_rgb(195, 232, 141);
const C_COM: Color32 = Color32::from_rgb(99, 119, 140);
const C_FN: Color32 = Color32::from_rgb(255, 203, 107);
const C_SYS: Color32 = Color32::from_rgb(94, 234, 212);
const C_TXT: Color32 = Color32::from_rgb(214, 222, 235);
const C_PUN: Color32 = Color32::from_rgb(137, 221, 255);

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}
fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}
fn stroke(w: f32, c: Color32) -> Stroke {
    Stroke::new(w, c)
}
fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
fn prop(size: f32) -> FontId {
    FontId::proportional(size)
}
fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// A rectangle filled with a gradient (horizontal when `across`, else top to bottom)
fn gradient(p: &egui::Painter, r: Rect, a: Color32, b: Color32, across: bool) {
    let mut m = egui::Mesh::default();
    let (c0, c1, c2, c3) = if across { (a, b, b, a) } else { (a, a, b, b) };
    m.colored_vertex(r.left_top(), c0);
    m.colored_vertex(r.right_top(), c1);
    m.colored_vertex(r.right_bottom(), c2);
    m.colored_vertex(r.left_bottom(), c3);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

/// Soft glow: a few widening translucent rounded rects behind `r`
fn glow(p: &egui::Painter, r: Rect, c: Color32, strength: f32, radius: u8) {
    if strength <= 0.01 {
        return;
    }
    for i in 1..=5 {
        let e = i as f32 * 3.0;
        p.rect_filled(r.expand(e), CornerRadius::same(radius.saturating_add(i * 3)), alpha(c, 0.07 * strength * (6 - i) as f32 / 5.0));
    }
}

#[derive(PartialEq, Clone, Copy)]
enum BtnStyle {
    Primary,
    Plain,
    Danger,
}

/// A rounded pill button that brightens, glows and lifts on hover and dips when pressed
fn button(ui: &mut egui::Ui, text: &str, style: BtnStyle, enabled: bool, min_w: f32) -> egui::Response {
    let font = bold(15.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, TEXT);
    let size = Vec2::new((galley.size().x + 36.0).max(min_w), 40.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let t = ui.ctx().animate_bool_with_time(resp.id.with("h"), enabled && resp.hovered(), 0.15);
    let down = enabled && resp.is_pointer_button_down_on();
    let r = rect.translate(Vec2::new(0.0, if down { 1.0 } else { -1.5 * t }));
    let p = ui.painter();
    let (base, hi, fg) = match style {
        BtnStyle::Primary => (ACCENT, Color32::from_rgb(96, 165, 250), Color32::WHITE),
        BtnStyle::Plain => (CARD, CARD_HI, TEXT),
        BtnStyle::Danger => (Color32::from_rgb(60, 24, 30), Color32::from_rgb(110, 30, 40), Color32::from_rgb(255, 200, 200)),
    };
    if !enabled {
        p.rect_filled(r, CornerRadius::same(20), alpha(CARD, 0.6));
        p.galley(r.center() - galley.size() / 2.0, galley, DIM);
        return resp.on_hover_cursor(CursorIcon::NotAllowed);
    }
    glow(p, r, if style == BtnStyle::Danger { BAD } else { ACCENT }, t, 20);
    let fill = lerp(base, hi, t);
    if style == BtnStyle::Primary {
        p.rect_filled(r, CornerRadius::same(20), fill);
        // a cyan sheen across the right half
        p.rect_filled(Rect::from_min_max(r.center_top(), r.right_bottom()).shrink2(Vec2::new(0.0, 0.0)), CornerRadius { nw: 0, sw: 0, ne: 20, se: 20 }, alpha(lerp(fill, ACCENT2, 0.35), 1.0));
        p.rect_filled(Rect::from_min_max(r.center_top() - Vec2::new(20.0, 0.0), r.center_bottom() + Vec2::new(20.0, 0.0)), CornerRadius::ZERO, alpha(lerp(fill, ACCENT2, 0.17), 1.0));
    } else {
        p.rect(r, CornerRadius::same(20), fill, stroke(1.0, lerp(LINE, ACCENT, t)), StrokeKind::Inside);
    }
    if down {
        p.rect_filled(r, CornerRadius::same(20), alpha(Color32::BLACK, 0.18));
    }
    p.galley(r.center() - galley.size() / 2.0, galley, fg);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A small rounded label
fn chip(ui: &mut egui::Ui, text: &str, c: Color32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), prop(12.5), c);
    let (r, resp) = ui.allocate_exact_size(g.size() + Vec2::new(18.0, 8.0), Sense::hover());
    ui.painter().rect(r, CornerRadius::same(10), alpha(c, 0.13), stroke(1.0, alpha(c, 0.35)), StrokeKind::Inside);
    ui.painter().galley(r.min + Vec2::new(9.0, 4.0), g, c);
    resp
}

/// A clickable chip for a function name (calls / called by)
fn fn_chip(ui: &mut egui::Ui, text: &str, c: Color32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), mono(12.5), c);
    let (r, resp) = ui.allocate_exact_size(g.size() + Vec2::new(16.0, 8.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    let r2 = r.translate(Vec2::new(0.0, -1.0 * t));
    ui.painter().rect(r2, CornerRadius::same(8), lerp(alpha(c, 0.08), alpha(c, 0.22), t), stroke(1.0, alpha(c, 0.25 + 0.5 * t)), StrokeKind::Inside);
    ui.painter().galley(r2.min + Vec2::new(8.0, 4.0), g, c);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

// ---------- C syntax colouring ----------

#[derive(Clone, Copy, PartialEq)]
enum Tok {
    Text,
    Kw,
    Type,
    Num,
    Str,
    Com,
    Pun,
    Ident,
}

const KEYWORDS: &[&str] = &[
    "if", "else", "while", "do", "for", "return", "switch", "case", "default", "break", "continue", "goto", "sizeof", "struct", "union", "enum", "typedef", "const", "static",
    "unsigned", "signed", "extern", "volatile", "true", "false", "NULL", "this",
];
const TYPES: &[&str] = &[
    "void", "char", "short", "int", "long", "float", "double", "bool", "uint", "ulong", "ushort", "uchar", "byte", "word", "dword", "qword", "longlong", "ulonglong", "code",
    "undefined", "undefined1", "undefined2", "undefined3", "undefined4", "undefined5", "undefined6", "undefined7", "undefined8", "size_t", "float10", "wchar_t", "sbyte",
    "uint1", "uint2", "uint4", "uint8", "int1", "int2", "int4", "int8", "uint16", "int16", "pointer", "wchar16", "wchar32", "char16_t", "char32_t", "string",
];

fn tokenize(line: &str) -> Vec<(String, Tok)> {
    let b: Vec<char> = line.chars().collect();
    let mut out: Vec<(String, Tok)> = vec![];
    let mut i = 0;
    let push = |out: &mut Vec<(String, Tok)>, s: String, t: Tok| {
        if let Some(last) = out.last_mut() {
            if last.1 == t && matches!(t, Tok::Text | Tok::Pun) {
                last.0.push_str(&s);
                return;
            }
        }
        out.push((s, t));
    };
    while i < b.len() {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'/') {
            push(&mut out, b[i..].iter().collect(), Tok::Com);
            break;
        }
        if c == '/' && b.get(i + 1) == Some(&'*') {
            let mut j = i + 2;
            while j + 1 < b.len() && !(b[j] == '*' && b[j + 1] == '/') {
                j += 1;
            }
            let end = (j + 2).min(b.len());
            push(&mut out, b[i..end].iter().collect(), Tok::Com);
            i = end;
            continue;
        }
        if c == '"' || c == '\'' {
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                if b[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(b.len());
            push(&mut out, b[i..end].iter().collect(), Tok::Str);
            i = end;
            continue;
        }
        if c.is_ascii_digit() {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == '.') {
                j += 1;
            }
            push(&mut out, b[i..j].iter().collect(), Tok::Num);
            i = j;
            continue;
        }
        if c.is_alphabetic() || c == '_' || c == '~' && b.get(i + 1).is_some_and(|x| x.is_alphabetic()) {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_alphanumeric() || b[j] == '_' || b[j] == '$') {
                j += 1;
            }
            let w: String = b[i..j].iter().collect();
            let t = if KEYWORDS.contains(&w.as_str()) {
                Tok::Kw
            } else if TYPES.contains(&w.as_str()) || w.ends_with("_t") {
                Tok::Type
            } else {
                Tok::Ident
            };
            push(&mut out, w, t);
            i = j;
            continue;
        }
        if c.is_whitespace() {
            push(&mut out, c.to_string(), Tok::Text);
        } else {
            push(&mut out, c.to_string(), Tok::Pun);
        }
        i += 1;
    }
    out
}

fn tok_color(t: Tok) -> Color32 {
    match t {
        Tok::Kw => C_KW,
        Tok::Type => C_TYPE,
        Tok::Num => C_NUM,
        Tok::Str => C_STR,
        Tok::Com => C_COM,
        Tok::Pun => C_PUN,
        Tok::Ident | Tok::Text => C_TXT,
    }
}

fn highlight_job(text: &str, size: f32, max_lines: usize) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (n, line) in text.lines().enumerate() {
        if n >= max_lines {
            job.append("…", 0.0, TextFormat::simple(mono(size), DIM));
            break;
        }
        for (s, t) in tokenize(line) {
            job.append(&s, 0.0, TextFormat::simple(mono(size), tok_color(t)));
        }
        job.append("\n", 0.0, TextFormat::simple(mono(size), C_TXT));
    }
    job
}

// ---------- app state ----------

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Overview,
    Code,
    Imports,
    Log,
}

struct Job {
    rx: Receiver<Msg>,
    cancel: Cancel,
    project: Option<PathBuf>,
    what: &'static str,
    title: String,
    stage: String,
    progress: f32,
    lines: Vec<(String, Kind)>,
    started: Instant,
    ended: Option<(Instant, bool)>,
}

struct CodeView {
    dec: Decomp,
    search: String,
    named_only: bool,
    filtered: Vec<usize>,
    current: Option<usize>,
    lines: Vec<Vec<(String, Tok)>>,
    history: Vec<usize>,
    hist_pos: usize,
    scroll_list_to: Option<usize>,
    preview: HashMap<usize, String>,
    imp_search: String,
    imp_sel: Option<usize>,
}

impl CodeView {
    fn new(dec: Decomp) -> Self {
        let mut v = CodeView {
            dec,
            search: String::new(),
            named_only: false,
            filtered: vec![],
            current: None,
            lines: vec![],
            history: vec![],
            hist_pos: 0,
            scroll_list_to: None,
            preview: HashMap::new(),
            imp_search: String::new(),
            imp_sel: None,
        };
        v.refilter();
        // start at the entry point, or the first function with code
        let start = v.dec.by_name.get("_start").or_else(|| v.dec.by_name.get("entry")).copied().or_else(|| v.dec.funcs.iter().position(|f| !f.file.is_empty()));
        if let Some(i) = start {
            v.open(i, true);
        }
        v
    }
    fn refilter(&mut self) {
        let q = self.search.to_lowercase();
        self.filtered = (0..self.dec.funcs.len())
            .filter(|&i| {
                let f = &self.dec.funcs[i];
                !f.file.is_empty()
                    && (!self.named_only || !(f.name.starts_with("FUN_") || f.name.starts_with("thunk_FUN_")))
                    && (q.is_empty() || f.name.to_lowercase().contains(&q) || format!("{:x}", f.addr).contains(&q))
            })
            .collect();
    }
    fn open(&mut self, i: usize, record: bool) {
        if record {
            self.history.truncate(self.hist_pos + if self.history.is_empty() { 0 } else { 1 });
            self.history.push(i);
            self.hist_pos = self.history.len() - 1;
        }
        self.current = Some(i);
        let code = self.dec.code(i);
        self.lines = code.lines().map(tokenize).collect();
        self.scroll_list_to = Some(i);
    }
    fn preview_text(&mut self, i: usize) -> &str {
        if !self.preview.contains_key(&i) {
            let c = self.dec.code(i);
            self.preview.insert(i, c);
        }
        &self.preview[&i]
    }
}

struct App {
    projects: Vec<Project>,
    page: Option<PathBuf>,
    tab: Tab,
    search: String,
    textures: HashMap<PathBuf, Option<egui::TextureHandle>>,
    job: Option<Job>,
    code: Option<(PathBuf, CodeView)>,
    confirm_remove: Option<Instant>,
    ghidra: Option<PathBuf>,
    java_ok: bool,
    toast: Option<(String, Color32, Instant)>,
    test: Option<TestScript>,
    /// the Options window's working copy while it is open
    options: Option<Settings>,
    /// what was last added, to try again after decrypting
    last_add: Option<PathBuf>,
    /// the "needs decrypting" window: the encrypted file, and what to add again
    decrypt: Option<(PathBuf, Option<PathBuf>)>,
    /// the RPCS3 games window: the list and its search text
    rpcs3: Option<(Vec<jobs::Rpcs3Game>, String)>,
    /// the "install the PS3 system software" window
    firmware: bool,
    /// the game waiting for a yes to Microsoft's licence
    licence: Option<(Project, bool)>,
    /// the Studio's icon, for the header
    logo: Option<egui::TextureHandle>,
}

/// PS3DS_TEST="step;step;…" drives the window for hidden UI tests:
/// open:N  rpcs3  decrypt:FILE  tab:code|imports|overview|log  move:X,Y  click:X,Y  find:TEXT  wait:FRAMES  shot:FILE.png  quit
struct TestScript {
    steps: Vec<String>,
    pos: usize,
    wait: u32,
    pointer: Option<Pos2>,
    pending_click: Option<Pos2>,
    shot: Option<String>,
    scroll: Option<f32>,
}

fn setup_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let regular = ["/usr/share/fonts/noto/NotoSans-Regular.ttf", "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", "/usr/share/fonts/google-noto/NotoSans-Regular.ttf", "C:\\Windows\\Fonts\\segoeui.ttf"];
    let boldf = ["/usr/share/fonts/noto/NotoSans-Bold.ttf", "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", "/usr/share/fonts/google-noto/NotoSans-Bold.ttf", "C:\\Windows\\Fonts\\segoeuib.ttf"];
    if let Some(d) = regular.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts.font_data.insert("ui".into(), std::sync::Arc::new(egui::FontData::from_owned(d)));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "ui".into());
    }
    let mut bold_fam = vec![];
    if let Some(d) = boldf.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts.font_data.insert("ui-bold".into(), std::sync::Arc::new(egui::FontData::from_owned(d)));
        bold_fam.push("ui-bold".to_string());
    }
    bold_fam.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(FontFamily::Name("bold".into()), bold_fam);
    ctx.set_fonts(fonts);

    let mut s = (*ctx.style()).clone();
    s.visuals = egui::Visuals::dark();
    let v = &mut s.visuals;
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(12, 16, 26);
    v.faint_bg_color = PANEL;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = alpha(ACCENT, 0.45);
    v.selection.stroke = stroke(1.0, ACCENT);
    v.hyperlink_color = ACCENT2;
    v.window_corner_radius = CornerRadius::same(12);
    v.window_stroke = stroke(1.0, LINE);
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: alpha(Color32::BLACK, 0.55) };
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(8);
    }
    v.widgets.inactive.bg_fill = Color32::from_rgb(40, 52, 80);
    v.widgets.inactive.weak_bg_fill = CARD;
    v.widgets.hovered.bg_fill = CARD_HI;
    v.widgets.hovered.weak_bg_fill = CARD_HI;
    v.widgets.hovered.bg_stroke = stroke(1.0, ACCENT);
    v.widgets.active.bg_fill = alpha(ACCENT, 0.5);
    v.widgets.noninteractive.bg_stroke = stroke(1.0, LINE);
    s.spacing.item_spacing = Vec2::new(10.0, 10.0);
    s.spacing.button_padding = Vec2::new(12.0, 6.0);
    s.spacing.scroll = egui::style::ScrollStyle { bar_width: 8.0, floating: true, ..egui::style::ScrollStyle::floating() };
    s.text_styles.insert(egui::TextStyle::Body, prop(14.5));
    s.text_styles.insert(egui::TextStyle::Button, prop(14.5));
    s.text_styles.insert(egui::TextStyle::Monospace, mono(13.5));
    s.text_styles.insert(egui::TextStyle::Heading, bold(22.0));
    s.animation_time = 0.15;
    ctx.set_style(s);
}

fn load_png(ctx: &egui::Context, path: &Path, max: u32) -> Option<egui::TextureHandle> {
    let img = image::open(path).ok()?;
    let img = if img.width() > max { img.resize(max, max * img.height() / img.width().max(1), image::imageops::FilterType::Triangle) } else { img };
    let rgba = img.to_rgba8();
    let ci = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    Some(ctx.load_texture(path.to_string_lossy(), ci, egui::TextureOptions::LINEAR))
}

fn human_bytes(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MB", b as f64 / 1048576.0)
    } else {
        format!("{:.0} KB", b as f64 / 1024.0)
    }
}
fn human_secs(s: u64) -> String {
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s / 60 % 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        if std::env::var_os("PS3DS_TEST").is_some() {
            eprintln!("test: app created");
        }
        setup_style(&cc.egui_ctx);
        App {
            projects: jobs::list_projects(),
            page: None,
            tab: Tab::Overview,
            search: String::new(),
            textures: HashMap::new(),
            job: None,
            code: None,
            confirm_remove: None,
            ghidra: jobs::ghidra_home(),
            java_ok: jobs::java_home().is_some() || std::process::Command::new("java").arg("-version").output().is_ok(),
            toast: None,
            options: None,
            last_add: None,
            decrypt: None,
            rpcs3: None,
            firmware: false, licence: None,
            logo: None,
            test: std::env::var("PS3DS_TEST").ok().map(|t| TestScript { steps: t.split(';').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(), pos: 0, wait: 20, pointer: None, pending_click: None, shot: None, scroll: None }),
        }
    }

    fn texture(&mut self, ctx: &egui::Context, path: PathBuf, max: u32) -> Option<egui::TextureHandle> {
        self.textures.entry(path.clone()).or_insert_with(|| load_png(ctx, &path, max)).clone()
    }

    fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.ended.is_none())
    }

    fn start_add(&mut self, path: PathBuf) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        self.last_add = Some(path.clone());
        let title = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        std::thread::spawn(move || {
            let r = jobs::add_game(&path, &tx);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel: Cancel::default(), project: None, what: "add", title, stage: "Reading the game".into(), progress: 0.0, lines: vec![], started: Instant::now(), ended: None });
    }

    fn start_decompile(&mut self, p: &Project, export_only: bool) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        let dir = p.dir.clone();
        std::thread::spawn(move || {
            let r = jobs::decompile(&dir, &tx, &c2, export_only);
            let _ = tx.send(Msg::Done(r));
        });
        if self.code.as_ref().is_some_and(|c| c.0 == p.dir) {
            self.code = None;
        }
        self.job = Some(Job { rx, cancel, project: Some(p.dir.clone()), what: "decompile", title: p.title.clone(), stage: "Starting Ghidra".into(), progress: if export_only { 0.5 } else { 0.0 }, lines: vec![], started: Instant::now(), ended: None });
    }

    /// Write a C++ or Rust copy of the decompiled code
    fn start_convert(&mut self, p: &Project, rust: bool) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let dir = p.dir.clone();
        std::thread::spawn(move || {
            let r = if rust { convert::export_rust(&dir, &tx) } else { convert::export_cpp(&dir, &tx) };
            let _ = tx.send(Msg::Done(r));
        });
        let title = format!("{} to {}", p.title, if rust { "Rust" } else { "C++" });
        self.job = Some(Job { rx, cancel: Cancel::default(), project: Some(p.dir.clone()), what: if rust { "rust" } else { "cpp" }, title, stage: "Starting".into(), progress: 0.0, lines: vec![], started: Instant::now(), ended: None });
    }

    /// Compile the decompiled C
    fn start_source(&mut self, p: &Project) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        let dir = p.dir.clone();
        std::thread::spawn(move || {
            let r = srcbuild::build(&dir, &tx, &c2);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel, project: Some(p.dir.clone()), what: "source", title: p.title.clone(), stage: "Starting".into(), progress: 0.02, lines: vec![], started: Instant::now(), ended: None });
    }

    /// Build the native game (and the runtime, the first time)
    fn start_native(&mut self, p: &Project) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        let proj = p.clone();
        std::thread::spawn(move || {
            let r = native::build_game(&proj, &tx, &c2);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel, project: Some(p.dir.clone()), what: "native", title: p.title.clone(), stage: "Starting".into(), progress: 0.02, lines: vec![], started: Instant::now(), ended: None });
    }

    /// Export a Windows folder with <game>.exe
    fn start_export(&mut self, p: &Project, with_game: bool) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        let proj = p.clone();
        std::thread::spawn(move || {
            let r = winexport::export(&proj, with_game, &tx, &c2);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel, project: Some(p.dir.clone()), what: "exe", title: p.title.clone(), stage: "Starting".into(), progress: 0.02, lines: vec![], started: Instant::now(), ended: None });
    }

    /// Export <game>.AppImage
    fn start_appimage(&mut self, p: &Project, with_game: bool) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        let proj = p.clone();
        std::thread::spawn(move || {
            let r = appimage::export(&proj, with_game, &tx, &c2);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel, project: Some(p.dir.clone()), what: "appimage", title: p.title.clone(), stage: "Starting".into(), progress: 0.02, lines: vec![], started: Instant::now(), ended: None });
    }

    fn start_recomp(&mut self, p: &Project, from_source: bool) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        let proj = p.clone();
        std::thread::spawn(move || {
            let r = recomp::recompile(&proj, from_source, &tx, &c2);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel, project: Some(p.dir.clone()), what: if from_source { "gamesource" } else { "recomp" }, title: p.title.clone(), stage: "Starting".into(), progress: 0.01, lines: vec![], started: Instant::now(), ended: None });
    }

    fn start_firmware(&mut self, pup: PathBuf) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            let r = native::install_firmware(&pup, &tx, &c2);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel, project: None, what: "firmware", title: "PS3 system software".into(), stage: "Installing".into(), progress: 0.3, lines: vec![], started: Instant::now(), ended: None });
    }

    fn start_refresh_names(&mut self) {
        if self.busy() {
            self.toast("Wait for the current job to finish first", WARN);
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let r = jobs::refresh_nids(&tx);
            let _ = tx.send(Msg::Done(r));
        });
        self.job = Some(Job { rx, cancel: Cancel::default(), project: None, what: "names", title: "PS3 library function names".into(), stage: "Downloading".into(), progress: 0.3, lines: vec![], started: Instant::now(), ended: None });
    }

    fn toast(&mut self, s: &str, c: Color32) {
        self.toast = Some((s.to_string(), c, Instant::now()));
    }

    fn poll_job(&mut self) {
        let mut finished: Option<Result<PathBuf, String>> = None;
        if let Some(j) = &mut self.job {
            while let Ok(m) = j.rx.try_recv() {
                match m {
                    Msg::Line(s, k) => {
                        if s.starts_with("Analysis finished, decompiling") {
                            j.stage = "Decompiling every function".into();
                            j.progress = j.progress.max(0.5);
                        }
                        j.lines.push((s, k));
                    }
                    Msg::Stage(s) => j.stage = s,
                    Msg::Progress(p) => j.progress = p,
                    Msg::Done(r) => finished = Some(r),
                }
            }
            // while Ghidra analyses there is no progress report: creep towards the halfway mark
            if j.ended.is_none() && j.what == "decompile" && j.progress < 0.5 && j.stage != "Writing the C again" {
                let secs = j.started.elapsed().as_secs_f32();
                j.progress = j.progress.max(0.48 * (1.0 - (-secs / 1500.0).exp()));
            }
        }
        if let Some(r) = finished {
            let j = self.job.as_mut().unwrap();
            j.ended = Some((Instant::now(), r.is_ok()));
            match &r {
                Ok(dir) => {
                    j.progress = 1.0;
                    j.stage = match j.what { "add" => "Added".into(), "recomp" => "Game recompiled to .exe".into(), "names" => "Names updated".into(), "cpp" => "C++ copy written".into(), "rust" => "Rust copy written".into(), "native" => "Native game built".into(), "exe" => "Windows .exe exported".into(), "appimage" => "AppImage exported".into(), "source" => "Built from source".into(), "gamesource" => "Game built from source".into(), "firmware" => "System software installed".into(), _ => "Decompiled".into() };
                    if j.project.is_none() && j.what == "add" {
                        j.project = Some(dir.clone());
                    }
                }
                Err(e) if e.starts_with(native::FIRMWARE_MARK) => {
                    j.stage = "Needs the PS3 system software".into();
                    j.lines.push((e[native::FIRMWARE_MARK.len()..].to_string(), Kind::Warn));
                    self.firmware = true;
                }
                Err(e) if e.starts_with(ps3::ENCRYPTED) => {
                    // show the RPCS3 steps instead of a bare error
                    let (msg, file) = e[ps3::ENCRYPTED.len()..].split_once('\n').unwrap_or((&e[ps3::ENCRYPTED.len()..], ""));
                    j.stage = "Needs decrypting".into();
                    j.lines.push((msg.to_string(), Kind::Warn));
                    let file = if file.is_empty() { self.last_add.clone().unwrap_or_default() } else { PathBuf::from(file) };
                    self.decrypt = Some((file, self.last_add.clone()));
                }
                Err(e) => {
                    j.stage = if e == "stopped" { "Stopped".into() } else { "Failed".into() };
                    j.lines.push((e.clone(), if e == "stopped" { Kind::Warn } else { Kind::Err }));
                }
            }
            if let Some(p) = &j.project {
                let text: String = j.lines.iter().map(|(s, _)| format!("{s}\n")).collect();
                let _ = std::fs::create_dir_all(p.join("logs"));
                let _ = std::fs::write(p.join("logs/last-job.log"), text);
            }
            let what = j.what;
            self.projects = jobs::list_projects();
            if let (Ok(dir), "add") = (&r, what) {
                self.textures.retain(|k, _| !k.starts_with(dir));
                self.page = Some(dir.clone());
                self.tab = Tab::Overview;
                self.toast("Game added. Press Decompile to start", GOOD);
            } else if r.is_ok() && what == "decompile" {
                self.toast("Decompiling finished: open the Code tab", GOOD);
            }
        }
    }
}

// ---------- pages ----------

impl App {
    fn top_bar(&mut self, ctx: &egui::Context) {
        if self.logo.is_none() {
            if let Ok(i) = image::load_from_memory(include_bytes!("../assets/icon.png")) {
                let i = i.to_rgba8();
                let img = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i);
                self.logo = Some(ctx.load_texture("studio-logo", img, egui::TextureOptions::LINEAR));
            }
        }
        let logo_tex = self.logo.clone();
        egui::TopBottomPanel::top("bar").exact_height(64.0).frame(egui::Frame::new().fill(PANEL)).show(ctx, |ui| {
            let r = ui.max_rect();
            gradient(ui.painter(), Rect::from_min_max(Pos2::new(r.left(), r.bottom() - 2.0), r.right_bottom()), ACCENT, ACCENT2, true);
            // logo
            let logo = Rect::from_min_size(r.min + Vec2::new(20.0, 13.0), Vec2::splat(38.0));
            let lp = ui.painter();
            match &logo_tex {
                Some(t) => {
                    lp.image(t.id(), logo.expand(3.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    lp.rect_filled(logo, CornerRadius::same(10), ACCENT);
                    lp.text(logo.center(), Align2::CENTER_CENTER, "PS3", bold(13.0), Color32::WHITE);
                }
            }
            lp.text(logo.right_center() + Vec2::new(14.0, -9.0), Align2::LEFT_CENTER, "PS3 Decomp Studio", bold(19.0), TEXT);
            lp.text(logo.right_center() + Vec2::new(14.0, 11.0), Align2::LEFT_CENTER, "Turn your PS3 games into readable C with Ghidra", prop(12.5), DIM);
            // tool status on the right
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(Rect::from_min_max(Pos2::new(r.right() - 360.0, r.top()), Pos2::new(r.right() - 20.0, r.bottom()))), |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (txt, c, tip) = match (&self.ghidra, self.java_ok) {
                        (Some(g), true) => ("Ghidra ready".to_string(), GOOD, format!("Ghidra: {}", g.display())),
                        (Some(_), false) => ("Java missing".to_string(), WARN, "Install a JDK 21 or newer (or unpack one into ~/.local/opt)".to_string()),
                        (None, _) => ("Ghidra not found".to_string(), BAD, "Unpack Ghidra 11.2+ into ~/.local/opt, or set GHIDRA_HOME".to_string()),
                    };
                    let r = chip(ui, &format!("     {txt}"), c).on_hover_text(tip);
                    let pulse = 0.6 + 0.4 * (ui.input(|i| i.time) as f32 * 2.5).sin().abs();
                    ui.painter().circle_filled(r.rect.left_center() + Vec2::new(13.0, 0.0), 4.0, alpha(c, pulse));
                    ui.painter().circle_filled(r.rect.left_center() + Vec2::new(13.0, 0.0), 7.0, alpha(c, 0.18 * pulse));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
                    ui.add_space(4.0);
                    let r = button(ui, "      Options", BtnStyle::Plain, true, 0.0).on_hover_text("Settings to try when a game won't decompile");
                    gear(ui.painter(), r.rect.left_center() + Vec2::new(24.0, if r.is_pointer_button_down_on() { 1.0 } else { 0.0 }), ui.input(|i| i.time) as f32 * if r.hovered() { 1.5 } else { 0.0 }, TEXT);
                    if r.hovered() {
                        ui.ctx().request_repaint();
                    }
                    if r.clicked() {
                        self.options = Some(Settings::load());
                    }
                });
            });
        });
    }

    fn job_bar(&mut self, ctx: &egui::Context) {
        let Some(j) = &self.job else { return };
        if let Some((t, ok)) = j.ended {
            if ok && t.elapsed().as_secs() > 8 {
                self.job = None;
                return;
            }
        }
        let mut close = false;
        let mut stop = false;
        let mut open: Option<PathBuf> = None;
        let mut open_options = false;
        egui::TopBottomPanel::bottom("job").frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(20, 12))).show(ctx, |ui| {
            let j = self.job.as_ref().unwrap();
            let r = ui.max_rect();
            ui.painter().hline(r.x_range().expand(20.0), r.top() - 12.0, stroke(1.0, LINE));
            ui.horizontal(|ui| {
                let c = match j.ended {
                    None => ACCENT2,
                    Some((_, true)) => GOOD,
                    Some((_, false)) => if j.stage == "Stopped" { WARN } else { BAD },
                };
                let (sr, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                let pc = sr.center();
                if j.ended.is_none() {
                    // a spinning arc
                    let a0 = j.started.elapsed().as_secs_f32() * 5.0;
                    let pts: Vec<Pos2> = (0..=24).map(|k| { let a = a0 + k as f32 / 24.0 * 4.4; pc + Vec2::new(a.cos(), a.sin()) * 10.0 }).collect();
                    ui.painter().circle_stroke(pc, 10.0, stroke(3.0, alpha(c, 0.15)));
                    ui.painter().add(egui::Shape::line(pts, stroke(3.0, c)));
                } else {
                    ui.painter().circle_filled(pc, 12.0, c);
                    if j.ended.unwrap().1 {
                        ui.painter().add(egui::Shape::line(vec![pc + Vec2::new(-5.0, 0.0), pc + Vec2::new(-1.5, 4.0), pc + Vec2::new(5.5, -4.0)], stroke(2.5, Color32::WHITE)));
                    } else {
                        ui.painter().line_segment([pc + Vec2::splat(-4.5), pc + Vec2::splat(4.5)], stroke(2.5, Color32::WHITE));
                        ui.painter().line_segment([pc + Vec2::new(-4.5, 4.5), pc + Vec2::new(4.5, -4.5)], stroke(2.5, Color32::WHITE));
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(egui::RichText::new(format!("{} · {}", j.stage, j.title)).font(bold(15.0)));
                    let last = j.lines.last().map(|l| l.0.as_str()).unwrap_or("");
                    ui.label(egui::RichText::new(last).font(prop(12.5)).color(DIM));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if j.ended.is_none() {
                        if button(ui, "Stop", BtnStyle::Danger, true, 90.0).clicked() {
                            stop = true;
                        }
                    } else {
                        if button(ui, "Close", BtnStyle::Plain, true, 90.0).clicked() {
                            close = true;
                        }
                        if j.ended.is_some_and(|e| !e.1) && j.stage != "Stopped" && button(ui, "Options", BtnStyle::Primary, true, 100.0).on_hover_text("Settings to try when a game won't decompile").clicked() {
                            open_options = true;
                        }
                        if let Some(p) = &j.project {
                            if button(ui, "Open game", BtnStyle::Plain, true, 110.0).clicked() {
                                open = Some(p.clone());
                            }
                        }
                    }
                    ui.label(egui::RichText::new(human_secs(j.ended.map(|e| e.0).unwrap_or_else(Instant::now).duration_since(j.started).as_secs())).color(DIM).font(mono(13.0)));
                });
            });
            // progress track with a moving shine while busy
            let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(bar, CornerRadius::same(4), CARD);
            let fill = Rect::from_min_size(bar.min, Vec2::new(bar.width() * j.progress.clamp(0.0, 1.0), bar.height()));
            if fill.width() > 1.0 {
                p.rect_filled(fill, CornerRadius::same(4), ACCENT);
                gradient(p, fill.shrink2(Vec2::new(3.0, 0.0)), alpha(ACCENT, 0.0), alpha(ACCENT2, 0.9), true);
            }
            if j.ended.is_none() {
                let t = (j.started.elapsed().as_secs_f32() * 0.6).fract();
                let x = bar.left() + bar.width() * t;
                let shine = Rect::from_min_max(Pos2::new((x - 60.0).max(bar.left()), bar.top()), Pos2::new(x.min(bar.right()), bar.bottom()));
                gradient(p, shine, alpha(Color32::WHITE, 0.0), alpha(Color32::WHITE, 0.25), true);
            }
        });
        if stop {
            if let Some(j) = &self.job {
                j.cancel.cancel();
            }
        }
        if close {
            self.job = None;
        }
        if open_options {
            self.options = Some(Settings::load());
        }
        if let Some(p) = open {
            self.page = Some(p);
            self.tab = Tab::Overview;
        }
    }

    fn library(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Your games").font(bold(26.0)));
            ui.label(egui::RichText::new(format!("{}", self.projects.len())).font(bold(16.0)).color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Add a file…", BtnStyle::Plain, !self.busy(), 0.0)
                    .on_hover_text("One executable: RPCS3's decrypted EBOOT.elf, a .prx module, or a debug EBOOT.BIN")
                    .clicked()
                {
                    if let Some(f) = rfd::FileDialog::new().add_filter("PS3 executable", &["elf", "prx", "bin", "self", "sprx"]).pick_file() {
                        self.start_add(f);
                    }
                }
                if button(ui, "RPCS3 games", BtnStyle::Plain, true, 0.0)
                    .on_hover_text("Pick from the games in RPCS3's list, and see which ones still need decrypting")
                    .clicked()
                {
                    self.rpcs3 = Some((jobs::rpcs3_games(), String::new()));
                }
                if button(ui, "+  Add a game folder", BtnStyle::Primary, !self.busy(), 0.0)
                    .on_hover_text("The game's folder: the one with PS3_GAME, or an installed game with PARAM.SFO and USRDIR")
                    .clicked()
                {
                    if let Some(f) = rfd::FileDialog::new().pick_folder() {
                        self.start_add(f);
                    }
                }
                ui.add_space(8.0);
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("🔍  Search games").desired_width(220.0).margin(egui::Margin::symmetric(10, 8)));
            });
        });
        ui.add_space(14.0);

        let q = self.search.to_lowercase();
        let shown: Vec<Project> = self.projects.iter().filter(|p| q.is_empty() || p.title.to_lowercase().contains(&q) || p.id.to_lowercase().contains(&q)).cloned().collect();
        let running = self.job.as_ref().filter(|j| j.ended.is_none()).and_then(|j| j.project.clone());
        let (cw, ch, gap) = (200.0, 272.0, 22.0);
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            ui.add_space(6.0);
            let cols = (((ui.available_width() - 12.0 + gap) / (cw + gap)).floor() as usize).max(1);
            let n = shown.len() + 1;
            for row in 0..n.div_ceil(cols) {
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.x = gap;
                    for c in 0..cols {
                        let i = row * cols + c;
                        if i < shown.len() {
                            let p = &shown[i];
                            let tex = self.texture(&ctx, p.dir.join("icon.png"), 256);
                            if self.game_card(ui, p, tex, running.as_ref() == Some(&p.dir), Vec2::new(cw, ch)).clicked() {
                                self.page = Some(p.dir.clone());
                                self.tab = if p.decompiled { Tab::Code } else { Tab::Overview };
                            }
                        } else if i == shown.len() && self.add_card(ui, Vec2::new(cw, ch)).clicked() && !self.busy() {
                            if let Some(f) = rfd::FileDialog::new().pick_folder() {
                                self.start_add(f);
                            }
                        }
                    }
                });
                ui.add_space(gap - 6.0);
            }
            if self.projects.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("Drop a PS3 game folder anywhere on this window, press Add, or pick one from RPCS3 games.").color(DIM).font(prop(15.0)));
                    ui.label(egui::RichText::new("Encrypted games are decrypted with RPCS3 first: the Studio shows you how. It never changes your game files.").color(DIM).font(prop(13.0)));
                });
            }
        });
    }

    fn game_card(&self, ui: &mut egui::Ui, p: &Project, tex: Option<egui::TextureHandle>, running: bool, size: Vec2) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let t = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.18);
        let press = if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 };
        let r = rect.translate(Vec2::new(0.0, -6.0 * t + 2.0 * press));
        let painter = ui.painter();
        // shadow + glow
        painter.rect_filled(r.translate(Vec2::new(0.0, 6.0 + 6.0 * t)), CornerRadius::same(16), alpha(Color32::BLACK, 0.35 + 0.15 * t));
        glow(painter, r, ACCENT, t, 16);
        painter.rect(r, CornerRadius::same(16), lerp(CARD, CARD_HI, t), stroke(1.0 + t, lerp(LINE, ACCENT, t)), StrokeKind::Inside);
        // artwork
        let art = Rect::from_min_size(r.min + Vec2::new(10.0, 10.0), Vec2::splat(size.x - 20.0));
        match &tex {
            Some(tx) => {
                // PS3 icons are wide (320 x 176): show the whole icon over a soft backdrop of itself
                let sz = tx.size_vec2();
                let fit = (art.width() / sz.x).min(art.height() / sz.y);
                let shown = Rect::from_center_size(art.center(), sz * fit);
                egui::Image::new(tx).corner_radius(10).tint(alpha(Color32::WHITE, 0.22)).paint_at(ui, art);
                ui.painter().rect_filled(art, CornerRadius::same(10), alpha(BG, 0.45));
                egui::Image::new(tx).corner_radius(6).paint_at(ui, shown.expand(-2.0 + 6.0 * t).intersect(art));
                ui.painter().rect_filled(art, CornerRadius::same(10), alpha(Color32::WHITE, 0.04 * t));
            }
            None => {
                gradient(painter, art.shrink(1.0), lerp(ACCENT, BG, 0.55), lerp(ACCENT2, BG, 0.7), false);
                let initials: String = p.title.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
                painter.text(art.center(), Align2::CENTER_CENTER, initials.to_uppercase(), bold(48.0), alpha(Color32::WHITE, 0.85));
            }
        }
        let painter = ui.painter();
        // status pill
        let (st, sc) = if running { ("Working…", WARN) } else if p.decompiled { ("Decompiled", GOOD) } else { ("Ready", ACCENT) };
        let g = painter.layout_no_wrap(st.into(), bold(11.5), Color32::WHITE);
        let pill = Rect::from_min_size(Pos2::new(art.right() - g.size().x - 26.0, art.top() + 8.0), g.size() + Vec2::new(18.0, 8.0));
        painter.rect_filled(pill, CornerRadius::same(10), alpha(lerp(sc, Color32::BLACK, 0.35), 0.92));
        painter.galley(pill.min + Vec2::new(9.0, 4.0), g, Color32::WHITE);
        // text
        let tg = painter.layout(p.title.clone(), bold(15.0), TEXT, size.x - 20.0);
        let ty = art.bottom() + 10.0;
        let first_line = tg.rows.first().map(|r| r.glyphs.len()).unwrap_or(0);
        let title = if tg.rows.len() > 1 { format!("{}…", p.title.chars().take(first_line.saturating_sub(1)).collect::<String>()) } else { p.title.clone() };
        painter.text(Pos2::new(art.left(), ty), Align2::LEFT_TOP, title, bold(15.0), TEXT);
        let sub = if p.decompiled { format!("{}  ·  {} functions", if p.id.is_empty() { &p.file } else { &p.id }, p.functions) } else { format!("{}  ·  {}", if p.id.is_empty() { &p.file } else { &p.id }, human_bytes(p.code_bytes)) };
        painter.text(Pos2::new(art.left(), ty + 22.0), Align2::LEFT_TOP, sub, prop(12.5), DIM);
        resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("{}\n{}", p.title, p.source))
    }

    fn add_card(&self, ui: &mut egui::Ui, size: Vec2) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let t = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.18);
        let r = rect.translate(Vec2::new(0.0, -6.0 * t));
        let p = ui.painter();
        glow(p, r, ACCENT2, t * 0.7, 16);
        p.rect_filled(r, CornerRadius::same(16), lerp(alpha(CARD, 0.4), CARD, t));
        // dashed outline
        let c = lerp(LINE, ACCENT2, t);
        let rr = r.shrink(2.0);
        let mut x = rr.left() + 16.0;
        while x < rr.right() - 16.0 {
            let e = (x + 10.0).min(rr.right() - 16.0);
            p.hline(x..=e, rr.top(), stroke(1.5, c));
            p.hline(x..=e, rr.bottom(), stroke(1.5, c));
            x += 18.0;
        }
        let mut y = rr.top() + 16.0;
        while y < rr.bottom() - 16.0 {
            let e = (y + 10.0).min(rr.bottom() - 16.0);
            p.vline(rr.left(), y..=e, stroke(1.5, c));
            p.vline(rr.right(), y..=e, stroke(1.5, c));
            y += 18.0;
        }
        let cc = r.center() - Vec2::new(0.0, 18.0);
        p.circle_filled(cc, 28.0 + 3.0 * t, lerp(alpha(ACCENT2, 0.12), alpha(ACCENT2, 0.28), t));
        p.text(cc, Align2::CENTER_CENTER, "+", bold(34.0), lerp(DIM, Color32::WHITE, t));
        p.text(cc + Vec2::new(0.0, 50.0), Align2::CENTER_CENTER, "Add a game", bold(15.0), lerp(DIM, TEXT, t));
        p.text(cc + Vec2::new(0.0, 72.0), Align2::CENTER_CENTER, "or drop its folder here", prop(12.5), DIM);
        resp.on_hover_cursor(CursorIcon::PointingHand)
    }

    fn tabs(&mut self, ui: &mut egui::Ui, decompiled: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (t, name) in [(Tab::Overview, "Overview"), (Tab::Code, "Code"), (Tab::Imports, "System calls"), (Tab::Log, "Log")] {
                let enabled = decompiled || matches!(t, Tab::Overview | Tab::Log);
                let g = ui.painter().layout_no_wrap(name.into(), bold(15.0), TEXT);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 32.0, 40.0), if enabled { Sense::click() } else { Sense::hover() });
                let sel = self.tab == t;
                let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), enabled && resp.hovered(), 0.12);
                let s = ui.ctx().animate_bool_with_time(resp.id.with("s"), sel, 0.2);
                let p = ui.painter();
                p.rect_filled(r.shrink2(Vec2::new(0.0, 4.0)), CornerRadius::same(10), alpha(CARD_HI, 0.8 * h.max(0.0)));
                let col = if !enabled { alpha(DIM, 0.45) } else { lerp(lerp(DIM, TEXT, h), Color32::WHITE, s) };
                p.galley(r.center() - g.size() / 2.0, g, col);
                if s > 0.0 {
                    let w = (r.width() - 24.0) * s;
                    let u = Rect::from_center_size(Pos2::new(r.center().x, r.bottom() - 2.0), Vec2::new(w, 3.0));
                    gradient(p, u, ACCENT, ACCENT2, true);
                }
                let resp = if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp.on_hover_text("Decompile the game first") };
                if resp.clicked() {
                    self.tab = t;
                }
            }
        });
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.top(), stroke(1.0, LINE));
        ui.add_space(12.0);
    }

    fn game_page(&mut self, ui: &mut egui::Ui, dir: PathBuf) {
        let ctx = ui.ctx().clone();
        let Some(p) = self.projects.iter().find(|p| p.dir == dir).cloned() else {
            self.page = None;
            return;
        };
        // hero banner
        let full = ui.available_rect_before_wrap();
        // the banner folds into a slim strip on the Code and System calls tabs, to leave room for code
        let k = ctx.animate_bool_with_time(egui::Id::new("compact-hero"), matches!(self.tab, Tab::Code | Tab::Imports), 0.25);
        let hero = Rect::from_min_size(full.min, Vec2::new(full.width(), 210.0 - 126.0 * k));
        ui.allocate_rect(hero, Sense::hover());
        let pic = self.texture(&ctx, dir.join("pic.png"), 1280);
        let icon = self.texture(&ctx, dir.join("icon.png"), 256);
        {
            let painter = ui.painter().with_clip_rect(hero);
            match &pic {
                Some(t) => {
                    // cover: crop the picture to the banner's aspect
                    let [w, h] = t.size();
                    let (ia, ra) = (w as f32 / h as f32, hero.width() / hero.height());
                    let uv = if ia > ra { let f = ra / ia; Rect::from_min_max(Pos2::new(0.5 - f / 2.0, 0.0), Pos2::new(0.5 + f / 2.0, 1.0)) } else { let f = ia / ra; Rect::from_min_max(Pos2::new(0.0, 0.3 - f * 0.3), Pos2::new(1.0, 0.3 + f * 0.7)) };
                    painter.image(t.id(), hero, uv, Color32::from_gray(170));
                }
                None => gradient(&painter, hero, lerp(ACCENT, BG, 0.6), lerp(ACCENT2, BG, 0.8), true),
            }
            gradient(&painter, Rect::from_min_max(Pos2::new(hero.left(), hero.top() + 40.0), hero.right_bottom()), alpha(BG, 0.0), BG, false);
            gradient(&painter, hero, alpha(BG, 0.75), alpha(BG, 0.0), true);
        }
        let ir = Rect::from_min_size(Pos2::new(hero.left() + 24.0 + 130.0 * k, hero.top() + 60.0 - 46.0 * k), Vec2::splat(130.0 - 74.0 * k));
        ui.painter().rect_filled(ir.translate(Vec2::new(0.0, 6.0)), CornerRadius::same(14), alpha(Color32::BLACK, 0.5));
        match &icon {
            Some(t) => {
                egui::Image::new(t).corner_radius(14).paint_at(ui, ir);
            }
            None => gradient(ui.painter(), ir, ACCENT, ACCENT2, false),
        }
        ui.painter().rect_stroke(ir, CornerRadius::same(14), stroke(1.5, alpha(Color32::WHITE, 0.25)), StrokeKind::Outside);
        let tx = ir.right() + 22.0;
        ui.painter().text(Pos2::new(tx, ir.top() + 34.0 - 20.0 * k), Align2::LEFT_CENTER, &p.title, bold(30.0 - 8.0 * k), Color32::WHITE);
        // chips under the title
        let chips_rect = Rect::from_min_size(Pos2::new(tx, ir.top() + 62.0 - 34.0 * k), Vec2::new(hero.right() - tx - 20.0, 30.0));
        ui.new_child(egui::UiBuilder::new().max_rect(chips_rect)).scope(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if !p.id.is_empty() {
                    chip(ui, &p.id, ACCENT2);
                }
                if !p.version.is_empty() {
                    chip(ui, &format!("v{}", p.version), DIM);
                }
                chip(ui, &p.file, DIM);
                chip(ui, &p.kind, DIM);
                if p.decompiled {
                    chip(ui, "Decompiled", GOOD);
                }
            });
        });
        // back button over the banner
        ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(hero.min + Vec2::new(18.0, 14.0), Vec2::new(160.0, 44.0)))).scope(|ui| {
            if button(ui, "◀  Library", BtnStyle::Plain, true, 0.0).clicked() {
                self.page = None;
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            self.tabs(ui, p.decompiled);
        });
        egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 8 }).show(ui, |ui| match self.tab {
            Tab::Overview => self.overview(ui, &p),
            Tab::Code => self.code_tab(ui, &p),
            Tab::Imports => self.imports_tab(ui, &p),
            Tab::Log => self.log_tab(ui, &p),
        });
    }

    fn stat_tile(ui: &mut egui::Ui, label: &str, value: &str, sub: &str, c: Color32, w: f32) {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 96.0), Sense::hover());
        let t = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.15);
        let r = r.translate(Vec2::new(0.0, -3.0 * t));
        let p = ui.painter();
        glow(p, r, c, t * 0.8, 14);
        p.rect(r, CornerRadius::same(14), lerp(CARD, CARD_HI, t), stroke(1.0, lerp(LINE, c, t)), StrokeKind::Inside);
        p.rect_filled(Rect::from_min_size(r.min + Vec2::new(0.0, 18.0), Vec2::new(4.0, 60.0)), CornerRadius { ne: 3, se: 3, nw: 0, sw: 0 }, c);
        p.text(r.min + Vec2::new(20.0, 16.0), Align2::LEFT_TOP, label, prop(13.0), DIM);
        p.text(r.min + Vec2::new(20.0, 36.0), Align2::LEFT_TOP, value, bold(26.0), TEXT);
        p.text(r.min + Vec2::new(20.0, 70.0), Align2::LEFT_TOP, sub, prop(12.0), DIM);
    }

    fn overview(&mut self, ui: &mut egui::Ui, p: &Project) {
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            let w = ((ui.available_width() - 3.0 * 14.0) / 4.0).max(150.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                Self::stat_tile(ui, "Code", &human_bytes(p.code_bytes), &if p.sdk.is_empty() { "Cell PPU (PowerPC 64) code".to_string() } else { format!("Cell PPU code · SDK {}", p.sdk) }, ACCENT, w);
                let (fv, fs) = if p.decompiled { (p.functions.to_string(), "decompiled to C".to_string()) } else if p.found > 0 { (p.found.to_string(), "listed in the game's table".to_string()) } else { ("—".into(), "decompile to find them".to_string()) };
                Self::stat_tile(ui, "Functions", &fv, &fs, GOOD, w);
                let pct = if p.imports > 0 { p.named_imports * 100 / p.imports } else { 0 };
                Self::stat_tile(ui, "Library calls", &p.imports.to_string(), &format!("{pct}% named · {} libraries", p.libs), ACCENT2, w);
                Self::stat_tile(ui, "Kernel calls", &p.syscalls.to_string(), "direct LV2 calls, named", WARN, w);
            });
            ui.add_space(18.0);
            let running_here = self.job.as_ref().is_some_and(|j| j.ended.is_none() && j.project.as_ref() == Some(&p.dir));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let can = !self.busy() && self.ghidra.is_some();
                let label = if running_here && self.job.as_ref().is_some_and(|j| j.what == "decompile") { "Decompiling…" } else if p.decompiled { "↻  Decompile again" } else { "▶  Decompile" };
                let r = button(ui, label, BtnStyle::Primary, can, 200.0);
                let r = if self.ghidra.is_none() { r.on_hover_text("Ghidra was not found: see the status at the top right") } else { r.on_hover_text("Runs Ghidra on every CPU core. Your game files are only read.") };
                if r.clicked() {
                    self.start_decompile(p, false);
                }
                if p.decompiled && button(ui, "Browse the code", BtnStyle::Plain, true, 0.0).clicked() {
                    self.tab = Tab::Code;
                }
                if button(ui, "Open project folder", BtnStyle::Plain, true, 0.0).clicked() {
                    jobs::open_folder(&p.dir);
                }
                if p.dir.join("ghidra/ps3.gpr").exists() && !running_here
                    && button(ui, "Write the C again", BtnStyle::Plain, !self.busy(), 0.0)
                        .on_hover_text("Keeps Ghidra's finished analysis and only writes the C again, using the current Options. Quick: try it after raising the time limit.")
                        .clicked()
                {
                    self.start_decompile(p, true);
                }
                if p.decompiled && button(ui, "Open the C files", BtnStyle::Plain, true, 0.0).clicked() {
                    jobs::open_folder(&p.dir.join("decomp/src"));
                }
                let armed = self.confirm_remove.is_some_and(|t| t.elapsed().as_secs() < 4);
                let rl = if armed { "Click again to remove" } else { "Remove" };
                if button(ui, rl, BtnStyle::Danger, !running_here, 0.0).on_hover_text("Deletes this project's Studio files. Your game files are not touched.").clicked() {
                    if armed {
                        let _ = std::fs::remove_dir_all(&p.dir);
                        self.projects = jobs::list_projects();
                        self.page = None;
                        self.code = None;
                        self.confirm_remove = None;
                        self.toast("Project removed", DIM);
                    } else {
                        self.confirm_remove = Some(Instant::now());
                    }
                }
            });
            if p.decompiled {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.label(egui::RichText::new("Other languages").color(DIM));
                    for (rust, label, folder, tip) in [
                        (false, "C  ▶  C++", "decomp-cpp", "Writes decomp-cpp: the same code as .cpp files with a header that defines Ghidra's types and declares every function and global. For reading and editing in an IDE."),
                        (true, "C  ▶  Rust", "decomp-rust", "Writes decomp-rust: every function translated into unsafe Rust (casts become `as`, loops become loop/while). For reading: it doesn't build into the game."),
                    ] {
                        let have = p.dir.join(folder).exists();
                        if button(ui, label, BtnStyle::Plain, !self.busy(), 0.0).on_hover_text(tip).clicked() {
                            self.start_convert(p, rust);
                        }
                        if have && fn_chip(ui, &format!("Open {folder}"), ACCENT2).clicked() {
                            jobs::open_folder(&p.dir.join(folder));
                        }
                    }
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.label(egui::RichText::new("Compile the C").color(DIM));
                    if recomp::has_source(p) {
                        self.game_source(ui, p);
                    }
                    let own = recomp::has_source(p);
                    let here = self.job.as_ref().is_some_and(|j| j.ended.is_none() && j.project.as_ref() == Some(&p.dir) && j.what == "source");
                    if button(ui, if here { "Building…" } else if own { "Check Ghidra's C" } else { "Build from source" }, BtnStyle::Plain, !self.busy(), 0.0).on_hover_text("Compiles the C in decomp/src with clang, with your changes in it, and lists every function the compiler refuses. It makes a library of compiled functions (build-source/game.a), not a playable game: use the buttons below for that.").clicked() {
                        self.start_source(p);
                    }
                    if let Some(s) = srcbuild::summary(&p.dir) {
                        ui.label(egui::RichText::new(format!("{s} compiled")).color(GOOD));
                        if fn_chip(ui, "Open the report", TEXT).clicked() {
                            jobs::open_folder(&srcbuild::report(&p.dir));
                        }
                        if fn_chip(ui, "Open build-source", ACCENT2).clicked() {
                            jobs::open_folder(&srcbuild::dir(&p.dir));
                        }
                    }
                });
            }
            ui.add_space(18.0);
            self.native_card(ui, p);
            ui.add_space(14.0);
            self.recomp_card(ui, p);
            ui.add_space(18.0);
            egui::Frame::new().fill(PANEL).corner_radius(14).stroke(stroke(1.0, LINE)).inner_margin(18).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new("What Decompile does").font(bold(16.0)));
                ui.add_space(4.0);
                for (n, s) in [
                    "The Studio read the game's function table, its TOC (the r2 register) and its import stubs, so every library and kernel call has its real name.",
                    "Ghidra analyses the Cell PPU code to find the rest: data, types and how the functions connect. This is the long part.",
                    "Every function is then decompiled to C on all your CPU cores, into decomp/src next to an index.",
                    "Browse it in the Code tab: hover a function name to preview it, click it to jump there.",
                ]
                .iter()
                .enumerate()
                {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 11.0, alpha(ACCENT, 0.25));
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, (n + 1).to_string(), bold(12.5), TEXT);
                        ui.label(egui::RichText::new(*s).color(DIM));
                    });
                }
                ui.add_space(4.0);
                ui.label(egui::RichText::new(format!("Source: {}", p.source)).font(prop(12.5)).color(alpha(DIM, 0.8)));
            });
        });
    }

    fn ensure_code(&mut self, p: &Project) -> bool {
        if self.code.as_ref().is_some_and(|c| c.0 == p.dir) {
            return true;
        }
        match jobs::load_decomp(&p.dir) {
            Some(d) => {
                self.code = Some((p.dir.clone(), CodeView::new(d)));
                true
            }
            None => false,
        }
    }

    fn code_tab(&mut self, ui: &mut egui::Ui, p: &Project) {
        if !self.ensure_code(p) {
            ui.label("The decompiled code could not be read. Decompile the game again.");
            return;
        }
        let (_, cv) = self.code.as_mut().unwrap();
        let mut goto: Option<usize> = None;
        let avail = ui.available_size();
        ui.horizontal_top(|ui| {
            // ----- function list -----
            let lw = 330.0;
            ui.allocate_ui_with_layout(Vec2::new(lw, avail.y), Layout::top_down(Align::Min), |ui| {
                egui::Frame::new().fill(PANEL).corner_radius(14).stroke(stroke(1.0, LINE)).inner_margin(10).show(ui, |ui| {
                    ui.set_width(lw - 22.0);
                    ui.set_height(avail.y - 22.0);
                    let r = ui.add(egui::TextEdit::singleline(&mut cv.search).hint_text("🔍  Find a function or address").desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
                    let mut changed = r.changed();
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut cv.named_only, "Named only").on_hover_text("Hide Ghidra's FUN_<address> functions").changed();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(egui::RichText::new(format!("{} shown", cv.filtered.len())).color(DIM).font(prop(12.5)));
                        });
                    });
                    if changed {
                        cv.refilter();
                    }
                    let row_h = 28.0;
                    let mut sa = egui::ScrollArea::vertical().id_salt("fnlist").auto_shrink([false; 2]);
                    if let Some(t) = cv.scroll_list_to.take() {
                        if let Some(pos) = cv.filtered.iter().position(|&x| x == t) {
                            let cur = ui.ctx().memory(|m| m.data.get_temp::<f32>(egui::Id::new("fnlist_off"))).unwrap_or(0.0);
                            let y = pos as f32 * row_h;
                            let h = ui.available_height();
                            if y < cur || y > cur + h - row_h * 2.0 {
                                sa = sa.vertical_scroll_offset((y - h / 3.0).max(0.0));
                            }
                        }
                    }
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let out = sa.show_rows(ui, row_h, cv.filtered.len(), |ui, range| {
                        for k in range {
                            let i = cv.filtered[k];
                            let f = &cv.dec.funcs[i];
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                            let t = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
                            let sel = cv.current == Some(i);
                            let pt = ui.painter();
                            if sel {
                                pt.rect_filled(r, CornerRadius::same(7), alpha(ACCENT, 0.22));
                                pt.rect_filled(Rect::from_min_size(r.min + Vec2::new(0.0, 5.0), Vec2::new(3.0, row_h - 10.0)), CornerRadius::same(2), ACCENT2);
                            } else if t > 0.0 {
                                pt.rect_filled(r, CornerRadius::same(7), alpha(CARD_HI, t));
                            }
                            let named = !f.name.starts_with("FUN_");
                            let c = if sel { Color32::WHITE } else if named { lerp(C_FN, Color32::WHITE, t * 0.4) } else { lerp(C_TXT, Color32::WHITE, t * 0.4) };
                            let name: String = if f.name.chars().count() > 30 { format!("{}…", f.name.chars().take(29).collect::<String>()) } else { f.name.clone() };
                            pt.text(r.left_center() + Vec2::new(12.0 + 3.0 * t, 0.0), Align2::LEFT_CENTER, name, mono(13.0), c);
                            pt.text(r.right_center() - Vec2::new(8.0, 0.0), Align2::RIGHT_CENTER, f.size.to_string(), mono(11.5), alpha(DIM, 0.8));
                            if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("{}\n0x{:x} · {} bytes", f.name, f.addr, f.size)).clicked() {
                                goto = Some(i);
                            }
                        }
                    });
                    ui.ctx().memory_mut(|m| m.data.insert_temp(egui::Id::new("fnlist_off"), out.state.offset.y));
                });
            });

            // ----- code pane -----
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), avail.y), Layout::top_down(Align::Min), |ui| {
                egui::Frame::new().fill(Color32::from_rgb(11, 15, 24)).corner_radius(14).stroke(stroke(1.0, LINE)).inner_margin(14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_height(avail.y - 30.0);
                    let Some(cur) = cv.current else {
                        ui.label("Pick a function on the left.");
                        return;
                    };
                    let f = cv.dec.funcs[cur].clone();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let back = cv.hist_pos > 0;
                        let fwd = cv.hist_pos + 1 < cv.history.len();
                        if fn_chip(ui, "◀", if back { TEXT } else { alpha(DIM, 0.4) }).on_hover_text("Back").clicked() && back {
                            cv.hist_pos -= 1;
                            let i = cv.history[cv.hist_pos];
                            cv.open(i, false);
                        }
                        if fn_chip(ui, "▶", if fwd { TEXT } else { alpha(DIM, 0.4) }).on_hover_text("Forward").clicked() && fwd {
                            cv.hist_pos += 1;
                            let i = cv.history[cv.hist_pos];
                            cv.open(i, false);
                        }
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(&f.name).font(FontId::monospace(18.0)).color(C_FN));
                        chip(ui, &format!("0x{:x}", f.addr), ACCENT2);
                        chip(ui, &format!("{} bytes", f.size), DIM);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if fn_chip(ui, "Copy C", TEXT).on_hover_text("Copy this function's C code").clicked() {
                                ui.ctx().copy_text(cv.dec.code(cur));
                            }
                        });
                    });
                    if !f.sig.is_empty() {
                        ui.label(egui::RichText::new(&f.sig).font(mono(12.5)).color(DIM));
                    }
                    // calls / called by
                    for (label, list) in [("Calls", cv.dec.calls[cur].clone()), ("Called by", cv.dec.callers[cur].clone())] {
                        if list.is_empty() {
                            continue;
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                            ui.label(egui::RichText::new(format!("{label} ({})", list.len())).color(DIM).font(prop(12.5)));
                            for &i in list.iter().take(24) {
                                let g = &cv.dec.funcs[i];
                                let sys = g.file.is_empty();
                                let r = fn_chip(ui, &g.name, if sys { C_SYS } else { C_FN });
                                let r = if sys { r.on_hover_text("PS3 library function") } else { r.on_hover_ui(|ui| preview_ui(ui, cv, i)) };
                                if r.clicked() && !sys {
                                    goto = Some(i);
                                }
                            }
                            if list.len() > 24 {
                                ui.label(egui::RichText::new(format!("+{} more", list.len() - 24)).color(DIM).font(prop(12.5)));
                            }
                        });
                    }
                    ui.add_space(4.0);
                    let r = ui.cursor();
                    ui.painter().hline(r.x_range(), r.top(), stroke(1.0, LINE));
                    ui.add_space(6.0);
                    // the code itself: identifiers that name a function are links
                    let row_h = 19.0;
                    let n = cv.lines.len();
                    let gutter = format!("{n}").len();
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    egui::ScrollArea::both().id_salt(("code", cur)).auto_shrink([false; 2]).show_rows(ui, row_h, n, |ui, range| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        for ln in range {
                            let toks = cv.lines[ln].clone();
                            ui.horizontal(|ui| {
                                ui.set_height(row_h);
                                ui.label(egui::RichText::new(format!("{:>w$}   ", ln + 1, w = gutter)).font(mono(13.0)).color(alpha(DIM, 0.45)));
                                let mut job = LayoutJob::default();
                                for (s, t) in toks {
                                    let target = if t == Tok::Ident { cv.dec.by_name.get(&s).or_else(|| s.strip_prefix("PTR_").and_then(|n| cv.dec.by_name.get(n))).copied().filter(|&i| i != cur) } else { None };
                                    match target {
                                        Some(i) => {
                                            if !job.sections.is_empty() {
                                                ui.add(egui::Label::new(std::mem::take(&mut job)).extend());
                                            }
                                            let sys = cv.dec.funcs[i].file.is_empty();
                                            let col = if sys { C_SYS } else { C_FN };
                                            let resp = ui.add(egui::Label::new(egui::RichText::new(&s).font(mono(13.5)).color(col)).sense(Sense::click()).selectable(false));
                                            if resp.hovered() {
                                                let rr = resp.rect;
                                                ui.painter().rect_filled(rr.expand2(Vec2::new(2.0, 0.0)), CornerRadius::same(4), alpha(col, 0.14));
                                                ui.painter().hline(rr.x_range(), rr.bottom() - 1.0, stroke(1.0, col));
                                            }
                                            let resp = resp.on_hover_cursor(if sys { CursorIcon::Help } else { CursorIcon::PointingHand });
                                            let resp = if sys {
                                                let callers = cv.dec.callers[i].len();
                                                resp.on_hover_ui(|ui| {
                                                    ui.label(egui::RichText::new(&s).font(mono(14.0)).color(C_SYS));
                                                    ui.label(egui::RichText::new(format!("PS3 library function · called from {callers} places")).color(DIM));
                                                })
                                            } else {
                                                resp.on_hover_ui(|ui| preview_ui(ui, cv, i))
                                            };
                                            if resp.clicked() && !sys {
                                                goto = Some(i);
                                            }
                                        }
                                        None => {
                                            job.append(&s, 0.0, TextFormat::simple(mono(13.5), tok_color(t)));
                                        }
                                    }
                                }
                                if !job.sections.is_empty() {
                                    ui.add(egui::Label::new(job).extend());
                                }
                            });
                        }
                    });
                });
            });
        });
        if let Some(i) = goto {
            cv.open(i, true);
        }
    }

    fn imports_tab(&mut self, ui: &mut egui::Ui, p: &Project) {
        if !self.ensure_code(p) {
            ui.label("Decompile the game first.");
            return;
        }
        let mut goto: Option<usize> = None;
        let (_, cv) = self.code.as_mut().unwrap();
        let avail = ui.available_size();
        ui.horizontal_top(|ui| {
            let lw = (avail.x * 0.42).clamp(320.0, 520.0);
            ui.allocate_ui_with_layout(Vec2::new(lw, avail.y), Layout::top_down(Align::Min), |ui| {
                egui::Frame::new().fill(PANEL).corner_radius(14).stroke(stroke(1.0, LINE)).inner_margin(10).show(ui, |ui| {
                    ui.set_width(lw - 22.0);
                    ui.set_height(avail.y - 22.0);
                    ui.add(egui::TextEdit::singleline(&mut cv.imp_search).hint_text("🔍  Find a system call or library").desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
                    let q = cv.imp_search.to_lowercase();
                    let mut groups: std::collections::BTreeMap<String, Vec<(String, Option<usize>)>> = Default::default();
                    for (a, name, lib) in &cv.dec.imports {
                        if q.is_empty() || name.to_lowercase().contains(&q) || lib.to_lowercase().contains(&q) {
                            groups.entry(lib.clone()).or_default().push((name.clone(), cv.dec.by_addr.get(a).copied()));
                        }
                    }
                    egui::ScrollArea::vertical().id_salt("imps").auto_shrink([false; 2]).show(ui, |ui| {
                        for (lib, items) in groups {
                            egui::CollapsingHeader::new(egui::RichText::new(format!("{lib}   ({})", items.len())).font(bold(14.0)))
                                .id_salt(&lib)
                                .default_open(!q.is_empty())
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for (name, idx) in items {
                                        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
                                        let t = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
                                        let sel = idx.is_some() && cv.imp_sel == idx;
                                        let pt = ui.painter();
                                        if sel {
                                            pt.rect_filled(r, CornerRadius::same(7), alpha(ACCENT, 0.22));
                                        } else if t > 0.0 {
                                            pt.rect_filled(r, CornerRadius::same(7), alpha(CARD_HI, t));
                                        }
                                        let unknown = name.starts_with("imp_");
                                        pt.text(r.left_center() + Vec2::new(10.0 + 3.0 * t, 0.0), Align2::LEFT_CENTER, &name, mono(13.0), if unknown { DIM } else { C_SYS });
                                        let n = idx.map(|i| cv.dec.callers[i].len()).unwrap_or(0);
                                        pt.text(r.right_center() - Vec2::new(8.0, 0.0), Align2::RIGHT_CENTER, format!("{n}×"), mono(11.5), DIM);
                                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if unknown { "Not in the PS3 name list (ps3.xml) yet" } else { "Click to see who calls it" });
                                        if resp.clicked() {
                                            cv.imp_sel = idx;
                                        }
                                    }
                                });
                        }
                    });
                });
            });
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), avail.y), Layout::top_down(Align::Min), |ui| {
                egui::Frame::new().fill(PANEL).corner_radius(14).stroke(stroke(1.0, LINE)).inner_margin(16).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_height(avail.y - 30.0);
                    match cv.imp_sel {
                        None => {
                            ui.label(egui::RichText::new("System calls").font(bold(18.0)));
                            ui.label(egui::RichText::new("These are the PS3 library and LV2 kernel functions the game calls, grouped by library. Pick one to see every function that calls it, then click one to read its code.").color(DIM));
                        }
                        Some(i) => {
                            let callers = cv.dec.callers[i].clone();
                            ui.label(egui::RichText::new(&cv.dec.funcs[i].name).font(FontId::monospace(18.0)).color(C_SYS));
                            ui.label(egui::RichText::new(format!("Called from {} functions", callers.len())).color(DIM));
                            ui.add_space(6.0);
                            egui::ScrollArea::vertical().id_salt("callers").auto_shrink([false; 2]).show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                    for &c in &callers {
                                        let r = fn_chip(ui, &cv.dec.funcs[c].name.clone(), C_FN).on_hover_ui(|ui| preview_ui(ui, cv, c));
                                        if r.clicked() {
                                            goto = Some(c);
                                        }
                                    }
                                });
                            });
                        }
                    }
                });
            });
        });
        if let Some(i) = goto {
            cv.open(i, true);
            self.tab = Tab::Code;
        }
    }

    fn log_tab(&mut self, ui: &mut egui::Ui, p: &Project) {
        let live: Option<Vec<(String, Kind)>> = self.job.as_ref().filter(|j| j.project.as_ref() == Some(&p.dir)).map(|j| j.lines.clone());
        let lines = live.unwrap_or_else(|| match std::fs::read_to_string(p.dir.join("logs/last-job.log")) {
            Ok(t) => t.lines().map(|l| (l.to_string(), if l.starts_with("Decompiled") || l.starts_with("Added") { Kind::Ok } else { Kind::Info })).collect(),
            Err(_) => jobs::log_summary(&p.dir),
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Last job").font(bold(16.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if fn_chip(ui, "Open the full Ghidra log", TEXT).clicked() {
                    jobs::open_folder(&p.dir.join("logs"));
                }
            });
        });
        egui::Frame::new().fill(Color32::from_rgb(11, 15, 24)).corner_radius(14).stroke(stroke(1.0, LINE)).inner_margin(14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
                if lines.is_empty() {
                    ui.label(egui::RichText::new("Nothing yet.").color(DIM));
                }
                for (s, k) in lines {
                    let c = match k {
                        Kind::Ok => GOOD,
                        Kind::Warn => WARN,
                        Kind::Err => BAD,
                        Kind::Info => C_TXT,
                    };
                    ui.label(egui::RichText::new(s).font(mono(12.5)).color(c));
                }
            });
        });
    }
}

/// A small cog: a ring with eight teeth, turned by `angle`
fn gear(p: &egui::Painter, c: Pos2, angle: f32, col: Color32) {
    for k in 0..8 {
        let a = angle + k as f32 * std::f32::consts::TAU / 8.0;
        let d = Vec2::new(a.cos(), a.sin());
        p.line_segment([c + d * 5.5, c + d * 8.5], stroke(3.0, col));
    }
    p.circle_stroke(c, 5.5, stroke(2.2, col));
}

/// A row of pills where one is chosen; returns the clicked index
fn segmented(ui: &mut egui::Ui, items: &[&str], sel: usize) -> Option<usize> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (i, name) in items.iter().enumerate() {
            let g = ui.painter().layout_no_wrap(name.to_string(), bold(14.0), TEXT);
            let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 32.0, 36.0), Sense::click());
            let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
            let s = ui.ctx().animate_bool_with_time(resp.id.with("s"), i == sel, 0.18);
            let p = ui.painter();
            p.rect(r, CornerRadius::same(18), lerp(lerp(CARD, CARD_HI, h), ACCENT, s), stroke(1.0, lerp(LINE, ACCENT2, h.max(s))), StrokeKind::Inside);
            p.galley(r.center() - g.size() / 2.0, g, lerp(lerp(DIM, TEXT, h), Color32::WHITE, s));
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                out = Some(i);
            }
        }
    });
    out
}

fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(PANEL).corner_radius(12).stroke(stroke(1.0, LINE)).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(title).font(bold(15.5)).color(ACCENT2));
        ui.add_space(2.0);
        body(ui);
    });
}

impl App {
    fn options_window(&mut self, ctx: &egui::Context) {
        let Some(mut o) = self.options.take() else { return };
        let mut keep = true;
        let mut save = false;
        let mut refresh = false;
        let modal = egui::Modal::new(egui::Id::new("options"))
            .backdrop_color(alpha(Color32::BLACK, 0.6))
            .frame(egui::Frame::new().fill(BG).corner_radius(18).stroke(stroke(1.0, LINE)).inner_margin(22).shadow(egui::epaint::Shadow { offset: [0, 12], blur: 40, spread: 0, color: alpha(Color32::BLACK, 0.6) }))
            .show(ctx, |ui| {
                ui.set_width(660.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    gear(ui.painter(), r.center(), ui.input(|i| i.time) as f32 * 0.6, ACCENT2);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(egui::RichText::new("Options").font(bold(24.0)));
                        ui.label(egui::RichText::new("If a game won't decompile, change these and press Decompile again.").color(DIM));
                    });
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
                ui.add_space(10.0);
                let max_h = (ui.ctx().screen_rect().height() - 220.0).max(300.0);
                egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.spacing_mut().slider_width = 300.0;
                    section(ui, "Tools", |ui| {
                        let auto_g = jobs::ghidra_home_auto().map(|p| p.display().to_string()).unwrap_or_else(|| "not found".into());
                        let auto_j = jobs::java_home_auto().map(|p| p.display().to_string()).unwrap_or_else(|| "not found".into());
                        for (label, val, auto, marker) in [("Ghidra folder", &mut o.ghidra_dir, auto_g, "ghidra"), ("Java (JDK) folder", &mut o.java_dir, auto_j, "java")] {
                            ui.label(egui::RichText::new(label).color(DIM));
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(val).hint_text(format!("Automatic: {auto}")).desired_width(470.0).margin(egui::Margin::symmetric(10, 7)));
                                if fn_chip(ui, "Browse…", TEXT).clicked() {
                                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                        *val = d.display().to_string();
                                    }
                                }
                                if !val.is_empty() && fn_chip(ui, "Auto", DIM).on_hover_text("Find it automatically again").clicked() {
                                    val.clear();
                                }
                            });
                            if !val.is_empty() {
                                let ok = if marker == "ghidra" { jobs::is_ghidra_dir(Path::new(val.as_str())) } else { jobs::is_java_dir(Path::new(val.as_str())) };
                                ui.label(egui::RichText::new(if ok { "Found it" } else { "Not a valid folder: the Studio will keep finding it automatically" }).font(prop(12.5)).color(if ok { GOOD } else { WARN }));
                            }
                        }
                    });
                    section(ui, "Speed and memory", |ui| {
                        let ram = jobs::ram_gb().unwrap_or(16).max(4) as u32;
                        let cpus = jobs::cpu_count() as u32;
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Memory for Ghidra").color(DIM));
                            ui.add(egui::Slider::new(&mut o.mem_gb, 0..=ram.saturating_sub(2).max(4)).custom_formatter(|v, _| if v == 0.0 { format!("Auto ({} GB)", jobs::auto_mem_gb()) } else { format!("{v} GB") }));
                        });
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("CPU cores        ").color(DIM));
                            ui.add(egui::Slider::new(&mut o.cores, 0..=cpus).custom_formatter(|v, _| if v == 0.0 { format!("Auto ({})", jobs::auto_cpus()) } else { format!("{v}") }));
                        });
                        ui.label(egui::RichText::new(format!("This PC: {ram} GB of RAM, {cpus} cores. Each core runs its own decompiler, so fewer cores also means less memory.")).font(prop(12.5)).color(DIM));
                    });
                    section(ui, "Decompiling", |ui| {
                        ui.label(egui::RichText::new("Analysis mode").color(DIM));
                        let modes = ["fast", "normal", "thorough"];
                        let cur = modes.iter().position(|m| *m == o.mode).unwrap_or(1);
                        if let Some(i) = segmented(ui, &["Fast", "Normal", "Thorough"], cur) {
                            o.mode = modes[i].into();
                        }
                        let why = match o.mode.as_str() {
                            "fast" => "Skips Ghidra's slowest steps (switch tables, stack and function ID). Use it when Ghidra stalls or a huge game takes too long.",
                            "thorough" => "Also hunts for code nothing points at. Use it when a game shows very few functions. Slower.",
                            _ => "Ghidra's usual analysis. The right choice for most games.",
                        };
                        ui.label(egui::RichText::new(why).font(prop(12.5)).color(DIM));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Time limit per function").color(DIM));
                            ui.add(egui::Slider::new(&mut o.timeout, 10..=600).suffix(" s"));
                        });
                        ui.checkbox(&mut o.direct_calls, "Show system calls as direct calls")
                            .on_hover_text("Marks the import slots as fixed, so Ghidra treats library calls as direct calls. Turn it off if a game's code looks wrong around library calls.");
                    });
                    section(ui, "When a game doesn't work", |ui| {
                        for (problem, fix) in [
                            ("Ghidra runs out of memory or crashes", "raise Memory, or lower CPU cores"),
                            ("It stalls or takes many hours", "pick Fast"),
                            ("Very few functions were found", "pick Thorough"),
                            ("Many functions say \"could not decompile\"", "raise the time limit, then press Write the C again"),
                            ("System calls show as imp_… names", "download the names again, then add the game again"),
                            ("\"Still encrypted\" when adding", "the game isn't decrypted yet: the Studio shows you the RPCS3 steps"),
                        ] {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(egui::RichText::new(problem).color(TEXT));
                                ui.label(egui::RichText::new(format!("– {fix}")).color(DIM));
                            });
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if fn_chip(ui, "Download the names again", ACCENT2).on_hover_text("Fetches the newest PS3 library function name list (ps3.xml)").clicked() {
                                refresh = true;
                            }
                            if fn_chip(ui, "Open the settings folder", TEXT).clicked() {
                                let _ = std::fs::create_dir_all(jobs::cache_dir());
                                jobs::open_folder(&jobs::cache_dir());
                            }
                            if fn_chip(ui, "Reset to defaults", WARN).clicked() {
                                o = Settings::default();
                            }
                        });
                    });
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if button(ui, "Save", BtnStyle::Primary, true, 110.0).clicked() {
                            save = true;
                            keep = false;
                        }
                        if button(ui, "Cancel", BtnStyle::Plain, true, 100.0).clicked() {
                            keep = false;
                        }
                    });
                });
            });
        if modal.should_close() {
            keep = false;
        }
        if save {
            match o.save() {
                Ok(()) => {
                    self.ghidra = jobs::ghidra_home();
                    self.java_ok = jobs::java_home().is_some() || std::process::Command::new("java").arg("-version").output().is_ok();
                    self.toast("Options saved", GOOD);
                }
                Err(e) => self.toast(&format!("Couldn't save the options: {e}"), BAD),
            }
        }
        if refresh {
            self.start_refresh_names();
        }
        if keep {
            self.options = Some(o);
        }
    }
}

/// Hover card for a function: name, address, size and the first lines of its C
fn modal_frame() -> egui::Frame {
    egui::Frame::new().fill(BG).corner_radius(18).stroke(stroke(1.0, LINE)).inner_margin(22).shadow(egui::epaint::Shadow { offset: [0, 12], blur: 40, spread: 0, color: alpha(Color32::BLACK, 0.6) })
}

/// A numbered step: a round badge and its text
fn step(ui: &mut egui::Ui, n: usize, body: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 13.0, alpha(ACCENT, 0.3));
        ui.painter().circle_stroke(r.center(), 13.0, stroke(1.0, ACCENT));
        ui.painter().text(r.center(), Align2::CENTER_CENTER, n.to_string(), bold(13.5), TEXT);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_space(4.0);
            body(ui)
        });
    });
}

/// RPCS3 menu path shown as keycaps: Utilities > Decrypt PS3 Binaries
fn menu_path(ui: &mut egui::Ui, items: &[&str]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (i, t) in items.iter().enumerate() {
            if i > 0 {
                ui.label(egui::RichText::new("▶").color(DIM).font(prop(10.0)));
            }
            egui::Frame::new().fill(CARD_HI).corner_radius(6).stroke(stroke(1.0, LINE)).inner_margin(egui::Margin::symmetric(9, 3)).show(ui, |ui| {
                ui.label(egui::RichText::new(*t).font(bold(13.0)));
            });
        }
    });
}

impl App {
    /// Shown when a game's executable is encrypted: the RPCS3 steps, the exact file, and Check again
    fn decrypt_window(&mut self, ctx: &egui::Context) {
        let Some((file, src)) = self.decrypt.clone() else { return };
        let mut close = false;
        let mut retry = false;
        let resp = egui::Modal::new(egui::Id::new("decrypt")).backdrop_color(alpha(Color32::BLACK, 0.6)).frame(modal_frame()).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                // a padlock
                let c = r.center();
                ui.painter().rect_filled(Rect::from_center_size(c + Vec2::new(0.0, 5.0), Vec2::new(22.0, 16.0)), CornerRadius::same(4), WARN);
                ui.painter().circle_stroke(c + Vec2::new(0.0, -4.0), 7.0, stroke(3.0, WARN));
                ui.painter().circle_filled(c + Vec2::new(0.0, 5.0), 2.5, BG);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(egui::RichText::new("This game needs decrypting first").font(bold(22.0)));
                    ui.label(egui::RichText::new("PS3 games are encrypted by Sony. RPCS3 can decrypt your own games in a few seconds.").color(DIM));
                });
            });
            ui.add_space(14.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            step(ui, 1, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Open RPCS3");
                    let found = jobs::rpcs3_command().is_some();
                    if button(ui, "Open RPCS3", BtnStyle::Primary, found, 0.0).on_hover_text(if found { "Starts RPCS3" } else { "RPCS3 wasn't found: open it yourself" }).clicked() {
                        match jobs::open_rpcs3() {
                            Ok(()) => self.toast = Some(("Starting RPCS3…".into(), GOOD, Instant::now())),
                            Err(e) => self.toast = Some((e, BAD, Instant::now())),
                        }
                    }
                });
            });
            step(ui, 2, |ui| {
                ui.label("In its menu bar, choose");
                menu_path(ui, &["Utilities", "Decrypt PS3 Binaries"]);
            });
            step(ui, 3, |ui| {
                ui.label("Pick this file. Paste the path into the file box, or browse to it:");
                egui::Frame::new().fill(Color32::from_rgb(12, 16, 26)).corner_radius(8).stroke(stroke(1.0, LINE)).inner_margin(10).show(ui, |ui| {
                    ui.set_width(540.0);
                    ui.add(egui::Label::new(egui::RichText::new(file.display().to_string()).font(mono(13.0)).color(ACCENT2)).wrap());
                });
                ui.horizontal(|ui| {
                    if fn_chip(ui, "Copy path", ACCENT2).on_hover_text("Copies the full path, to paste into RPCS3's file box").clicked() {
                        ui.ctx().copy_text(file.display().to_string());
                        self.toast = Some(("Path copied".into(), GOOD, Instant::now()));
                    }
                    if let Some(d) = file.parent() {
                        if fn_chip(ui, "Open its folder", TEXT).clicked() {
                            jobs::open_folder(d);
                        }
                    }
                });
            });
            step(ui, 4, |ui| {
                ui.label("RPCS3 saves a decrypted .elf next to it. Then press Check again.");
            });
            ui.add_space(4.0);
            ui.label(egui::RichText::new("The Studio never decrypts anything itself, and never changes your game files.").font(prop(12.5)).color(alpha(DIM, 0.85)));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let ready = jobs::find_exe(src.as_deref().unwrap_or(&file)).is_ok();
                if button(ui, if ready { "Decrypted: add it now" } else { "Check again" }, BtnStyle::Primary, !self.busy(), 190.0).clicked() {
                    retry = true;
                }
                if button(ui, "Close", BtnStyle::Plain, true, 90.0).clicked() {
                    close = true;
                }
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000));
        });
        if resp.should_close() {
            close = true;
        }
        if retry {
            self.decrypt = None;
            self.job = None;
            self.start_add(src.unwrap_or(file));
        } else if close {
            self.decrypt = None;
        }
    }

    /// The games RPCS3 knows about, with what each one needs
    fn rpcs3_window(&mut self, ctx: &egui::Context) {
        let Some((games, mut q)) = self.rpcs3.take() else { return };
        let mut keep = true;
        let mut add: Option<PathBuf> = None;
        let mut decrypt: Option<(PathBuf, PathBuf)> = None;
        let mut open: Option<String> = None;
        let mut refresh = false;
        let resp = egui::Modal::new(egui::Id::new("rpcs3")).backdrop_color(alpha(Color32::BLACK, 0.6)).frame(modal_frame()).show(ctx, |ui| {
            ui.set_width(760.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(egui::RichText::new("RPCS3 games").font(bold(24.0)));
                    let ready = games.iter().filter(|g| g.state == "ready").count();
                    let enc = games.iter().filter(|g| g.state == "encrypted").count();
                    ui.label(egui::RichText::new(format!("{} games in RPCS3's list · {ready} ready to add · {enc} need decrypting", games.len())).color(DIM));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if fn_chip(ui, "↻ Refresh", TEXT).on_hover_text("Look again, e.g. after decrypting a game in RPCS3").clicked() {
                        refresh = true;
                    }
                    ui.add(egui::TextEdit::singleline(&mut q).hint_text("🔍  Search").desired_width(180.0).margin(egui::Margin::symmetric(10, 7)));
                });
            });
            ui.add_space(8.0);
            let ql = q.to_lowercase();
            let max_h = (ui.ctx().screen_rect().height() - 240.0).max(260.0);
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if games.is_empty() {
                    ui.label(egui::RichText::new("RPCS3's game list is empty or wasn't found. Add a game folder instead.").color(DIM));
                }
                for g in games.iter().filter(|g| ql.is_empty() || g.title.to_lowercase().contains(&ql) || g.id.to_lowercase().contains(&ql)) {
                    let (rect, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::hover());
                    let t = ui.ctx().animate_bool_with_time(row.id.with("h"), row.hovered() || ui.rect_contains_pointer(rect), 0.12);
                    ui.painter().rect(rect, CornerRadius::same(10), lerp(CARD, CARD_HI, t), stroke(1.0, lerp(LINE, ACCENT, t * 0.7)), StrokeKind::Inside);
                    // the game's icon (PS3 icons are 320 x 176)
                    let icon_r = Rect::from_min_size(rect.min + Vec2::new(8.0, 7.0), Vec2::new(80.0, 44.0));
                    let root = g.eboot.parent().and_then(|u| u.parent()).map(Path::to_path_buf);
                    let tex = root.and_then(|r| ["ICON0.PNG", "icon0.png"].iter().map(|n| r.join(n)).find(|p| p.exists())).and_then(|p| self.texture(ui.ctx(), p, 160));
                    match tex {
                        Some(tx) => egui::Image::new(&tx).corner_radius(6).paint_at(ui, icon_r),
                        None => gradient(ui.painter(), icon_r, lerp(ACCENT, BG, 0.55), lerp(ACCENT2, BG, 0.7), false),
                    }
                    let p = ui.painter();
                    let title: String = if g.title.chars().count() > 52 { format!("{}…", g.title.chars().take(51).collect::<String>()) } else { g.title.clone() };
                    p.text(icon_r.right_top() + Vec2::new(14.0, 2.0), Align2::LEFT_TOP, title, bold(14.5), TEXT);
                    let (st, sc) = match g.state {
                        "ready" => ("Ready to add", GOOD),
                        "encrypted" => ("Needs decrypting", WARN),
                        "added" => ("Added", ACCENT2),
                        _ => ("Files not found", DIM),
                    };
                    let sub = p.layout_no_wrap(g.id.clone(), prop(12.5), DIM);
                    let sub_w = sub.size().x;
                    p.galley(icon_r.right_top() + Vec2::new(14.0, 25.0), sub, DIM);
                    let pill_g = p.layout_no_wrap(st.into(), bold(11.0), Color32::WHITE);
                    let pill = Rect::from_min_size(icon_r.right_top() + Vec2::new(24.0 + sub_w, 24.0), pill_g.size() + Vec2::new(16.0, 6.0));
                    p.rect_filled(pill, CornerRadius::same(9), alpha(lerp(sc, Color32::BLACK, 0.35), 0.9));
                    p.galley(pill.min + Vec2::new(8.0, 3.0), pill_g, Color32::WHITE);
                    let br = Rect::from_min_max(Pos2::new(rect.right() - 170.0, rect.top()), rect.right_bottom() - Vec2::new(12.0, 0.0));
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(br).layout(Layout::right_to_left(Align::Center)), |ui| {
                        match g.state {
                            "ready" => {
                                if button(ui, "Add", BtnStyle::Primary, !self.busy(), 90.0).clicked() {
                                    add = Some(g.dir.clone());
                                }
                            }
                            "encrypted" => {
                                if button(ui, "How to decrypt", BtnStyle::Plain, true, 0.0).clicked() {
                                    decrypt = Some((g.eboot.clone(), g.dir.clone()));
                                }
                            }
                            "added" => {
                                if button(ui, "Open", BtnStyle::Plain, true, 90.0).clicked() {
                                    open = Some(g.id.clone());
                                }
                            }
                            _ => {
                                ui.label(egui::RichText::new("drive not connected?").font(prop(12.0)).color(DIM)).on_hover_text(g.dir.display().to_string());
                            }
                        }
                    });
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if button(ui, "Close", BtnStyle::Plain, true, 90.0).clicked() {
                    keep = false;
                }
                ui.label(egui::RichText::new("Read from RPCS3's games.yml and dev_hdd0/game. Nothing is changed.").font(prop(12.5)).color(DIM));
            });
        });
        if resp.should_close() {
            keep = false;
        }
        if let Some(d) = add {
            self.start_add(d);
            keep = false;
        }
        if let Some((f, d)) = decrypt {
            self.decrypt = Some((f, Some(d)));
            keep = false;
        }
        if let Some(id) = open {
            if let Some(p) = self.projects.iter().find(|p| p.id == id) {
                self.page = Some(p.dir.clone());
                self.tab = if p.decompiled { Tab::Code } else { Tab::Overview };
            }
            keep = false;
        }
        if keep {
            self.rpcs3 = Some(if refresh { (jobs::rpcs3_games(), q) } else { (games, q) });
        }
    }
}

/// A small status line: a dot, a label and its state
fn status_dot(ui: &mut egui::Ui, label: &str, state: &str, c: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, c);
        ui.label(egui::RichText::new(label).color(DIM).font(prop(13.0)));
        ui.label(egui::RichText::new(state).font(bold(13.0)).color(c));
    });
}

impl App {
    /// "Play natively": build the game as its own app, then play it
    fn native_card(&mut self, ui: &mut egui::Ui, p: &Project) {
        let built = native::game_built(p);
        let boot = native::boot_file(p);
        egui::Frame::new().fill(PANEL).corner_radius(14).stroke(stroke(1.0, if built { alpha(GOOD, 0.6) } else { LINE })).inner_margin(18).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // a small controller-ish badge
                let (r, _) = ui.allocate_exact_size(Vec2::new(34.0, 34.0), Sense::hover());
                gradient(ui.painter(), r, lerp(ACCENT, BG, 0.2), lerp(ACCENT2, BG, 0.2), true);
                ui.painter().rect_stroke(r, CornerRadius::same(9), stroke(1.0, alpha(Color32::WHITE, 0.25)), StrokeKind::Inside);
                ui.painter().add(egui::Shape::convex_polygon(vec![r.center() + Vec2::new(-5.0, -8.0), r.center() + Vec2::new(9.0, 0.0), r.center() + Vec2::new(-5.0, 8.0)], Color32::WHITE, Stroke::NONE));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(egui::RichText::new(if native::supported() { "Play natively" } else { "Play on Windows" }).font(bold(17.0)));
                    ui.label(egui::RichText::new(if !native::supported() { "Makes a folder with this game's own .exe. It starts the game through RPCS3's official Windows build, with its own settings and saves." } else { "Builds this game as its own app: its PowerPC code is compiled to x86-64 ahead of time, so Play goes straight into the game. Graphics and SPU programs run through a runtime built from RPCS3's source." }).color(DIM).font(prop(13.0)));
                });
            });
            ui.add_space(6.0);
            if !native::supported() {
                self.windows_card(ui, p, boot.is_some());
                return;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 22.0;
                let rt = native::runtime_ready();
                status_dot(ui, "Runtime", if rt { "ready" } else { "built the first time (about 30 min)" }, if rt { GOOD } else { WARN });
                let fw = native::firmware_ready();
                status_dot(ui, "PS3 system software", if fw { "installed" } else { "needed" }, if fw { GOOD } else { WARN });
                status_dot(ui, "This game", if built { "built" } else { "not built yet" }, if built { GOOD } else { DIM });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let running_here = self.job.as_ref().is_some_and(|j| j.ended.is_none() && j.project.as_ref() == Some(&p.dir) && j.what == "native");
                if built {
                    if button(ui, "▶  Play", BtnStyle::Primary, true, 140.0).on_hover_text("Starts the game full screen").clicked() {
                        match native::play(p, false) {
                            Ok(()) => self.toast(&format!("Starting {}…", p.title), GOOD),
                            Err(e) => self.toast(&e, BAD),
                        }
                    }
                    if button(ui, "Play in a window", BtnStyle::Plain, true, 0.0).clicked() {
                        match native::play(p, true) {
                            Ok(()) => self.toast(&format!("Starting {}…", p.title), GOOD),
                            Err(e) => self.toast(&e, BAD),
                        }
                    }
                }
                let label = if running_here { "Building…" } else if built { "↻  Build again" } else { "Build native game" };
                let style = if built { BtnStyle::Plain } else { BtnStyle::Primary };
                let r = button(ui, label, style, !self.busy() && boot.is_some(), 0.0);
                let r = if boot.is_none() { r.on_hover_text("The game's EBOOT.BIN wasn't found next to the added file") } else { r.on_hover_text("Makes ~/Games/PS3 Native/<game> and an app menu entry. Your game files are only read.") };
                if r.clicked() {
                    if native::runtime_ready() && !native::firmware_ready() {
                        self.firmware = true;
                    } else {
                        self.start_native(p);
                    }
                }
                if !native::firmware_ready() && native::runtime_ready() && fn_chip(ui, "Install system software…", WARN).clicked() {
                    self.firmware = true;
                }
                if built && fn_chip(ui, "Open its folder", TEXT).clicked() {
                    jobs::open_folder(&native::game_dir(p));
                }
            });
            ui.add_space(10.0);
            ui.label(egui::RichText::new("For any Linux PC: the game as one file you can start with a double-click, run by RPCS3's Linux build.").color(DIM).font(prop(13.0)));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let ok = !self.busy() && boot.is_some();
                if button(ui, "Export AppImage", BtnStyle::Primary, ok, 0.0).on_hover_text("The AppImage asks for your game folder the first time it starts").clicked() {
                    self.start_appimage(p, false);
                }
                if button(ui, "Export AppImage + game files", BtnStyle::Plain, ok, 0.0).on_hover_text("Puts the game into the AppImage too, so the one file is complete. Needs about as much space as the game.").clicked() {
                    self.start_appimage(p, true);
                }
                let made = appimage::file(p);
                if made.exists() && fn_chip(ui, "Open the AppImage's folder", TEXT).clicked() {
                    jobs::open_folder(made.parent().unwrap());
                }
            });
            ui.add_space(10.0);
            ui.label(egui::RichText::new("For Windows: a folder with the game's own .exe, started through RPCS3's Windows build.").color(DIM).font(prop(13.0)));
            self.export_buttons(ui, p, boot.is_some());
        });
    }

    /// "Build from source" for a game that runs from the C of the Studio's own decompiler
    fn game_source(&mut self, ui: &mut egui::Ui, p: &Project) {
        let here = self.job.as_ref().is_some_and(|j| j.ended.is_none() && j.project.as_ref() == Some(&p.dir) && j.what == "gamesource");
        let built = recomp::source_built(p);
        if button(ui, if here { "Building…" } else { "Build from source" }, BtnStyle::Primary, !self.busy(), 0.0).on_hover_text("Makes a playable .exe from the C of the Studio's own decompiler, with your changes in it. About half of the game's functions come from this C, the rest is still translated code. The first time takes 10 to 40 minutes.").clicked() {
            if recomp::licence_known(p) {
                self.start_recomp(p, true);
            } else {
                self.licence = Some((p.clone(), true));
            }
        }
        if built && button(ui, "▶  Play it", BtnStyle::Plain, true, 0.0).clicked() {
            match recomp::play(p, true) {
                Ok(()) => self.toast(&format!("Starting {}…", p.title), GOOD),
                Err(e) => self.toast(&e, BAD),
            }
        }
        if let Some(d) = recomp::source_dir(p).map(|d| d.join("src")).filter(|d| d.exists()) {
            if fn_chip(ui, "Open its C", ACCENT2).clicked() {
                jobs::open_folder(&d);
            }
        }
    }

    /// "Recompile to .exe": the game's own code as a Windows program
    fn recomp_card(&mut self, ui: &mut egui::Ui, p: &Project) {
        let port = recomp::port(p);
        let built = recomp::built(p);
        egui::Frame::new().fill(PANEL).corner_radius(14).stroke(stroke(1.0, if built { alpha(GOOD, 0.6) } else { LINE })).inner_margin(18).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Recompile to .exe").font(bold(17.0)));
            ui.label(egui::RichText::new("Translates the game's own PowerPC and SPU code to C with ps3recomp and compiles it into a Windows program. No RPCS3 in it.").color(DIM).font(prop(13.0)));
            ui.add_space(6.0);
            let Some(port) = port else {
                ui.label(egui::RichText::new("Not possible for this game yet: a recompiled game needs a port with hand-made fixes, and none is known for it. Use Export .exe instead.").color(WARN));
                return;
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let here = self.job.as_ref().is_some_and(|j| j.ended.is_none() && j.project.as_ref() == Some(&p.dir) && j.what == "recomp");
                if built && button(ui, "▶  Play the .exe", BtnStyle::Primary, true, 0.0).clicked() {
                    match recomp::play(p, false) {
                        Ok(()) => self.toast(&format!("Starting {}…", p.title), GOOD),
                        Err(e) => self.toast(&e, BAD),
                    }
                }
                let label = if here { "Recompiling…" } else if built { "↻  Recompile again" } else { "Recompile to .exe" };
                if button(ui, label, if built { BtnStyle::Plain } else { BtnStyle::Primary }, !self.busy(), 0.0).on_hover_text("The first time takes 10 to 40 minutes and about 25 GB of space. Your game files are only read.").clicked() {
                    if recomp::licence_known(p) {
                        self.start_recomp(p, false);
                    } else {
                        self.licence = Some((p.clone(), false));
                    }
                }
                if built && fn_chip(ui, "Open the .exe's folder", TEXT).clicked() {
                    jobs::open_folder(&recomp::dir(p).unwrap());
                }
                let code = recomp::dir(p).unwrap().join("port/recompiled");
                if built && code.exists() && fn_chip(ui, "Open its C++ source", ACCENT2).on_hover_text("The game's code as this .exe is built from it. Change it, press Recompile again, and your change is in the game: only changed files are compiled.").clicked() {
                    jobs::open_folder(&code);
                }
                if fn_chip(ui, "About this port", TEXT).on_hover_text(port.page).clicked() {
                    jobs::open_folder(Path::new(port.page));
                }
            });
        });
    }

    /// The compiler needs Microsoft's C runtime and SDK: the player has to accept their licence
    fn licence_window(&mut self, ctx: &egui::Context) {
        let Some((p, from_source)) = self.licence.clone() else { return };
        let (mut yes, mut close) = (false, false);
        let resp = egui::Modal::new(egui::Id::new("licence")).backdrop_color(alpha(Color32::BLACK, 0.6)).frame(modal_frame()).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.label(egui::RichText::new("Before recompiling").font(bold(22.0)));
            ui.add_space(6.0);
            ui.label("To make a Windows program, the port downloads Microsoft's C runtime and Windows SDK from Microsoft (about 1 GB, into the game's own folder; nothing is installed). It also downloads the port, ps3recomp and a few open-source tools.");
            ui.add_space(6.0);
            if button(ui, "Read Microsoft's licence", BtnStyle::Plain, true, 0.0).on_hover_text(recomp::MS_LICENCE).clicked() {
                jobs::open_folder(Path::new(recomp::MS_LICENCE));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                yes = button(ui, "I accept Microsoft's licence: start", BtnStyle::Primary, !self.busy(), 0.0).clicked();
                close = button(ui, "Cancel", BtnStyle::Plain, true, 90.0).clicked();
            });
        });
        if yes {
            self.start_recomp(&p, from_source);
        }
        if yes || close || resp.should_close() {
            self.licence = None;
        }
    }

    /// Windows: system software, play the exported game, export it
    fn windows_card(&mut self, ui: &mut egui::Ui, p: &Project, found: bool) {
        let (fw, made) = (native::firmware_ready(), winexport::exported(p));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            status_dot(ui, "PS3 system software", if fw { "installed" } else { "needed" }, if fw { GOOD } else { WARN });
            status_dot(ui, "This game", if made { "exported" } else { "not exported yet" }, if made { GOOD } else { DIM });
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for (label, style, window) in [("▶  Play", BtnStyle::Primary, false), ("Play in a window", BtnStyle::Plain, true)] {
                if made && button(ui, label, style, true, 0.0).clicked() {
                    match winexport::play(p, window) {
                        Ok(()) => self.toast(&format!("Starting {}…", p.title), GOOD),
                        Err(e) => self.toast(&e, BAD),
                    }
                }
            }
            if !fw && fn_chip(ui, "Install system software…", WARN).clicked() {
                self.firmware = true;
            }
        });
        ui.add_space(8.0);
        self.export_buttons(ui, p, found);
    }

    fn export_buttons(&mut self, ui: &mut egui::Ui, p: &Project, found: bool) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let ok = !self.busy() && found;
                if button(ui, "Export .exe", BtnStyle::Primary, ok, 0.0).on_hover_text("The .exe asks for your game folder the first time it starts").clicked() {
                    self.start_export(p, false);
                }
                if button(ui, "Export .exe + game files", BtnStyle::Plain, ok, 0.0).on_hover_text("Copies the game into the folder too, so it is complete. Needs as much space as the game.").clicked() {
                    self.start_export(p, true);
                }
                if winexport::exported(p) && fn_chip(ui, "Open the Windows folder", TEXT).clicked() {
                    jobs::open_folder(&winexport::export_dir(p));
                }
            });
    }

    /// How to get the PS3 system software (PS3UPDAT.PUP) and install it into the runtime
    fn firmware_window(&mut self, ctx: &egui::Context) {
        if !self.firmware {
            return;
        }
        let mut close = false;
        let mut pick = false;
        let resp = egui::Modal::new(egui::Id::new("firmware")).backdrop_color(alpha(Color32::BLACK, 0.6)).frame(modal_frame()).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.label(egui::RichText::new("Install the PS3 system software").font(bold(22.0)));
            ui.label(egui::RichText::new("Every PS3 game needs Sony's system software (firmware). It's a free download from PlayStation's site, installed once for all your native games.").color(DIM));
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            step(ui, 1, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Download PS3UPDAT.PUP from PlayStation");
                    if button(ui, "Open the download page", BtnStyle::Plain, true, 0.0).on_hover_text(native::FIRMWARE_PAGE).clicked() {
                        jobs::open_folder(Path::new(native::FIRMWARE_PAGE));
                    }
                });
                ui.label(egui::RichText::new("On that page, use the \"Update using a computer\" download. The file is about 200 MB.").font(prop(12.5)).color(DIM));
            });
            step(ui, 2, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Pick the downloaded file");
                    let ready = native::runtime_ready() || !native::supported();
                    let ok = ready && !self.busy();
                    if button(ui, "Pick PS3UPDAT.PUP…", BtnStyle::Primary, ok, 0.0).on_hover_text(if ready { "Installs it for the Studio's games" } else { "Build a native game first: that builds the runtime" }).clicked() {
                        pick = true;
                    }
                });
            });
            step(ui, 3, |ui| {
                ui.label(if native::supported() { "Then press Build native game again." } else { "Then press Export .exe (again)." });
            });
            ui.add_space(6.0);
            if button(ui, "Close", BtnStyle::Plain, true, 90.0).clicked() {
                close = true;
            }
        });
        if resp.should_close() {
            close = true;
        }
        if pick {
            let start = jobs::home().join("Downloads");
            if let Some(f) = rfd::FileDialog::new().set_directory(start).add_filter("PS3 system software", &["PUP", "pup"]).pick_file() {
                self.firmware = false;
                self.start_firmware(f);
            }
        } else if close {
            self.firmware = false;
        }
    }
}

fn preview_ui(ui: &mut egui::Ui, cv: &mut CodeView, i: usize) {
    let f = cv.dec.funcs[i].clone();
    ui.set_max_width(620.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(&f.name).font(mono(14.5)).color(C_FN));
        ui.label(egui::RichText::new(format!("0x{:x} · {} bytes", f.addr, f.size)).color(DIM).font(prop(12.0)));
    });
    let text = cv.preview_text(i).to_string();
    // skip the "// name @ address" line and blank lines; cut long lines by hand (tooltips start narrow)
    let body: String = text.lines().skip(1).skip_while(|l| l.trim().is_empty())
        .map(|l| if l.chars().count() > 90 { format!("{}…", l.chars().take(89).collect::<String>()) } else { l.to_string() })
        .collect::<Vec<_>>().join("\n");
    egui::Frame::new().fill(Color32::from_rgb(11, 15, 24)).corner_radius(8).inner_margin(8).show(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.label(highlight_job(&body, 12.0, 16));
    });
    ui.label(egui::RichText::new("Click to open").color(ACCENT2).font(prop(12.0)));
}

impl App {
    fn run_test(&mut self, ctx: &egui::Context) {
        // a finished screenshot arrives as an event
        let shots: Vec<std::sync::Arc<egui::ColorImage>> = ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }).collect());
        let Some(t) = &mut self.test else { return };
        for img in shots {
            if let Some(path) = t.shot.take() {
                let [w, h] = img.size;
                let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                let _ = image::save_buffer(&path, &raw, w as u32, h as u32, image::ColorType::Rgba8);
                eprintln!("test: saved {path}");
            }
        }
        ctx.request_repaint();
        if t.shot.is_some() {
            return;
        }
        if t.wait > 0 {
            t.wait -= 1;
            return;
        }
        let Some(step) = t.steps.get(t.pos).cloned() else { return };
        t.pos += 1;
        t.wait = 8;
        eprintln!("test: step {step}");
        let (cmd, arg) = step.split_once(':').unwrap_or((step.as_str(), ""));
        let xy = || {
            let (x, y) = arg.split_once(',')?;
            Some(Pos2::new(x.trim().parse().ok()?, y.trim().parse().ok()?))
        };
        match cmd {
            "open" => {
                let i: usize = arg.parse().unwrap_or(0);
                if let Some(p) = self.projects.get(i) {
                    self.page = Some(p.dir.clone());
                    self.tab = Tab::Overview;
                }
            }
            "tab" => {
                self.tab = match arg {
                    "code" => Tab::Code,
                    "imports" => Tab::Imports,
                    "log" => Tab::Log,
                    _ => Tab::Overview,
                }
            }
            "find" => {
                if let Some((_, cv)) = &mut self.code {
                    cv.search = arg.to_string();
                    cv.refilter();
                    if let Some(&i) = cv.filtered.first() {
                        cv.open(i, true);
                    }
                }
            }
            "options" => self.options = Some(Settings::load()),
            "rpcs3" => self.rpcs3 = Some((jobs::rpcs3_games(), String::new())),
            "firmware" => self.firmware = true,
            "decrypt" => self.decrypt = Some((PathBuf::from(arg), Some(PathBuf::from(arg)))),
            "scroll" => t.scroll = arg.parse().ok(),
            "move" => t.pointer = xy(),
            "click" => {
                t.pointer = xy();
                t.pending_click = xy();
            }
            "wait" => t.wait = arg.parse().unwrap_or(10),
            "shot" => {
                t.shot = Some(arg.to_string());
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            "quit" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => eprintln!("test: unknown step {step}"),
        }
    }
}

impl eframe::App for App {
    /// closing the window stops a running Ghidra job instead of leaving it behind
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(j) = &self.job {
            if j.ended.is_none() {
                j.cancel.cancel();
            }
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(t) = &mut self.test else { return };
        if let Some(p) = t.pointer {
            raw.events.push(egui::Event::PointerMoved(p));
        }
        if let Some(dy) = t.scroll.take() {
            raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, dy), modifiers: Default::default() });
        }
        if let Some(p) = t.pending_click.take() {
            for pressed in [true, false] {
                raw.events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.test.as_ref().is_some_and(|t| t.pos == 0 && t.wait == 20) {
            eprintln!("test: first frame");
        }
        self.run_test(ctx);
        self.poll_job();
        // drag and drop a game folder or file anywhere
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if let Some(p) = dropped.into_iter().next() {
            self.start_add(p);
        }
        // Escape goes back to the library
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.page.is_some() {
            self.page = None;
        }
        self.top_bar(ctx);
        self.job_bar(ctx);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 24, right: 24, top: 14, bottom: 10 })).show(ctx, |ui| {
            match self.page.clone() {
                None => self.library(ui),
                Some(d) => {
                    // the banner runs edge to edge
                    let r = ui.max_rect().expand2(Vec2::new(24.0, 14.0));
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(Rect::from_min_max(r.min, Pos2::new(r.right(), ui.max_rect().bottom()))), |ui| self.game_page(ui, d));
                }
            }
        });
        self.options_window(ctx);
        self.rpcs3_window(ctx);
        self.decrypt_window(ctx);
        self.firmware_window(ctx);
        self.licence_window(ctx);
        // drop overlay
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = ctx.screen_rect();
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop")));
            p.rect_filled(r, CornerRadius::ZERO, alpha(BG, 0.85));
            p.rect_stroke(r.shrink(18.0), CornerRadius::same(24), stroke(3.0, ACCENT2), StrokeKind::Inside);
            p.text(r.center(), Align2::CENTER_CENTER, "Drop to add this PS3 game", bold(30.0), TEXT);
        }
        // toast
        if let Some((s, c, t)) = &self.toast {
            let age = t.elapsed().as_secs_f32();
            if age > 4.0 {
                self.toast = None;
            } else {
                let a = (age * 4.0).min(1.0).min((4.0 - age) * 2.0);
                let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("toast")));
                let g = p.layout_no_wrap(s.clone(), bold(14.5), alpha(TEXT, a));
                let sr = ctx.screen_rect();
                let r = Rect::from_center_size(Pos2::new(sr.center().x, sr.top() + 96.0 - 10.0 * (1.0 - a)), g.size() + Vec2::new(40.0, 22.0));
                p.rect_filled(r.translate(Vec2::new(0.0, 4.0)), CornerRadius::same(20), alpha(Color32::BLACK, 0.4 * a));
                p.rect(r, CornerRadius::same(20), alpha(PANEL, a), stroke(1.5, alpha(*c, a)), StrokeKind::Inside);
                p.galley(r.min + Vec2::new(20.0, 11.0), g, alpha(TEXT, a));
                ctx.request_repaint();
            }
        }
        if self.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }
}

// ---------- command line (for scripts and tests) ----------

fn cli(args: &[String]) -> Option<i32> {
    let cmd = args.get(1)?.as_str();
    if !matches!(cmd, "--add" | "--decompile" | "--export" | "--to-cpp" | "--to-rust" | "--build-native" | "--export-exe" | "--export-exe-full" | "--export-appimage" | "--export-appimage-full" | "--build-source" | "--build-game-source" | "--recompile" | "--install-firmware" | "--list" | "--help") {
        return None;
    }
    if cmd == "--help" {
        println!("ps3-decomp-studio                 open the Studio\nps3-decomp-studio --add PATH      add a game folder or executable\nps3-decomp-studio --decompile P   add (if needed) and decompile; P is a game or a project folder\nps3-decomp-studio --export P      write the C again from a finished Ghidra analysis\nps3-decomp-studio --to-cpp P      write a C++ copy of the decompiled code (decomp-cpp)\nps3-decomp-studio --to-rust P     write an unsafe Rust copy of the decompiled code (decomp-rust)\nps3-decomp-studio --build-source P  compile the decompiled C and list the functions the compiler refuses (needs clang)\nps3-decomp-studio --build-native P  build the game as a native app in ~/Games/PS3 Native (Linux)\nps3-decomp-studio --export-exe P  make a Windows folder with the game's own .exe (--export-exe-full also copies the game files)\nps3-decomp-studio --export-appimage P  make one AppImage file for Linux (--export-appimage-full also puts the game files in)\nps3-decomp-studio --build-game-source P  build a playable .exe from the C of the Studio's own decompiler (Apache: Air Assault)\nps3-decomp-studio --recompile P   recompile the game itself to a Windows .exe (games with a known port: Demon's Souls, Apache: Air Assault)\nps3-decomp-studio --install-firmware PS3UPDAT.PUP  install the PS3 system software for native games\nps3-decomp-studio --list          list the projects");
        return Some(0);
    }
    if cmd == "--list" {
        for p in jobs::list_projects() {
            println!("{}\t{}\t{}\t{}", p.dir.display(), p.title, if p.decompiled { "decompiled" } else { "added" }, p.functions);
        }
        return Some(0);
    }
    let Some(path) = args.get(2).map(PathBuf::from) else {
        eprintln!("{cmd} needs a path");
        return Some(2);
    };
    let (tx, rx) = channel::<Msg>();
    let printer = std::thread::spawn(move || {
        for m in rx {
            match m {
                Msg::Line(s, k) => println!("{}{s}", match k { Kind::Ok => "ok: ", Kind::Warn => "warning: ", Kind::Err => "error: ", Kind::Info => "" }),
                Msg::Stage(s) => println!("== {s}"),
                _ => {}
            }
        }
    });
    let r = (|| {
        if cmd == "--install-firmware" {
            return native::install_firmware(&path, &tx, &Cancel::default());
        }
        let dir = if path.join("info.json").exists() { path.clone() } else { jobs::add_game(&path, &tx)? };
        match cmd {
            "--add" => {}
            "--to-cpp" => {
                convert::export_cpp(&dir, &tx)?;
            }
            "--to-rust" => {
                convert::export_rust(&dir, &tx)?;
            }
            "--build-source" => {
                srcbuild::build(&dir, &tx, &Cancel::default())?;
            }
            "--build-native" => {
                let p = jobs::read_project(&dir).ok_or("not a project folder")?;
                native::build_game(&p, &tx, &Cancel::default())?;
            }
            "--recompile" | "--build-game-source" => {
                let p = jobs::read_project(&dir).ok_or("not a project folder")?;
                if !recomp::licence_known(&p) && args.get(3).map(String::as_str) != Some("--accept-microsoft-license") {
                    return Err(format!("this downloads Microsoft's C runtime and Windows SDK: read the licence ({}) and add --accept-microsoft-license if you accept it", recomp::MS_LICENCE));
                }
                recomp::recompile(&p, cmd == "--build-game-source", &tx, &Cancel::default())?;
            }
            "--export-appimage" | "--export-appimage-full" => {
                if !native::supported() {
                    return Err("AppImages can only be made on Linux".into());
                }
                let p = jobs::read_project(&dir).ok_or("not a project folder")?;
                appimage::export(&p, cmd.ends_with("-full"), &tx, &Cancel::default())?;
            }
            "--export-exe" | "--export-exe-full" => {
                let p = jobs::read_project(&dir).ok_or("not a project folder")?;
                winexport::export(&p, cmd.ends_with("-full"), &tx, &Cancel::default())?;
            }
            _ => {
                jobs::decompile(&dir, &tx, &Cancel::default(), cmd == "--export")?;
            }
        }
        Ok::<_, String>(dir)
    })();
    drop(tx);
    let _ = printer.join();
    match r {
        Ok(d) => {
            println!("done: {}", d.display());
            Some(0)
        }
        Err(e) => {
            match e.strip_prefix(ps3::ENCRYPTED).and_then(|m| m.split_once('\n')) {
                Some((msg, file)) => eprintln!("needs decrypting: {msg}\nfile: {file}"),
                None if e.starts_with(native::FIRMWARE_MARK) => eprintln!("needs the PS3 system software: download PS3UPDAT.PUP from {} and run --install-firmware with it", native::FIRMWARE_PAGE),
                None => eprintln!("error: {e}"),
            }
            Some(1)
        }
    }
}

fn app_icon() -> egui::IconData {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png")).map(|i| i.to_rgba8()).ok();
    img.map(|i| egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() }).unwrap_or_default()
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if std::env::var_os("PS3DS_TEST").is_some() {
        eprintln!("test: main");
    }
    if let Some(code) = cli(&args) {
        std::process::exit(code);
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("PS3 Decomp Studio").with_icon(app_icon()).with_inner_size([1360.0, 860.0]).with_min_inner_size([980.0, 640.0]).with_app_id("ps3-decomp-studio"),
        ..Default::default()
    };
    eframe::run_native("PS3 Decomp Studio", opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
