# PS3 Decomp Studio

Turn a PS3 game into readable C, then browse it: hover over a function name to preview it, and click it to jump there.

1. **Add** a game. You can:
   - pick its folder (the one with `PS3_GAME`, or an installed game with `PARAM.SFO` and `USRDIR`);
   - pick it from **RPCS3 games**, which lists every game in RPCS3 and shows which ones still need decrypting;
   - add one file (`EBOOT.elf`, a `.prx`, or a debug `EBOOT.BIN`), or drop it on the window.

   **Encrypted games:** retail PS3 games are encrypted. When you add one, the Studio shows the steps:
   open RPCS3, choose **Utilities > Decrypt PS3 Binaries**, and pick the file it shows you (**Copy path** helps).
   RPCS3 writes `EBOOT.elf` next to `EBOOT.BIN`. Then press **Check again**. The Studio never decrypts anything itself.

2. When you add a game, the Studio reads its Cell PPU executable:
   - its **function table** (`.opd`), which lists every function, so nothing has to be guessed;
   - the **TOC** each function uses (r2). Big games have several TOCs, and the Studio tells Ghidra the right one for each stretch of code, so globals read through r2 show up as real addresses;
   - its **import stubs**, so every PRX library call gets its real name from the open PS3 name list (`ps3.xml`), downloaded once into `~/.cache/ps3`;
   - its **LV2 kernel calls** (`sc`), named from RPCS3's system call table;
   - section names (`.text`, `.rodata`, `.data`, `.opd`, `.toc`, `.sceStub.text`…), which decrypted files lack.

3. **Decompile** runs [Ghidra](https://ghidra-sre.org) headless with `PowerPC:BE:64:64-32addr` (64-bit PowerPC with 32-bit pointers, as on the PS3). Ghidra analyses the code, then decompiles every function to C on all your CPU cores.

4. **Browse:**
   - The **Code** tab has a searchable function list and the C code with colours. Each function shows the functions it calls and the functions that call it. Hover over any name to preview it, and click it to open it. Callbacks show as `&PTR_FUN_...`, which you can click too.
   - The **System calls** tab groups the game's library calls (`cellGcmSys`, `sys_fs`, `cellSpurs`…) and its direct kernel calls (`LV2 kernel`). Pick one to see every function that uses it.

The results stay in `Projects/<game>/decomp`:

- `src/*.c`: the C code
- `functions.tsv`: the index
- `calls.tsv`: who calls what
- `syscalls.tsv`: which functions make which kernel calls
- `game.h`: every function signature

## When a game doesn't work: Options

The **Options** button at the top right opens these settings. They're saved in `~/.cache/ps3/settings.json`.

- **Tools:** the Ghidra and Java folders, if the Studio doesn't find them by itself.
- **Speed and memory:** how much memory Ghidra may use, and how many CPU cores.
- **Analysis mode:**
  - **Fast** skips Ghidra's slowest steps. Use it when Ghidra stalls.
  - **Normal** is right for most games.
  - **Thorough** hunts for code nothing points at.
- **Time limit per function**, and whether library calls are treated as direct calls.
- **Repairs:** download the library names again, or reset to defaults.

On a game's page, **Write the C again** keeps Ghidra's finished analysis and only redoes the C. That's a quick retry after raising the time limit.

## What you need

- Your own PS3 games, and [RPCS3](https://rpcs3.net) to decrypt them.
- **Ghidra 11.2 or newer**. Unpack it into `~/.local/opt`, or set `GHIDRA_HOME`.
- A **JDK 21 or newer**. Set `JAVA_HOME`, or unpack it into `~/.local/opt`.
- `curl`, used once to download the name list.

On **Windows**, unzip the Studio and run `ps3-decomp-studio.exe`. Unpack Ghidra into `C:\` or your Downloads folder, or pick its folder in **Options**. Settings and the name list are kept in `%LOCALAPPDATA%\PS3DS`. The Windows build was only tested under Wine, which covered adding a game but not the Ghidra step.

Ghidra can't use a project inside a hidden folder (one whose name starts with a dot), so keep the Studio somewhere else.

## Command line

```
ps3-decomp-studio --add <game folder or file>
ps3-decomp-studio --decompile <game folder, file or project folder>
ps3-decomp-studio --export <project folder>      (write the C again)
ps3-decomp-studio --list
```

## Building

```
cargo build --release
```

Put the program next to a `tools/ghidra` folder holding `PS3Symbols.java` and `PS3DecompileAll.java`, which come from `ghidra/`.

The kernel call names in `assets/lv2_syscalls.tsv` come from RPCS3's system call table.

The decompiled code is Ghidra's reconstruction, not the game's original source code. Keep it to yourself: it's still the game maker's copyrighted code.
