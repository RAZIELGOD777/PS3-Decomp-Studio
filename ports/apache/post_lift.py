#!/usr/bin/env python3
"""post_lift.py [ppu_recomp.h] [lifted-code.patch]. After every run of ppu_lifter.py: brings recompiled/ppu_recomp.h in line with the patched runtime.
The block is the "fix 88" part of timboat/demons-souls-recomp's lifted-code.patch (MIT, (c) 2026 timboat)."""
import os, re, sys
R = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')
f = sys.argv[1] if len(sys.argv) > 1 else os.path.join(R, 'recompiled/ppu_recomp.h')
patch = open(sys.argv[2] if len(sys.argv) > 2 else os.path.join(R, 'patches/lifted-code.patch'), errors='replace').read()
hunk = patch[patch.index('@@ -40,6 +40,48 @@'):patch.index('@@ -56,7 +98,7 @@')]
block = '\n'.join(l[1:] for l in hunk.split('\n')[1:] if l.startswith('+')) + '\n'
s = open(f).read()
if 'PPU_RESV_FILTER_WORDS' not in s:
    assert s.count('typedef struct ppu_context {') == 1
    s = s.replace('typedef struct ppu_context {', block + 'typedef struct ppu_context {')
    s, n = re.subn(r'uint64_t(\s+reserve_addr;)', r'PPU_RESV_ADDR_T\1', s)
    assert n == 1, n
    open(f, 'w').write(s)
    print('ppu_recomp.h patched')
