# the second half of ps3dec.py: tidies one function and writes it as C
class W: pass
def explicit(g, funcs):
    """calls get their arguments and results written out, unused values go"""
    flow(g, funcs, keep=True)
    for b, (st, nx) in g.blocks.items():
        o = []
        for s in st:
            af = g.after[id(s)]
            if s.k == 'set' and not (s.df & (af | PINNED)): continue
            if s.k == 'call':
                c = S('do', x=s.x); c.e = [(n, ('v', n)) for n in bits(passed(s.x, funcs, s.e) & ~PINNED)]
                c.d = [n for n in bits(af & VOLATILE & ~B(LR))]; c.use = sum(1 << n for n, _ in c.e); c.df = VOLATILE; o.append(c); continue
            if s.k == 'if' and s.x[0] == 'tail': s.d = [(n, ('v', n)) for n in bits(passed(s.x[1], funcs, s.d) & ~PINNED)]; s.use = uses(s.e) | sum(1 << n for n, _ in s.d)
            elif s.k == 'if' and s.x[0] == 'ret': s.use = uses(s.e) | (exitlive(g) & ~PINNED)
            o.append(s)
        g.blocks[b][0] = o
        if nx[0] == 'tail':
            c = S('do', x=nx[1]); c.e = [(n, ('v', n)) for n in bits(passed(nx[1], funcs, g.tailset[b]) & ~PINNED)]
            c.d = [n for n in bits(exitlive(g))]; c.use = sum(1 << n for n, _ in c.e); c.df = VOLATILE; o.append(c); g.blocks[b][1] = ('ret',)
def hasload(s_e): return loads(s_e)
def tidy(g):
    """values used once move to where they are used; constants and copies everywhere"""
    ex = exitlive(g)
    for b, (st, nx) in g.blocks.items():
        lout = {'ret': ex}.get(nx[0])
        if lout is None: lout = g.inn[nx[1]] if nx[0] == 'goto' else B(CTR) | sum_or(g.inn[t] for _, t in nx[1].x)
        i = 0
        while i < len(st):
            s = st[i]
            if s.k != 'set' or s.df & PINNED: i += 1; continue
            d, e = s.d, s.e; ue = uses(e); ld = loads(e); triv = e[0] in ('v', 'c', 'fc'); cm = e[0] == 'cmp'
            where = []; ok = True; live = True; j = i + 1; blocked = False
            if ue >> d & 1 and not triv: pass
            while j < len(st):
                t = st[j]
                n = usecount(t, d)
                if n:
                    if blocked or t.k == 'raw' or (t.k == 'if' and t.x[0] == 'ret' and ex >> d & 1): ok = False; break
                    where.append((j, n))
                if t.k == 'if' and t.x[0] == 'goto' and g.inn[t.x[1]] >> d & 1: ok = False; break
                if (t.df | t.may) >> d & 1: live = False; break
                if (t.df | t.may) & (ue | (1 << d if ue >> d & 1 else 0)): blocked = True
                if ld and (t.k in ('store', 'do', 'raw')): blocked = True
                if t.k == 'do' and ue & PINNED: blocked = blocked
                j += 1
            if ok and live and lout >> d & 1: ok = False
            if ue >> d & 1: ok = ok and True
            tot = sum(n for _, n in where)
            if ok and tot and (tot == 1 and size(e) < 30 or triv or cm and size(e) < 12 and not ld):
                for j, _ in where: put(st[j], d, e)
                del st[i]; i = max(0, i - 1) if False else i; continue
            if ok and not tot: del st[i]; continue
            i += 1
def sum_or(it):
    r = 0
    for x in it: r |= x
    return r
def usecount(t, v):
    if not t.use >> v & 1: return 0
    if t.k == 'store': return count(('x', *t.e), v)
    if t.k == 'do': return sum(count(e, v) for _, e in t.e)
    if t.k == 'if': return count(t.e, v) + (sum(count(e, v) for _, e in t.d) if t.x[0] == 'tail' else 0)
    if t.k == 'set': return count(t.e, v)
    return 1
def put(t, v, e):
    if t.k == 'store': t.e = (low(subst(t.e[0], v, e)), subst(t.e[1], v, e)); t.fix()
    elif t.k == 'do': t.e = [(n, subst(x, v, e)) for n, x in t.e]; t.use = sum_or(uses(x) for _, x in t.e)
    elif t.k == 'if':
        t.e = subst(t.e, v, e); t.use = uses(t.e)
        if t.x[0] == 'tail': t.d = [(n, subst(x, v, e)) for n, x in t.d]; t.use |= sum_or(uses(x) for _, x in t.d)
    else: t.e = subst(t.e, v, e); t.use = uses(t.e)
def const(x):
    if -10 < x < 10: return str(x)
    if x < 0: return f'-{-x:#x}' if -x > 0xFFFF else str(x) if x > -(1 << 63) else '(-0x7fffffffffffffffLL - 1)'
    return f'{x:#x}LL' if x > 0x7FFFFFFF else f'{x:#x}' if x > 255 else str(x)
def fconst(x):
    if x != x or x in (float('inf'), float('-inf')): return f'FBITS({struct.unpack(">I", struct.pack(">f", x))[0]:#x})'
    for n in range(1, 10):
        t = f'{x:.{n}g}'
        if struct.pack('>f', float(t)) == struct.pack('>f', x): break
    return (t if '.' in t or 'e' in t else t + '.0') + 'f'
NOTB = {'lt': '<', 'gt': '>', 'eq': '=='}
def ce(e, top=False):
    k = e[0]
    if k == 'v':
        return {1: 'SP', 2: 'TOC', 13: 'ctx->gpr[13]'}.get(e[1]) or vname(e[1])
    if k == 'c': return const(e[1])
    if k == 'fc': return fconst(e[1])
    if k == 'op':
        o, a, b = e[1:]
        if o == '+' and b[0] == 'c' and b[1] < 0 and b[1] > -(1 << 62): t = f'{ce(a)} - {const(-b[1])}'
        else: t = f'{ce(a)} {o} {ce(b)}'
        return t if top else f'({t})'
    if k == 'un':
        o, a = e[1:]
        if o in '~-': return f'{o}{ce(a)}' if a[0] == 'v' else f'{o}({ce(a, True)})'
        return f'{o.upper()}({ce(a, True)})'
    if k == 'ld': return f'MEM{ {"f": "F", "d": "D"}.get(e[1], e[1]) }({ce(e[2], True)})'
    if k == 'fn':
        if e[1] == 'BIT': return f'((cr >> {e[3][1]}) & 1)'
        return f'{e[1]}({", ".join(ce(a, True) for a in e[2:])})'
    if k == 'cmp':
        t = {'s': 'CMPS', 'u': 'CMPU', 'f': 'CMPF'}[e[1]]
        return f'{t}({ce(e[2], True)}, {ce(e[3], True)})'
    if k == 'bit':
        if e[2][0] == 'cmp' and e[1] != 'so':
            _, kd, a, b = e[2]; w = lambda x: ce(x) if kd == 'f' or x[0] == 'c' or x[0] == 'un' and x[1] == {'s': 's32', 'u': 'u32'}[kd] else f'({ {"s": "s64", "u": "u64"}[kd] }){ce(x)}'
            return f'{w(a)} {NOTB[e[1]]} {w(b)}'
        return f'{e[1].upper()}({ce(e[2], True)})'
    if k == 'not':
        x = e[1]
        if x[0] == 'bit' and x[2][0] == 'cmp' and (x[2][1] != 'f' or x[1] == 'eq') and x[1] != 'so':
            return ce(x).replace({'lt': ' < ', 'gt': ' > ', 'eq': ' == '}[x[1]], {'lt': ' >= ', 'gt': ' <= ', 'eq': ' != '}[x[1]], 1) if ce(x).count({'lt': ' < ', 'gt': ' > ', 'eq': ' == '}[x[1]]) == 1 else f'!({ce(x)})'
        return f'!({ce(x)})'
    if k == 'rel': return f'{ce(e[2])} {e[1]} {ce(e[3])}'
    raise ValueError(k)
def rawtext(t):
    def r(m):
        if m[3]: return m[3]
        n = int(m[2]); return m[0] if m[1] == 'gpr' and 1 << n & PINNED else (f'r{n}' if m[1] == 'gpr' else f'f{n}')
    return ALLREG.sub(r, t)
def ctxreg(n): return f'CRF({n - 64})' if CR(0) <= n <= CR(7) else f'ctx->gpr[{n}]' if n < 32 else f'ctx->fpr[{n - 32}]' if n < 64 else {XER: 'ctx->xer', CTR: 'ctx->ctr', LR: 'ctx->lr', CRW: 'ctx->cr'}[n]
def plist(g): return [n for n in bits(g.livein & ARGS)]
def rtype(g): return 'f' if g.retuse & B(F(1)) and not g.retuse & B(3) else 'u' if exitlive(g) & B(3) else 'f' if exitlive(g) & B(F(1)) else 'v'
def callname(t): return f'FUN_{t:08x}' if isinstance(t, int) else {'ps3_indirect_call': 'CALLPTR', 'lv2_syscall': 'SYSCALL'}.get(t, t)
def docall(s, funcs, ind):
    t = s.x; g = funcs.get(t); ps = plist(g) if g and not g.bad else None; o = []; a = dict(s.e)
    if ps is not None:
        for n, e in s.e:
            if n not in ps: o.append(f'{ind}ALSO({ctxreg(n)}, {ce(e, True)});')
        args = [ce(a[n], True) if n in a else '0' for n in ps]; r = rtype(g); call = f'{callname(t)}({", ".join(["ctx"] + args)})'
    else:
        # a function we don't know from the inside: its arguments go through the machine state
        call = None; ar = []
        for n, e in s.e: ar.append((n, ce(e, True)))
        used_later = 0
        for i, (n, e) in enumerate(ar): o.append(f'{ind}ARG({ctxreg(n)}, {e});' if not CR(0) <= n <= CR(7) else f'{ind}ARGCR({n - 64}, {e});')
        call = 'CALLPTR(ctx)' if t == 'ps3_indirect_call' else 'SYSCALL(ctx)' if t == 'lv2_syscall' else f'ORIGINAL(func_{t:08X})'; r = 'x'
    res = list(s.d)
    main_ = {'u': 3, 'f': F(1)}.get(r)
    if main_ in res: o.append(f'{ind}{vname(main_)} = {call};'); res.remove(main_)
    else: o.append(f'{ind}{call};')
    for n in res: o.append(f'{ind}{vname(n)} = {ctxreg(n)};')
    return o
def write(g, funcs):
    explicit(g, funcs); tidy(g)
    order = [b for b in g.blocks]
    key = lambda b: (1, 0, 0, 0) if False else (0,)
    # depth first, so that a block follows the one that falls into it
    seen = set(); seq = []; stack = [g.a]
    while stack:
        b = stack.pop()
        while b is not None and b not in seen:
            seen.add(b); seq.append(b); st, nx = g.blocks[b]
            stack.extend(s.x[1] for s in st if s.k == 'if' and s.x[0] == 'goto')
            if nx[0] == 'switch': stack.extend(t for _, t in reversed(nx[1].x))
            b = nx[1] if nx[0] == 'goto' else None
    name = {}; tg = collections.Counter()
    for i, b in enumerate(seq):
        st, nx = g.blocks[b]
        for s in st:
            if s.k == 'if' and s.x[0] == 'goto': tg[s.x[1]] += 1
        if nx[0] == 'goto' and (i + 1 >= len(seq) or seq[i + 1] != nx[1]): tg[nx[1]] += 1
        if nx[0] == 'switch':
            for _, t in nx[1].x: tg[t] += 1
    for b in seq:
        if tg[b]: name[b] = f'L{len(name) + 1}'
    rt = rtype(g); ex = exitlive(g); body = []; I = '    '
    def ret(ind):
        o = []
        if ex & B(F(1)) and rt == 'u': o.append(f'{ind}ALSO(ctx->fpr[1], f1);')
        if ex & B(3) and rt == 'f': o.append(f'{ind}ALSO(ctx->gpr[3], r3);')
        o.append(ind + {'u': 'return r3;', 'f': 'return f1;', 'v': 'return;'}[rt]); return o
    for i, b in enumerate(seq):
        st, nx = g.blocks[b]
        if b in name: body.append(f'{name[b]}:;')
        for s in st:
            if s.k == 'set':
                d = 'SP' if s.d == 1 else 'TOC' if s.d == 2 else ctxreg(13) if s.d == 13 else vname(s.d)
                body.append(f'{I}{d} = {ce(s.e, True)};')
            elif s.k == 'store': body.append(f'{I}SET{ {"f": "F", "d": "D"}.get(s.x, s.x) }({ce(s.e[0], True)}, {ce(s.e[1], True)});')
            elif s.k == 'settoc': body.append(f'{I}TOC = {g.toc:#x};')
            elif s.k == 'raw': body.append(I + rawtext(s.x))
            elif s.k == 'do': body += docall(s, funcs, I)
            elif s.k == 'if':
                c = ce(s.e, True)
                if s.x[0] == 'goto': body.append(f'{I}if ({c}) goto {name[s.x[1]]};')
                else:
                    body.append(f'{I}if ({c}) {{')
                    if s.x[0] == 'tail':
                        t = S('do', x=s.x[1]); t.e = s.d; t.d = [n for n in bits(ex)]; body += docall(t, funcs, I * 2)
                    body += ret(I * 2); body.append(I + '}')
        if nx[0] == 'ret': body += ret(I)
        elif nx[0] == 'goto':
            if i + 1 >= len(seq) or seq[i + 1] != nx[1]: body.append(f'{I}goto {name[nx[1]]};')
        elif nx[0] == 'switch':
            body.append(f'{I}switch ((u32){ce(nx[1].e)}) {{')
            for v_, t in nx[1].x: body.append(f'{I}case {v_:#x}: goto {name[t]};')
            body.append(f'{I}default: STOP("switch");'); body.append(I + '}')
    txt = '\n'.join(body); ps = plist(g)
    vs = sorted({m for m in re.findall(r'\b(r\d+|f\d+|c[0-7]|xer|ctr|lr|cr)\b', re.sub(r'ctx->\w+', '', txt))} - {vname(p_) for p_ in ps}, key=lambda x: (x[0], len(x), x))
    dec = []; zero = {vname(n) for n in bits(g.inn[g.a] & ~g.livein)}     # read before written: leftovers
    reg = {vname(n): ctxreg(n) for n in bits(g.inn[g.a] & ~g.livein)}
    nm = lambda x: f'{x} = {reg[x]}' if x in zero else x
    for pre, ty in (('r', 'u64'), ('f', 'double')):
        l = [x for x in vs if re.match(pre + r'\d', x)]
        if l: dec.append(f'{I}{ty} {", ".join(map(nm, l))};')
    l = [x for x in vs if re.match(r'c\d', x)]
    if l: dec.append(f'{I}int {", ".join(map(nm, l))};')
    for x, ty in (('xer', 'u32'), ('ctr', 'u64'), ('lr', 'u64'), ('cr', 'u32')):
        if x in vs: dec.append(f'{I}{ty} {x} = ctx->{x};')
    head = f'{ {"u": "u64", "f": "double", "v": "void"}[rt] } DEF(FUN_{g.a:08x})({", ".join(["ppu_context* ctx"] + [("u64 " if n < 32 else "double ") + vname(n) for n in ps])})'
    return head, '{\n' + '\n'.join(dec + [I + 'MEMORY'] + body) + '\n}\n', ps, rt
def emit(funcs, out, toc, opd):
    os.makedirs(out + '/src', exist_ok=True); good = [g for g in funcs.values() if not g.bad]; heads = []; glue = []; texts = []; tests = []; bad = collections.Counter()
    for g in good:
        h, b, ps, rt = write(g, funcs); heads.append(h + ';')
        cs = ''.join(f'{ctxreg(n)} = {vname(n)}; ' for n in ps); tests.append(h.replace(f'DEF(FUN_{g.a:08x})', f'FUN_{g.a:08x}') + f' {{ {cs}func_{g.a:08X}(ctx); DRAIN_TRAMPOLINE(ctx); ' + {'u': 'return ctx->gpr[3]; ', 'f': 'return ctx->fpr[1]; ', 'v': ''}[rt] + '}'); texts.append((g.a, h, b))
        call = f'DEF(FUN_{g.a:08x})({", ".join(["ctx"] + [ctxreg(n) for n in ps])})'
        glue.append(f'extern "C" void dec_{g.a:08X}(ppu_context* ctx) {{ {"ctx->gpr[3] = " if rt == "u" else "ctx->fpr[1] = " if rt == "f" else ""}{call}; }}')
    for f_ in glob.glob(out + '/src/*.cpp'): os.remove(f_)
    n = 400
    for i in range(0, len(texts), n):
        with open(f'{out}/src/{i // n:03d}.cpp', 'w') as o:
            o.write('// Apache: Air Assault, decompiled by ps3dec. Change it and press Build from source again.\n#include "../game.h"\n')
            for a, h, b in texts[i:i + n]: o.write(f'\n// {a:#010x}\n{h}\n{b}')
    open(out + '/functions.h', 'w').write('\n'.join(heads) + '\n#ifdef DEC_TEST\n' + '\n'.join('static inline ' + t for t in tests) + '\n#endif\n'); open(out + '/glue.cpp', 'w').write('#include "game.h"\n' + '\n'.join(glue) + '\n')
    open(out + '/have.txt', 'w').write('\n'.join(f'{a:08X}' for a, _, _ in texts) + '\n')
    sys.stderr.write(f'{len(texts)} functions written\n')
