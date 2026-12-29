#!/usr/bin/env python3
"""ps3dec: a PS3 decompiler that starts from exact translated code (ps3recomp's lifter) and only makes changes that keep
the behaviour. Stage 1: registers become variables, parameters and results are found over the whole program, saved
registers and unused values disappear, compares become conditions.
    ps3dec.py RECOMPILED_DIR FUNCTIONS_JSON EBOOT_ELF OUT [FROM-TO]     (FROM-TO: only functions at these addresses)"""
import bisect, collections, glob, json, os, re, struct, sys

# ---------------------------------------------------------------- variables as bits: r0-31, f0-31, crf0-7, xer ctr lr
R = lambda n: n
F = lambda n: 32 + n
CR = lambda n: 64 + n
XER, CTR, LR, CRW = 72, 73, 74, 75                     # CRW: the whole condition register, for functions that need it
def B(*v):
    x = 0
    for i in v: x |= 1 << i
    return x
def bits(x):
    while x:
        b = x & -x; yield b.bit_length() - 1; x ^= b
def vname(v):
    if v >= 1000: return f't{v - 1000}'
    return f'r{v}' if v < 32 else f'f{v - 32}' if v < 64 else f'c{v - 64}' if v < 72 else {XER: 'xer', CTR: 'ctr', LR: 'lr', CRW: 'cr'}[v]
ARGS = B(*range(3, 11)) | B(*[F(i) for i in range(1, 14)])
VOLATILE = B(0, *range(3, 13)) | B(*[F(i) for i in range(0, 14)]) | B(CR(0), CR(1), CR(5), CR(6), CR(7), XER, CTR, LR)
SCRATCH = VOLATILE & ~ARGS                              # never carries a value from one function to another
SAVED = B(*range(14, 32)) | B(*[F(i) for i in range(14, 32)]) | B(CR(2), CR(3), CR(4))
RESULT = B(3, F(1))
PINNED = B(1, 2, 13)                                   # stay in the machine state: stack, data base, thread

# ---------------------------------------------------------------- statements
class S:
    __slots__ = ('k', 'd', 'e', 'x', 'use', 'df', 'may')
    def __init__(s, k, d=None, e=None, x=None):
        s.k, s.d, s.e, s.x = k, d, e, x; s.use = s.df = s.may = 0; s.fix()
    def fix(s):
        if s.k == 'set': s.df = B(s.d); s.use = uses(s.e)
        elif s.k == 'store': s.use = uses(s.e[0]) | uses(s.e[1])
        elif s.k == 'if': s.use = uses(s.e)
# expressions: ('v',n) ('c',int) ('op',o,a,b) ('un',o,a) ('ld',size,addr) ('fn',name,args...) ('cmp',kind,a,b) ('bit',which,e)
def uses(e):
    k = e[0]
    if k == 'v': return 1 << e[1]
    if k in 'c' or k == 'fc': return 0
    u = 0
    for a in e[1:]:
        if isinstance(a, tuple): u |= uses(a)
    return u
def loads(e): return e[0] == 'ld' or any(isinstance(a, tuple) and loads(a) for a in e[1:])
def size(e): return 1 + sum(size(a) for a in e[1:] if isinstance(a, tuple))
def count(e, v): return 1 if e == ('v', v) else sum(count(a, v) for a in e[1:] if isinstance(a, tuple))
def subst(e, v, w):
    if e == ('v', v): return w
    if e[0] in ('v', 'c', 'fc'): return e
    return simp(tuple(subst(a, v, w) if isinstance(a, tuple) else a for a in e))
M64 = (1 << 64) - 1
def s64(x): x &= M64; return x - (1 << 64) if x >> 63 else x
def s32(x): x &= 0xFFFFFFFF; return x - (1 << 32) if x >> 31 else x
def simp(e):
    if e[0] == 'op':
        o, a, b = e[1:]
        if a[0] == 'c' and b[0] == 'c':
            x, y = a[1], b[1]
            if o == '+': return ('c', s64(x + y))
            if o == '-': return ('c', s64(x - y))
            if o == '|': return ('c', s64((x & M64) | (y & M64)))
            if o == '&': return ('c', s64(x & y & M64))
        if o in '+-|^' and b == ('c', 0): return a
        if o == '+' and a[0] == 'c': a, b = b, a; e = ('op', '+', a, b)
        if o == '+' and b[0] == 'c' and a[0] == 'op' and a[1] == '+' and a[3][0] == 'c': return simp(('op', '+', a[2], ('c', s64(a[3][1] + b[1]))))
        if o == '|' and a == b: return a
    if e[0] == 'un':
        o, a = e[1:]
        if a[0] == 'c':
            x = a[1]
            r = {'u32': x & 0xFFFFFFFF, 's32': s32(x), 's16': ((x & 0xFFFF) ^ 0x8000) - 0x8000, 's8': ((x & 0xFF) ^ 0x80) - 0x80}.get(o)
            if r is not None: return ('c', r)
        if o == 'u32' and (a[0] == 'ld' and a[1] in ('8', '16', '32') or a[0] == 'un' and a[1] in ('u32', 'u16', 'u8')): return a
        if o in ('u32', 's32') and a[0] == 'un' and a[1] in ('u32', 's32'): return simp(('un', o, a[2]))
        if o == 'f32' and a[0] == 'ld' and a[1] == 'f': return a
        if o == 'f32' and a[0] == 'un' and a[1] == 'f32': return a
    if e[0] == 'ld': return ('ld', e[1], low(e[2]))
    return e
def low(a):
    """an address: only its low 32 bits count"""
    while a[0] == 'un' and a[1] in ('u32', 's32'): a = a[2]
    if a[0] == 'op' and a[1] in '+-':
        n = simp(('op', a[1], low(a[2]), low(a[3])))
        return n
    return a

# ---------------------------------------------------------------- reading the translated code
G = r'ctx->gpr\[(\d+)\]'; FR = r'ctx->fpr\[(\d+)\]'; H = r'(-?(?:0x[0-9A-Fa-f]+|\d+))(?:ULL|u)?'
num = lambda s: int(s, 0)
v = lambda s: ('v', int(s)); f = lambda s: ('v', 32 + int(s))
EA = r'(?:' + G + r' \+ ' + H + r'|\(' + G + r' \+ ' + G + r'\)|' + G + r')'
def ea(g):
    if g[0] is not None: return low(simp(('op', '+', v(g[0]), ('c', num(g[1])))))
    if g[2] is not None: return ('op', '+', v(g[2]), v(g[3]))
    return v(g[4])
RULES = []
def rule(rx):
    def w(fn): RULES.append((re.compile(rx + r'$'), fn)); return fn
    return w
def sset(d, e): return [S('set', int(d), simp(e))]
def fset(d, e): return [S('set', 32 + int(d), simp(e))]
op = lambda o, a, b: simp(('op', o, a, b)); un = lambda o, a: simp(('un', o, a)); C = lambda x: ('c', x)
simple = [
 (G + r' = ' + G + r' \+ \(int64_t\)\(' + H + r'\)', lambda m: sset(m[1], op('+', v(m[2]), C(num(m[3]))))),
 (G + r' = ' + G + r' \+ \(int64_t\)\(int32_t\)\(\(uint32_t\)' + H + r' << 16\)', lambda m: sset(m[1], op('+', v(m[2]), C(s32(num(m[3]) << 16))))),
 (G + r' = \(int64_t\)\(int32_t\)\(\(uint32_t\)' + H + r' << 16\)', lambda m: sset(m[1], C(s32(num(m[2]) << 16)))),
 (G + r' = \(int64_t\)\(int32_t\)\(' + H + r'\)', lambda m: sset(m[1], C(s32(num(m[2]))))),
 (G + r' = ' + G + r' ([|&^+\-]) ' + G, lambda m: sset(m[1], op(m[3], v(m[2]), v(m[4])))),
 (G + r' = ' + G + r' ([|&^]) ' + H, lambda m: sset(m[1], op(m[3], v(m[2]), C(num(m[4]))))),
 (G + r' = ' + G + r' ([|&^]) \(\(uint64_t\)' + H + r' << 16\)', lambda m: sset(m[1], op(m[3], v(m[2]), C(num(m[4]) << 16)))),
 (G + r' = ' + G + r' & ~' + G, lambda m: sset(m[1], ('op', '&', v(m[2]), ('un', '~', v(m[3]))))),
 (G + r' = ~\(' + G + r' \| ' + G + r'\)', lambda m: sset(m[1], ('un', '~', op('|', v(m[2]), v(m[3]))))),
 (G + r' = \(uint64_t\)0 - ' + G, lambda m: sset(m[1], ('un', '-', v(m[2])))),
 (G + r' = \(int64_t\)\(int(32|16|8)_t\)' + G, lambda m: sset(m[1], un('s' + m[2], v(m[3])))),
 (G + r' = ppc_rldicl\(' + G + r', 0, (32|48|56)\)', lambda m: sset(m[1], un({'32': 'u32', '48': 'u16', '56': 'u8'}[m[3]], v(m[2])))),
 (G + r' = ppc_(rldicl|rldicr|rldic)\(' + G + r', (\d+), (\d+)\)', lambda m: sset(m[1], ('fn', m[2], v(m[3]), C(int(m[4])), C(int(m[5]))))),
 (G + r' = ppc_rlw64\(' + G + r', (\d+), (\d+), (\d+), 0, 0\)', lambda m: sset(m[1], rlw(v(m[2]), int(m[3]), int(m[4]), int(m[5])))),
 (G + r' = \(uint64_t\)\(\(int64_t\)\(int32_t\)' + G + r' \* \(int64_t\)\(int32_t\)' + G + r'\)', lambda m: sset(m[1], ('op', '*', un('s32', v(m[2])), un('s32', v(m[3]))))),
 (G + r' = ' + G + r' \* \(uint64_t\)\(int64_t\)\(' + H + r'\)', lambda m: sset(m[1], ('op', '*', v(m[2]), C(num(m[3]))))),
 (G + r' = vm_read(8|16|32|64)\(' + EA + r'\)', lambda m: sset(m[1], ('ld', m[2], ea(m.groups()[2:])))),
 (r'vm_write(8|16|32|64)\(' + EA + r', ' + G + r'\)', lambda m: [S('store', None, (ea(m.groups()[1:6]), v(m[7])), m[1])]),
 (r'\{ uint32_t tmp = vm_read32\(' + EA + r'\); float ftmp; memcpy\(&ftmp, &tmp, 4\); ' + FR + r' = ftmp; \}', lambda m: fset(m[6], ('ld', 'f', ea(m.groups()[:5])))),
 (r'\{ uint64_t tmp = vm_read64\(' + EA + r'\); memcpy\(&' + FR + r', &tmp, 8\); \}', lambda m: fset(m[6], ('ld', 'd', ea(m.groups()[:5])))),
 (r'\{ float ftmp = \(float\)' + FR + r'; uint32_t tmp; memcpy\(&tmp, &ftmp, 4\); vm_write32\(' + EA + r', tmp\); \}', lambda m: [S('store', None, (ea(m.groups()[1:6]), f(m[1])), 'f')]),
 (r'\{ uint64_t tmp; memcpy\(&tmp, &' + FR + r', 8\); vm_write64\(' + EA + r', tmp\); \}', lambda m: [S('store', None, (ea(m.groups()[1:6]), f(m[1])), 'd')]),
 (FR + r' = ' + FR, lambda m: fset(m[1], f(m[2]))),
 (FR + r' = -' + FR, lambda m: fset(m[1], ('un', '-', f(m[2])))),
 (FR + r' = (fabs|sqrt|ppu_frsp)\(' + FR + r'\)', lambda m: fset(m[1], ('fn', m[2], f(m[3])))),
 (FR + r' = ppu_fp_single\(ppu_f(add|sub|mul|div)\(' + FR + r', ' + FR + r'\)\)', lambda m: fset(m[1], ('fn', 'f' + m[2] + 's', f(m[3]), f(m[4])))),
 (FR + r' = ppu_f(add|sub|mul|div)\(' + FR + r', ' + FR + r'\)', lambda m: fset(m[1], ('fn', 'f' + m[2], f(m[3]), f(m[4])))),
 (FR + r' = ppu_fp_single\(ppu_fmadd_core\(' + FR + r', ' + FR + r', ' + FR + r', (\d), (\d)\)\)', lambda m: fset(m[1], ('fn', {'00': 'fmadds', '10': 'fmsubs', '01': 'fnmadds', '11': 'fnmsubs'}[m[5] + m[6]], f(m[2]), f(m[3]), f(m[4])))),
 (FR + r' = ppu_fmadd_core\(' + FR + r', ' + FR + r', ' + FR + r', (\d), (\d)\)', lambda m: fset(m[1], ('fn', {'00': 'fmadd', '10': 'fmsub', '01': 'fnmadd', '11': 'fnmsub'}[m[5] + m[6]], f(m[2]), f(m[3]), f(m[4])))),
 (FR + r' = \(' + FR + r' >= 0\.0\) \? ' + FR + r' : ' + FR, lambda m: fset(m[1], ('fn', 'fsel', f(m[2]), f(m[3]), f(m[4])))),
 (r'ctx->ctr = ' + G, lambda m: [S('set', CTR, v(m[1]))]),
 (r'ctx->lr = ' + G, lambda m: [S('set', LR, v(m[1]))]),
 (G + r' = ctx->lr', lambda m: sset(m[1], ('v', LR))),
 (r'uint64_t _cs_(\d+) = ' + G, lambda m: []),
 (G + r' = _cs_(\d+)', lambda m: []),
]
def rlw(a, sh, mb, me):
    """rotate and mask of 32 bits: the usual shapes have a simpler name"""
    if mb == 0 and me == 31 - sh: return ('fn', 'shl32', a, C(sh))
    if me == 31 and sh == 32 - mb and sh: return ('fn', 'shr32', a, C(32 - sh))
    if sh == 0 and mb <= me: return ('op', '&', a, C(sum(1 << (31 - i) for i in range(mb, me + 1))))
    return ('fn', 'rlwinm', a, C(sh), C(mb), C(me))
SIMPLE = [(re.compile(rx + '$'), fn) for rx, fn in simple]
CMP = re.compile(r'\{ (u?int64_t|double) a = (.*?); \1 b = (.*?); uint32_t cr_val = .*?<< (\d+)\)\) \| \(cr_val << \d+\); \}$')
def cmpop(s):
    m = re.match(r'\((u?int(?:32|64)_t)\)' + G + '$', s)
    if m: return ('un', {'int32_t': 's32', 'uint32_t': 'u32'}[m[1]], v(m[2])) if '32' in m[1] else v(m[2])
    m = re.match(FR + '$', s)
    if m: return f(m[1])
    m = re.match(r'\(u?int64_t\)' + H + '$', s)
    return C(num(m[1])) if m else None
BIT = re.compile(r'if \((\()?(!)?\(\(ctx->cr >> (\d+)\) & 1\)\)?\)+ (.*)$')
UPD = re.compile(r'^(.*[;}]) ctx->gpr\[(\d+)\] \+= ' + H + r';$')
CALL = re.compile(r'ctx->lr = 0x[0-9A-F]+; (?:func_([0-9A-F]{8})|(ps3_indirect_call)|(\w+))\(ctx(?:, [^)]*)?\); DRAIN_TRAMPOLINE\(ctx\)$')
TRAMP = re.compile(r'\{ g_trampoline_fn = \(void\(\*\)\(void\*\)\)func_([0-9A-F]{8}); return; \}$')
ALLREG = re.compile(r'ctx->(gpr|fpr)\[(\d+)\]|ctx->(xer|ctr|lr|cr)\b')
def rawuse(t):
    """registers of a statement that is kept as it is: (reads, certain writes, possible writes)"""
    rd = wr = 0
    for m in ALLREG.finditer(t):
        n = (int(m[2]) + (32 if m[1] == 'fpr' else 0)) if m[1] else {'xer': XER, 'ctr': CTR, 'lr': LR, 'cr': CRW}[m[3]]
        after = t[m.end():m.end() + 4]; before = t[max(0, m.start() - 9):m.start()]
        if re.match(r' = (?!=)', after): wr |= 1 << n
        elif re.match(r' [+\-|&^]?= ', after) and not re.match(r' [=!<>]=', after): wr |= 1 << n; rd |= 1 << n
        elif re.search(r'memcpy\(&$', before): wr |= 1 << n; rd |= 1 << n
        elif before.endswith('&'): rd |= 1 << n; wr |= 1 << n
        else: rd |= 1 << n
    return rd | wr, 0, wr
def parse(line, need_cr):
    """one line -> list of statements, or a control statement"""
    t = line.strip()
    t = re.sub(r'\s*/\*.*?\*/', '', t).strip()
    if t in ('', ';', 'PPU_MM_SNAP', 'const ppu_mm _mm = ppu_mm_take(); (void)_mm;'): return []
    m = UPD.match(t)
    if m: return parse(m[1], need_cr) + sset(m[2], op('+', v(m[2]), C(num(m[3]))))
    t0 = t; t = t.rstrip(';') if not t.endswith('}') else t
    if t == 'return': return [S('ret')]
    m = re.match(r'goto loc_([0-9A-F]+)$', t)
    if m: return [S('goto', x=int(m[1], 16))]
    m = TRAMP.match(t)
    if m: return [S('tail', x=int(m[1], 16))]
    m = CALL.match(t)
    if m: return [S('call', x=int(m[1], 16) if m[1] else m[2] or m[3])]
    if t == 'lv2_syscall(ctx)': return [S('call', x='lv2_syscall')]
    m = BIT.match(t)
    if m:
        n = int(m[3]); bit = {3: 'lt', 2: 'gt', 1: 'eq', 0: 'so'}[n & 3]
        c = ('fn', 'BIT', ('v', CRW), C(n)) if need_cr else ('bit', bit, ('v', CR(7 - n // 4)))
        if m[2]: c = ('not', c)
        r = m[4].strip().rstrip(';'); g = re.match(r'goto loc_([0-9A-F]+)$', r); tr = TRAMP.match(r)
        return [S('if', e=c, x=('goto', int(g[1], 16)) if g else ('tail', int(tr[1], 16)) if tr else ('ret',) if r == 'return' else ('raw', r))]
    m = re.match(r'if \(\(--ctx->ctr (!=|==) 0\)\) goto loc_([0-9A-F]+)$', t)
    if m: return [S('set', CTR, op('+', ('v', CTR), C(-1))), S('if', e=('rel', m[1], ('v', CTR), C(0)), x=('goto', int(m[2], 16)))]
    if t.startswith('switch ((uint32_t)ctx->ctr)'):
        return [S('switch', e=('v', CTR), x=[(int(a, 16), int(b, 16)) for a, b in re.findall(r'case (0x[0-9A-Fa-f]+)u: goto loc_([0-9A-F]+);', t)])]
    if not need_cr:
        m = CMP.match(t)
        if m:
            a, b = cmpop(m[2]), cmpop(m[3])
            if a and b: return [S('set', CR(int(m[4]) // 4 ^ 7 if False else 7 - int(m[4]) // 4), ('cmp', {'int64_t': 's', 'uint64_t': 'u', 'double': 'f'}[m[1]], a, b))]
    for rx, fn in SIMPLE:
        m = rx.match(t)
        if m: return fn(m)
    if re.search(r'\bctx\b(?!->)|return|goto', t0): raise ValueError('a special instruction')
    s = S('raw', x=t0); s.use, s.df, s.may = rawuse(t0)
    return [s]

VECT = set()                                          # routines that save or restore vector registers
def vect(a):
    x = S('raw', x=f'VECTORS(func_{a:08X}, r0, r11, r12);'); x.use = B(0, 11, 12); x.may = B(12); return x
LABEL = re.compile(r'\s*loc_([0-9A-F]+):')
MFCR = re.compile(r'\s*ctx->gpr\[(\d+)\] = ctx->cr;')
MTCR = re.compile(r'\s*ctx->cr = \(ctx->cr & 0x\w+\) \| \(\(uint32_t\)ctx->gpr\[\d+\] & 0x\w+\);')
def crsaves(ls):
    """the condition register put on the stack at the start and taken back at the end: not needed in C"""
    ls = list(ls); any_ = False
    for i, l in enumerate(ls):
        m = MFCR.match(l)
        if not m: continue
        for j in range(i + 1, min(i + 60, len(ls))):
            if re.match(r'\s*vm_write32\(ctx->gpr\[1\] \+ 0x[0-9A-Fa-f]+, ctx->gpr\[' + m[1] + r'\]\);', ls[j]): ls[i] = ls[j] = ''; any_ = True; break
            if re.search(r'gpr\[' + m[1] + r'\]', ls[j]) or 'return' in ls[j]: break
    if any_: ls = ['' if MTCR.match(l) else l for l in ls]
    elif any(MTCR.match(l) for l in ls): ls = ['' if MTCR.match(l) and re.search(r'vm_read32\(ctx->gpr\[1\]', ' '.join(ls[max(0, i - 25):i])) else l for i, l in enumerate(ls)]
    return ls
class Func: pass
def main():
    rec, fj, elf, out = sys.argv[1:5]; span = [int(x, 16) for x in sys.argv[5].split('-')] if len(sys.argv) > 5 else None
    text = {}
    for fn in sorted(glob.glob(rec + '/ppu_recomp_0*.cpp')):
        for m in re.finditer(r'(?ms)^void func_([0-9A-F]{8})\(ppu_context\* ctx\) \{\n(.*?)^\}', open(fn).read()): text[int(m[1], 16)] = m[2]
    img = open(elf, 'rb').read(); segs = []
    ph, n = struct.unpack_from('>Q', img, 32)[0], struct.unpack_from('>H', img, 56)[0]
    for i in range(n):
        ty, fl, off, va, pa, fs, ms, al = struct.unpack_from('>IIQQQQQQ', img, ph + i * 56)
        if ty == 1 and fs: segs.append((va, fs, off))
    def word(a):
        for va, fs, off in segs:
            if va <= a and a + 4 <= va + fs: return struct.unpack_from('>I', img, off + a - va)[0]
    fl = json.load(open(fj)); tl = sorted((int(e['start'], 16), int(e['end'], 16), int(e['toc'], 16)) for e in fl if e.get('toc')); ts = [x[0] for x in tl]
    def toc(a):
        i = bisect.bisect_right(ts, a) - 1
        return tl[i][2] if i >= 0 and a < tl[i][1] else 0
    opd = {int(e['start'], 16) for e in fl if e.get('opd')}
    called = set(opd)
    for t in text.values(): called.update(int(x, 16) for x in re.findall(r'; func_([0-9A-F]{8})\(ctx\); DRAIN', t))
    savers = set(); glue = {}
    for a, t in text.items():
        body = [x.strip() for x in t.split('\n') if x.strip() and x.strip() != 'PPU_MM_SNAP'][:1]
        if a > 0x780000 and body and re.match(r'(vm_write64\(ctx->gpr\[(?:1|11|12)\] \+ -0x\w+, ctx->gpr\[(1[4-9]|2\d|3[01])\]\)|ctx->gpr\[(1[4-9]|2\d|3[01])\] = vm_read64\(ctx->gpr\[(?:1|11|12)\] \+ -0x|ctx->gpr\[0\] = vm_read64\(ctx->gpr\[1\] \+ 0x10\)|\{ uint64_t tmp(; memcpy\(&tmp, &ctx->fpr\[(1[4-9]|2\d|3[01])\]| = vm_read64\(ctx->gpr\[(?:1|11|12)\] \+ -0x\w+\); memcpy\(&ctx->fpr\[(1[4-9]|2\d|3[01])\]))', body[0]): savers.add(a)
        b3 = ' '.join(x.strip() for x in t.split('\n') if x.strip() and x.strip() != 'PPU_MM_SNAP')[:400]
        if a > 0x780000 and re.match(r'(ctx->gpr\[(11|12)\] = \(int64_t\)\(int32_t\)\(-\d+\); )?\{ uint64_t ea = \(\(ctx->gpr\[(11|12)\] \+ ctx->gpr\[0\]\)\) & ~0xFULL; vm_raw_(st|ld)16\((ea, )?&ctx->vr\[(2\d|3[01])\]', b3): VECT.add(a)
    sys.stderr.write(f'{len(text)} functions, {len(called)} are called, {len(savers)} register savers, {len(VECT)} for vectors\n')
    import pickle
    funcs = {}; why = collections.Counter(); nraw = collections.Counter()
    for a in sorted(called & set(text) - savers - VECT):
        try: g = build(a, text, called, savers, toc(a), word)
        except ValueError as e: g = str(e)
        if isinstance(g, str): why[g] += 1
        else: funcs[a] = g
    sys.stderr.write(f'{len(funcs)} read; ' + str(why.most_common(12)) + '\n')
    analyse(funcs, why)
    sys.setrecursionlimit(10000)
    for g in funcs.values():
        if span and not span[0] <= g.a < span[1] and not g.bad: g.bad = 'left as the original'
    pre = open(sorted(glob.glob(rec + '/ppu_recomp_0*.cpp'))[0]).read(); os.makedirs(out, exist_ok=True)
    with open(out + '/game.h', 'w') as o: o.write(pre[:re.search(r'(?m)^void func_', pre).start()] + '\n' + open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'game_head.h')).read())
    emit(funcs, out, toc, opd)
    sys.stderr.write(str(why.most_common(12)) + '\n')

def build(a, text, called, savers, toc, word):
    """collects the pieces of one function (the lifter splits some), only what can be reached"""
    g = Func(); g.a = a; g.toc = toc; blocks = {}; order = []; todo = [a]; seen = set(); labels = {}
    pieces = {}
    def piece(p):
        t = text[p]; lines = t.split('\n'); need = 'ctx->cr' in re.sub(r'ctx->cr = \(ctx->cr & ~\(0xFu << \d+\)\) \| \(cr_val << \d+\)|\(\(ctx->cr >> \d+\) & 1\)', '', t)
        return lines, need
    got = {}; lab = {}
    def load(p):
        """a piece's lines and labels, when something reachable leads to it"""
        if p in got: return True
        if p not in text: return False
        got[p] = ls = crsaves(text[p].split('\n')); lab.setdefault(p, (p, -1))
        for i, l in enumerate(ls):
            m = LABEL.match(l)
            if m and int(m[1], 16) == p: lab[p] = (p, i)      # a loop back to the very start
            elif m: lab.setdefault(int(m[1], 16), (p, i))
        return True
    load(a)
    for attempt in (False, True):
        blocks = {}; q = [a]; bad = None
        while q:
            b = q.pop()
            if b in blocks: continue
            if b not in lab and not (isinstance(b, int) and load(b)): return 'a label is missing'
            if len(got) > 60: return 'too many pieces'
            p, i = lab[b]; ls = got[p]; st = []; nx = None; i += 1
            while True:
                if i >= len(ls): nx = ('ret',); break
                m = LABEL.match(ls[i])
                if m: nx = ('goto', int(m[1], 16)); break
                r = parse(ls[i], attempt); i += 1; stop = False
                for s in r:
                    if s.k == 'call' and s.x in VECT: s = vect(s.x)
                    if s.k == 'raw' and s.use & B(CRW) and not attempt: bad = 'cr'
                    if s.k == 'ret': nx = ('ret',); stop = True; break
                    if s.k == 'goto': nx = ('goto', s.x); stop = True; break
                    if s.k == 'tail': nx = ('tail', s.x); stop = True; break
                    if s.k == 'switch': nx = ('switch', s); stop = True; break
                    if s.k == 'if' and s.x[0] == 'raw': return 'an unknown branch'
                    if s.k == 'if':
                        # the block ends here; the rest is a block of its own
                        key = ('n', p, i, len(st)); lab[key] = (p, i - 1); st.append(s); nx = ('goto', key); stop = True; break
                    st.append(s)
                if stop: break
            for s in st:
                if s.k == 'if' and s.x[0] == 'tail' and s.x[1] not in called and s.x[1] not in savers: s.x = ('goto', s.x[1])
                if s.k == 'if' and s.x[0] == 'goto': q.append(s.x[1])
            if nx[0] == 'tail' and nx[1] not in called and nx[1] not in savers: nx = ('goto', nx[1])
            if nx[0] == 'tail' and nx[1] in savers: nx = ('ret',)
            if nx[0] == 'tail' and nx[1] in VECT: st.append(vect(nx[1])); nx = ('ret',)
            if nx[0] == 'goto': q.append(nx[1])
            if nx[0] == 'switch': q.extend(t for _, t in nx[1].x)
            blocks[b] = [st, nx]
        if not (bad and not attempt): break
    g.need_cr = attempt; g.blocks = blocks; g.savers = savers
    clean(g, word)
    return g

def clean(g, word):
    """what the compiler added around the program: saved registers, data base"""
    written = 0
    for st, nx in g.blocks.values():
        for s in st: written |= s.df | s.may
    for b, (st, nx) in g.blocks.items():
        o = []; based = True                        # r2 holds this function's data base
        for s in st:
            if s.k == 'call' and s.x in g.savers: continue
            if s.k == 'set' and s.d == 2 and not (s.e == ('ld', '64', ('op', '+', ('v', 1), ('c', 0x28)))) and (s.e[0] != 'ld' or uses(s.e) & B(2)): raise ValueError('sets its own data base')
            if s.k == 'store' and g.toc and s.x == '64' and s.e == (('op', '+', ('v', 1), ('c', 0x28)), ('v', 2)): continue
            # data base: constants from the table behind r2
            if s.k == 'set' and s.d == 2 and s.e == ('ld', '64', ('op', '+', ('v', 1), ('c', 0x28))): s = S('settoc'); based = True
            elif s.k == 'set' and s.d == 2: based = False
            elif based and g.toc and s.k in ('set', 'store', 'if'):
                e = s.e
                def tc(x):
                    if x[0] == 'ld' and x[1] in ('32', 'f') and x[2][0] == 'op' and x[2][1] == '+' and x[2][2] == ('v', 2) and x[2][3][0] == 'c':
                        w = word(g.toc + x[2][3][1])
                        if w is not None: return ('c', w) if x[1] == '32' else ('fc', struct.unpack('>f', struct.pack('>I', w))[0])
                    if x[0] in ('v', 'c', 'fc'): return x
                    return simp(tuple(tc(y) if isinstance(y, tuple) else y for y in x))
                if uses(e if s.k != 'store' else ('x', *e)) & B(2):
                    if s.k == 'store':
                        if not (e[1] == ('v', 2)): s.e = tuple(tc(x) for x in e); s.fix()
                    else: s.e = tc(e); s.fix()
            o.append(s)
        g.blocks[b][0] = o
    # the return address: only ever saved and restored
    hold = {b: None for b in g.blocks}; hold[g.a] = 0; q = [g.a]
    def run(b, k, change):
        o = []
        for s in g.blocks[b][0]:
            if s.k == 'set' and s.d == LR: continue
            if s.k == 'set' and s.e == ('v', LR): k |= 1 << s.d; continue
            if s.k == 'store' and s.e[1][0] == 'v' and k >> s.e[1][1] & 1 and uses(s.e[0]) == B(1): continue
            k = 0 if s.k == 'call' else k & ~(s.df | s.may); o.append(s)
        if change: g.blocks[b][0] = o
        return k
    while q:
        b = q.pop(); k = run(b, hold[b], False)
        for t in succ(g, b):
            n = k if hold[t] is None else hold[t] & k
            if n != hold[t]: hold[t] = n; q.append(t)
    for b in g.blocks: run(b, hold[b] or 0, True)
    # nonvolatile registers saved at the start and restored at the end
    slots = {}
    for st, nx in g.blocks.values():
        for s in st:
            if s.k == 'store' and s.x in ('64', 'd') and s.e[1][0] == 'v' and (1 << s.e[1][1]) & SAVED and s.e[0][0] == 'op' and s.e[0][2] == ('v', 1): slots.setdefault((s.e[1][1]), []).append(s)
    g.saves = slots

# ---------------------------------------------------------------- the whole program: what goes in, what comes out
def analyse(funcs, why):
    """live registers over all functions at once"""
    for g in funcs.values():
        g.livein = 0; g.maybe = 0; g.retuse = 0
        # registers still holding the caller's value: a save of one of them is no use
        ent = {b: None for b in g.blocks}; ent[g.a] = SAVED; q = [g.a]
        while q:
            b = q.pop(); k = ent[b]
            for s in g.blocks[b][0]: k &= ~(s.df | s.may)
            for t in succ(g, b):
                n = k if ent[t] is None else ent[t] & k
                if n != ent[t]: ent[t] = n; q.append(t)
        for b, (st, nx) in g.blocks.items():
            k = ent[b] or 0; o = []
            for s in st:
                if s.k == 'store' and s.x in ('64', 'd') and s.e[1][0] == 'v' and (1 << s.e[1][1]) & k and uses(s.e[0]) == B(1): continue
                k &= ~(s.df | s.may); o.append(s)
            g.blocks[b][0] = o
        g.pred = collections.defaultdict(list)
        for b in g.blocks:
            for t in succ(g, b): g.pred[t].append(b)
    # functions that hand their own unknown parameters on to a call we can't look into
    first = {}
    for g in funcs.values():
        g.ever = 0; fs = set(); seen = {g.a}; q = [g.a]
        while q:
            b = q.pop(); st, nx = g.blocks[b]; hit = False
            for s in st:
                if s.k == 'call': fs.add(s.x); hit = True; break
                if s.k == 'if' and s.x[0] == 'tail': fs.add(s.x[1])
            if hit: continue
            if nx[0] == 'tail': fs.add(nx[1])
            for t in succ(g, b):
                if t not in seen: seen.add(t); q.append(t)
        first[g.a] = fs
        for st, nx in g.blocks.values():
            pass
    PASS.update(a for a, fs in first.items() if any(t not in funcs for t in fs)); more = True
    while more:
        n = {a for a, fs in first.items() if a not in PASS and fs & PASS}; PASS.update(n); more = bool(n)
    callers = collections.defaultdict(set)
    for g in funcs.values():
        for st, nx in g.blocks.values():
            for s in st:
                if s.k == 'call': callers[s.x].add(g.a)
                if s.k == 'if' and s.x[0] == 'tail': callers[s.x[1]].add(g.a)
            if nx[0] == 'tail': callers[nx[1]].add(g.a)
    q = collections.deque(funcs); inq = set(funcs); rounds = 0
    while q:
        a = q.popleft(); inq.discard(a); g = funcs[a]; rounds += 1
        li, need = flow(g, funcs)
        for t, u in need.items():                  # results the callers use
            if t in funcs and u & ~funcs[t].retuse:
                funcs[t].retuse |= u
                if t not in inq: q.append(t); inq.add(t)
        li &= ARGS | SAVED
        if li != g.livein:
            g.livein = li
            for c in callers[a]:
                if c in funcs and c not in inq: q.append(c); inq.add(c)
    sys.stderr.write(f'{rounds} rounds\n')
    for g in funcs.values():
        if g.livein & SAVED: g.bad = "uses the caller's own registers"
        else: g.bad = None
    for g in funcs.values():                       # a function that needs its caller's registers needs the original caller too
        for st, nx in g.blocks.values():
            for t in [s.x for s in st if s.k == 'call'] + [s.x[1] for s in st if s.k == 'if' and s.x[0] == 'tail'] + ([nx[1]] if nx[0] == 'tail' else []):
                if t in funcs and funcs[t].livein & SAVED and not g.bad: g.bad = 'calls a piece of another function'
        if g.bad: why[g.bad] += 1
def succ(g, b):
    st, nx = g.blocks[b]; r = [s.x[1] for s in st if s.k == 'if' and s.x[0] == 'goto']
    if nx[0] == 'goto': r.append(nx[1])
    if nx[0] == 'switch': r += [t for _, t in nx[1].x]
    return r
def params(t, funcs):
    return funcs[t].livein & ARGS if t in funcs else ARGS
PASS = set()
def known(t, funcs): return t in funcs
def passed(t, funcs, setk):
    """the registers a call hands over"""
    if t in funcs: return params(t, funcs) | (setk if t in PASS else 0)
    return setk | (B(CTR) if t == 'ps3_indirect_call' else B(0, 11) if t == 'lv2_syscall' else 0)
def exitlive(g): return (g.ever | g.retuse) & RESULT
def flow(g, funcs, keep=False):
    """backwards: which registers are needed where. Returns (needed at the start, results used of callees)"""
    out = {b: 0 for b in g.blocks}; inn = {b: 0 for b in g.blocks}; need = collections.defaultdict(int)
    # registers this function may have set since the last call: only those are passed to functions it doesn't know
    if not hasattr(g, 'setin'):
        g.setin = {b: 0 for b in g.blocks}; q = list(g.blocks)
        while q:
            b = q.pop(); k = g.setin[b]
            for s in g.blocks[b][0]: k = 0 if s.k == 'call' else k | s.df | s.may
            for t in succ(g, b):
                if k & ~g.setin[t]: g.setin[t] |= k; q.append(t)
        for b, (st, nx) in g.blocks.items():
            k = g.setin[b]
            for s in st:
                if s.k == 'call': s.df = 0; s.e = k & ARGS; k = RESULT; k = 0
                elif s.k == 'if' and s.x[0] in ('tail', 'ret'): s.may = 0; s.d = k & ARGS
                else: k |= s.df | s.may
            g.blocks[b] = [st, nx]; nx_ = k & ARGS
            if not hasattr(g, 'tailset'): g.tailset = {}
            g.tailset[b] = nx_
            if nx[0] == 'ret': g.ever |= nx_ & RESULT
            for s in st:
                if s.k == 'if' and s.x[0] == 'ret': g.ever |= s.d & RESULT
    def callin(live, t, setk):
        n = passed(t, funcs, setk)
        need[t] |= live & RESULT
        return (live & ~VOLATILE) | n
    def tailin(t, setk): 
        need[t] |= exitlive(g) & g.retuse
        return passed(t, funcs, setk)
    q = collections.deque(reversed(list(g.blocks))); inq = set(g.blocks)
    if keep: g.after = {}
    while q:
        b = q.popleft(); inq.discard(b); st, nx = g.blocks[b]
        live = 0
        if nx[0] == 'ret': live = exitlive(g)
        elif nx[0] == 'tail': live = tailin(nx[1], g.tailset[b])
        elif nx[0] == 'goto': live = inn[nx[1]]
        else:
            for _, t in nx[1].x: live |= inn[t]
            live |= B(CTR)
        for s in reversed(st):
            if keep: g.after[id(s)] = live
            if s.k == 'call': live = callin(live, s.x, s.e)
            elif s.k == 'if':
                if s.x[0] == 'goto': live |= inn[s.x[1]]
                elif s.x[0] == 'ret': live |= exitlive(g)
                else: live |= tailin(s.x[1], s.d)
                live |= s.use
            else:
                if keep is False and s.k == 'set' and not (s.df & live) and not s.df & PINNED: continue   # a value nobody needs
                live = (live & ~s.df) | s.use
        live &= ~PINNED
        if live != inn[b]:
            inn[b] = live
            for p_ in g.pred[b]:
                if p_ not in inq: q.append(p_); inq.add(p_)
    if keep: g.inn = inn
    return inn[g.a], need
exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'ps3write.py')).read())
if __name__ == '__main__': main()
