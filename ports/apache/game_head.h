// Written by ps3dec. The PS3's operations, exactly, for the decompiled code.
#pragma once
typedef uint64_t u64; typedef int64_t s64; typedef uint32_t u32; typedef int32_t s32;
#define SP  ctx->gpr[1]
#define TOC ctx->gpr[2]
#define MEMORY PPU_MM_SNAP
// numbers cut to 32, 16 or 8 bits, with or without sign
static inline u64 U32(u64 x) { return (u32)x; }   static inline u64 U16(u64 x) { return (uint16_t)x; } static inline u64 U8(u64 x) { return (uint8_t)x; }
static inline s64 S32(u64 x) { return (s32)x; }   static inline s64 S16(u64 x) { return (int16_t)x; }  static inline s64 S8(u64 x) { return (int8_t)x; }
static inline u64 shl32(u64 x, int n) { return ppc_rlw64(x, n, 0, 31 - n, 0, 0); }
static inline u64 shr32(u64 x, int n) { return (u32)x >> n; }
static inline u64 rlwinm(u64 x, int s, int b, int e) { return ppc_rlw64(x, s, b, e, 0, 0); }
#define rldicl(x, s, b) ppc_rldicl(x, s, b)
#define rldicr(x, s, b) ppc_rldicr(x, s, b)
#define rldic(x, s, b)  ppc_rldic(x, s, b)
// the game's memory
#define MEM8(a)  vm_read8(a)
#define MEM16(a) vm_read16(a)
#define MEM32(a) vm_read32(a)
#define MEM64(a) vm_read64(a)
#define SET8(a, v)  vm_write8(a, v)
#define SET16(a, v) vm_write16(a, v)
#define SET32(a, v) vm_write32(a, v)
#define SET64(a, v) vm_write64(a, v)
static inline double BITSF(u32 x) { float f; memcpy(&f, &x, 4); return f; }
static inline double BITSD(u64 x) { double f; memcpy(&f, &x, 8); return f; }
static inline u32 FTOB(double x) { float f = (float)x; u32 v; memcpy(&v, &f, 4); return v; }
static inline u64 DTOB(double x) { u64 v; memcpy(&v, &x, 8); return v; }
#define FBITS(x) BITSF(x)
#define MEMF(a) BITSF(vm_read32(a))
#define MEMD(a) BITSD(vm_read64(a))
#define SETF(a, v) vm_write32(a, FTOB(v))
#define SETD(a, v) vm_write64(a, DTOB(v))
// comparing: 8 = less, 4 = greater, 2 = equal, 1 = not a number
static inline int CMPS(s64 a, s64 b) { return a < b ? 8 : a > b ? 4 : 2; }
static inline int CMPU(u64 a, u64 b) { return a < b ? 8 : a > b ? 4 : 2; }
static inline int CMPF(double a, double b) { return a != a || b != b ? 1 : a < b ? 8 : a > b ? 4 : 2; }
#define LT(c) (((c) >> 3) & 1)
#define GT(c) (((c) >> 2) & 1)
#define EQ(c) (((c) >> 1) & 1)
#define SO(c) ((c) & 1)
// floating point as on the PS3
#define fadd(a, b) ppu_fadd(a, b)
#define fsub(a, b) ppu_fsub(a, b)
#define fmul(a, b) ppu_fmul(a, b)
#define fdiv(a, b) ppu_fdiv(a, b)
#define fadds(a, b) ppu_fp_single(ppu_fadd(a, b))
#define fsubs(a, b) ppu_fp_single(ppu_fsub(a, b))
#define fmuls(a, b) ppu_fp_single(ppu_fmul(a, b))
#define fdivs(a, b) ppu_fp_single(ppu_fdiv(a, b))
#define fmadd(a, b, c)  ppu_fmadd_core(a, b, c, 0, 0)
#define fmsub(a, b, c)  ppu_fmadd_core(a, b, c, 1, 0)
#define fnmadd(a, b, c) ppu_fmadd_core(a, b, c, 0, 1)
#define fnmsub(a, b, c) ppu_fmadd_core(a, b, c, 1, 1)
#define fmadds(a, b, c)  ppu_fp_single(fmadd(a, b, c))
#define fmsubs(a, b, c)  ppu_fp_single(fmsub(a, b, c))
#define fnmadds(a, b, c) ppu_fp_single(fnmadd(a, b, c))
#define fnmsubs(a, b, c) ppu_fp_single(fnmsub(a, b, c))
static inline double fsel(double a, double b, double c) { return a >= 0.0 ? b : c; }
// calls that go through the machine state: pointers, the system, functions that are still the translated original
#define ARG(r, v)  r = (v)
#define CRF(n) ((ctx->cr >> (28 - 4 * (n))) & 15)
#define ARGCR(n, v) ctx->cr = (ctx->cr & ~(15u << (28 - 4 * (n)))) | ((u32)(v) << (28 - 4 * (n)))
#define ALSO(r, v) r = (v)
#define ORIGINAL(f) ({ f(ctx); DRAIN_TRAMPOLINE(ctx); ctx->gpr[3]; })
static inline u64 CALLPTR(ppu_context* ctx) { ps3_indirect_call(ctx); DRAIN_TRAMPOLINE(ctx); return ctx->gpr[3]; }
static inline u64 SYSCALL(ppu_context* ctx) { lv2_syscall(ctx); return ctx->gpr[3]; }
#define VECTORS(f, a, b, c) do { ctx->gpr[0] = a; ctx->gpr[11] = b; ctx->gpr[12] = c; f(ctx); DRAIN_TRAMPOLINE(ctx); } while (0)
#define STOP(why) __builtin_trap()
// a call between decompiled functions goes through the machine state too (DEC_TEST): some functions hand a result on
// that way, and every function can be switched to the translated original (see join.py)
#ifdef DEC_TEST
#define DEF(f) f##_c
#else
#define DEF(f) f
#endif
#include "functions.h"
