#!/usr/bin/env python3
"""puts the decompiled functions into the game: every function gets a switch between our C and the translated original.
FROM_SOURCE=none|A-B, FROM_SOURCE_ONLY=file with numbers, FROM_SOURCE_LOG=file for what ran"""
import glob, os, re, sys
REC, OUT, W = sys.argv[1:4] if len(sys.argv) > 3 else ('../recompiled', 'out', 'w')
def put(f, s):
    if not os.path.exists(f) or open(f, errors='surrogateescape').read() != s: open(f, 'w', errors='surrogateescape').write(s)
have = open(OUT + '/have.txt').read().split(); hs = set(have); allf = []
os.makedirs(W + '/recompiled', exist_ok=True)
for f in sorted(glob.glob(REC + '/*')):
    t = open(f, errors='surrogateescape').read()
    if re.search(r'ppu_recomp_\d+\.cpp$', f):
        allf += re.findall(r'(?m)^void func_([0-9A-F]{8})\(ppu_context\* ctx\) \{', t)
        t = re.sub(r'(?m)^void func_([0-9A-F]{8})\(ppu_context\* ctx\) \{', r'void lifted_\1(ppu_context* ctx) {', t)
    put(W + '/recompiled/' + os.path.basename(f), t)
put(W + '/switch.cpp', '''#include <windows.h>
#include "ppu_recomp.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define N ''' + str(len(have)) + '''
extern "C" { unsigned char dec_on[N]; unsigned dec_ran[N];
''' + ''.join(f'void dec_{a}(ppu_context*);\n' for a in have) + '}\n' + ''.join(f'void lifted_{a}(ppu_context*);\n' for a in allf) + '''
static const char* const names[N] = {''' + ','.join(f'"{a}"' for a in have) + '''};
struct Trail { int n, f[256]; unsigned at; int past[32]; };
static thread_local Trail trail;
static LONG CALLBACK crashed(EXCEPTION_POINTERS* e) {
    static LONG once; const DWORD c = e->ExceptionRecord->ExceptionCode; if ((c != 0xC0000005 && c != 0xC000001D) || InterlockedExchange(&once, 1)) return EXCEPTION_CONTINUE_SEARCH;
    Trail& t = trail; fprintf(stderr, "[from-source] crash inside:");
    for (int k = t.n - 1; k >= 0 && k >= t.n - 12; k--) if (k < 256) fprintf(stderr, " <- %s", names[t.f[k]]);
    fprintf(stderr, "\\n[from-source] entered last:"); for (int k = 1; k <= 16 && t.at >= (unsigned)k; k++) fprintf(stderr, " %s", names[t.past[(t.at - k) & 31]]);
    fprintf(stderr, "\\n"); return EXCEPTION_CONTINUE_SEARCH;
}
static void report() {
    const char* f = getenv("FROM_SOURCE_LOG"); FILE* o = f ? fopen(f, "w") : 0; if (!o) return;
    int ran = 0, on = 0; for (int i = 0; i < N; i++) { on += dec_on[i]; ran += dec_ran[i] && dec_on[i]; }
    fprintf(o, "%d of %d decompiled functions switched on, %d of them have run\\n", on, N, ran);
    for (int i = 0; i < N; i++) if (dec_ran[i]) fprintf(o, "%d %s %u\\n", i, names[i], dec_ran[i]);
    fclose(o);
}
static DWORD WINAPI reporter(void*) { for (;;) { Sleep(4000); report(); } }
static struct Init { Init() {
    const char* e = getenv("FROM_SOURCE"); int a = 0, b = N;
    if (e && !strcmp(e, "none")) b = 0; else if (e && strchr(e, '-')) { a = atoi(e); b = atoi(strchr(e, '-') + 1); }
    for (int i = a; i < b && i < N; i++) dec_on[i] = 1;
    if (const char* only = getenv("FROM_SOURCE_ONLY")) if (FILE* o = fopen(only, "r")) { int i; memset(dec_on, 0, sizeof dec_on); while (fscanf(o, "%d", &i) == 1) if (i >= 0 && i < N) dec_on[i] = 1; fclose(o); }
    AddVectoredExceptionHandler(1, crashed);
    int on = 0; for (int i = 0; i < N; i++) on += dec_on[i];
    fprintf(stderr, "[from-source] %d of %d functions come from the decompiled C\\n", on, N);
    if (getenv("FROM_SOURCE_LOG")) CloseHandle(CreateThread(0, 0, reporter, 0, 0, 0));
} } init;
static inline void go(int i, ppu_context* c, void (*d)(ppu_context*), void (*l)(ppu_context*)) {
    dec_ran[i]++; if (!dec_on[i]) { l(c); return; }
    Trail& t = trail; const int k = t.n++; if (k < 256) t.f[k] = i; t.past[t.at++ & 31] = i;
    const uint64_t sp = c->gpr[1]; d(c); t.n = k;
    if (c->gpr[1] != sp) { static int told; if (told++ < 20) fprintf(stderr, "[from-source] %s changed the stack pointer: %llX -> %llX\\n", names[i], (unsigned long long)sp, (unsigned long long)c->gpr[1]); }
}
''' + ''.join(f'void func_{a}(ppu_context* c) {{ go({i}, c, dec_{a}, lifted_{a}); }}\n' for i, a in enumerate(have)) + ''.join(f'void func_{a}(ppu_context* c) {{ lifted_{a}(c); }}\n' for a in allf if a not in hs))
print(len(have), 'of', len(allf), 'functions from our C')
