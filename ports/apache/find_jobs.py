#!/usr/bin/env python3
"""Finds every SPURS job program inside the game's own EBOOT and writes them as spujob_<FP>_<size>.bin, the form
lift_spurs_jobs.py takes. Start: the job runtime's fixed first instructions. Size: the program's end is the last
non-zero 16 bytes before the next object; checked against programs captured in a real run."""
import re, struct, sys, os, glob
elf, out = sys.argv[1:3]
d = open(elf, 'rb').read()
def fp(b):
    h = 1469598103934665603
    for x in b: h = ((h ^ x) * 1099511628211) & (2**64-1)
    return h
starts = sorted(m.start()-16 for m in re.finditer(rb'\x44\x01\x28\x50\x32\x00\x00\x80\x44\x01\x28\x50\x32', d) if (m.start()-16) % 128 == 0)
known = {0x8a7800: 3472}     # its real size, as the game starts it (BLUS30555); the tables give a rounded one
for f in glob.glob(out + '/spujob_*.bin'):
    b = open(f, 'rb').read(); known[d.find(b)] = len(b)
print('known', {hex(k): v for k, v in known.items()})
words = {}
for o in range(0, len(d)-3, 4): words.setdefault(struct.unpack_from('>I', d, o)[0], []).append(o)
made = 0
shoff = struct.unpack_from('>Q', d, 40)[0]; shn = struct.unpack_from('>H', d, 60)[0]
sec = {}
for k in range(shn):
    h = struct.unpack_from('>IIQQQQIIQQ', d, shoff + 64*k); sec[h[4]] = h[5]        # file offset -> size
for i, s in enumerate(starts):
    gap = sec.get(s, (starts[i+1] - s) if i + 1 < len(starts) else 0x880)
    size = 0
    for r in words.get(s + 0x10000, []):
        for v in struct.unpack_from('>4I', d, r + 4):          # the size follows the pointer in the game's own tables
            v = (v + 15) & ~15
            if 16 <= v <= 0x8000 and 0 <= gap - v < 128 and not size: size = v
    if not size:
        size = gap
        while size > 16 and not any(d[s+size-16:s+size]): size -= 16
        print(hex(s), 'size guessed', size)
    if s in known and known[s] != size: print(hex(s), 'captured size', known[s], 'used'); size = known[s]
    b = d[s:s+size]; made += 1
    print(hex(s + 0x10000), size, 'gap', gap)
    open(f'{out}/spujob_{fp(b):016X}_{size}.bin', 'wb').write(b)
print(made, 'job programs')
