# PS3 Decomp Studio

![PS3 Decomp Studio](assets/art/cover.png)

Turn a PS3 game into readable C, then browse it: hover over a function name to preview it, and click it to jump there.

1. **Add** a game. You can:
   - pick its folder (the one with `PS3_GAME`, or an installed game with `PARAM.SFO` and `USRDIR`);
   - pick it from **RPCS3 games**, which lists every game in RPCS3 and shows which ones still need decrypting;
   - add one file (`EBOOT.elf`, a `.prx`, or a debug `EBOOT.BIN`), or drop it on the window.

   **Encrypted games:** retail PS3 games are encrypted. When you add one, the Studio lets RPCS3 decrypt a copy of
   the game's program; your game folder is only read. If RPCS3 isn't there or can't do it, the Studio shows the steps
   to do it by hand: open RPCS3, choose **Utilities > Decrypt PS3 Binaries**, pick the file it shows you
   (**Copy path** helps), then press **Check again**. The Studio itself never decrypts anything and holds no keys.
   In some games `EBOOT.BIN` is only a small starter (Gran Turismo 6): the Studio then takes the real program beside it.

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

## Other languages: C++ and Rust

On a decompiled game's page, **C ▶ C++** and **C ▶ Rust** write copies of the code:

- `decomp-cpp/`: the same functions as `.cpp` files, with `game.hpp` defining Ghidra's types and helpers and declaring every function, library call and global. Good for reading and editing in an IDE.
- `decomp-rust/`: every function translated mechanically into `unsafe` Rust. C casts become `as`, loops become `loop`/`while`, and C's `goto` (which Rust lacks) is kept as `goto!(LABEL)` with the label marked.

Neither builds into the game: they are Ghidra's guesses, written in another language.

## Play natively (Linux)

**Build native game** packs a game as its own app in `~/Games/PS3 Native/<game>`, with an entry in your app menu:

- The first time, the Studio builds a runtime from [RPCS3](https://rpcs3.net)'s source code, with a small patch (`assets/ps3native.patch`) that adds `--precompile`. This takes about 30 minutes, once. It needs `git`, `cmake`, `ninja`, Qt 6, LLVM 18 or newer and the Vulkan loader.
- You install the PS3 system software once: download `PS3UPDAT.PUP` from [PlayStation's site](https://www.playstation.com/en-us/support/hardware/ps3/system-software/) and pick it in the Studio.
- Building a game compiles all its PowerPC code to x86-64 ahead of time, using RPCS3's LLVM recompiler. **Play** then starts straight into the game, full screen or in a window. Graphics (RSX) and the SPU programs still run through RPCS3.
- Each game keeps its own settings, saves and compiled code in its `data/` folder. The game files stay where they are, and the runtime plays your original `EBOOT.BIN`.

## Export a Windows .exe

**Build from source, Apache: Air Assault** (BLUS30555): makes a **playable .exe from decompiled C**. The C comes from the Studio's own decompiler, `ps3dec` (in `ports/apache`). It starts from ps3recomp's exact translation of the PowerPC code and only makes changes that keep the behaviour: registers become variables, parameters and results are found over the whole program, compares become conditions. What it doesn't understand stays as it was, so the result runs.

- **Open its C** shows the code (`source/src/*.cpp`). Change it and press **Build from source** again.
- About 7,700 of the game's functions come from this C. The rest of the program is still translated code: switching on more functions makes the game stop, for now.
- The C still has names like `r3` and jumps (`goto`). Ifs, loops and better names are the next step.
- State: with it the game goes through its menus and starts the first mission. It was tested by script on one Linux PC, not played through.

**Build from source, other games** (for Apache: **Check Ghidra's C**) compiles Ghidra's C in `decomp/src` with clang, with your changes in it, and lists every function the compiler refuses, with file and line. In the six games tested, 99.6 to 99.9 % of the functions compile. The result is `build-source/game.a`, a library of compiled functions. It isn't a playable game: this C is Ghidra's guess. It was only tested on Linux and needs clang and llvm.

For Demon's Souls and Apache you can also change the translated code: **Open its C++ source** shows the code the recompiled .exe is made of. Change it and press **Recompile again**.

**Export AppImage** (Linux) on a game's page makes one file, `~/Games/PS3 Native/Linux/<game>.AppImage`, that starts the game with a double-click. Inside are RPCS3's official Linux build and the PS3 system software you installed in the Studio.

- **Export AppImage** leaves the game files out: at the first start it asks for your game folder and remembers it.
- **Export AppImage + game files** puts the game in too, so the one file is complete.
- Settings, saves and compiled code go to `~/.local/share/ps3-appimage/<game>`. Options: `--window`, `--game FOLDER`, `--installfw PS3UPDAT.PUP`.
- The first start takes longer, because the game's code and RPCS3's graphics programs are compiled for that PC.
- It runs the original game program in RPCS3; it isn't built from the decompiled C code. It needs an x86-64 PC with Vulkan. For your own use only: don't share AppImages with the system software or a game in them.

**Export .exe** on a game's page makes `~/Games/PS3 Native/Windows/<game>` with the game's own program, `<game>.exe`, with its icon. Copy the whole folder to a Windows PC and start the .exe.

- **Export .exe** leaves the game files out: at the first start the program asks for your game folder and remembers it.
- **Export .exe + game files** copies the game in, so the folder is complete.
- The .exe starts the original game program in [RPCS3](https://rpcs3.net)'s official Windows build (downloaded once, checked against its sha256, kept in `runtime/` with its own settings). It isn't built from the decompiled C code. The first start compiles the game's code for that PC.
- It works in the Linux and the Windows Studio. On Windows, install the PS3 system software once with **Install system software…**, then use **Play** on the same page.
- The PC needs Windows 10 or 11 (64-bit), a graphics card with Vulkan and Microsoft's Visual C++ Redistributable (x64).

## Recompile to .exe

**Recompile to .exe** makes a Windows program from the game's own code, without RPCS3: its PowerPC and SPU code is translated to C with [ps3recomp](https://github.com/sp00nznet/ps3recomp) and compiled.

- It works only for games that have a port with hand-made fixes. For now:
  - **Demon's Souls** (BLUS30443, BLES00932, BCAS20071, BCJS30022), through [timboat/demons-souls-recomp](https://github.com/timboat/demons-souls-recomp) (MIT).
  - **Apache: Air Assault** (BLUS30555, without an update), a port of this Studio (`ports/apache`): the menus and the flying lessons of the first mission run, mostly at the game's own 30 fps. It is young: films are skipped, and no mission has been played through to its end yet.

  Other games need their own port first; use **Export .exe** for them.
- The Studio downloads the port or its tools (a fixed, tested version), runs the installer and shows its progress. The first time takes 5 to 40 minutes and up to 25 GB of space (Apache: about 4 GB).
- Apache's music and speech need the PS3 system software installed in the Studio or in RPCS3 (the game plays them with the console's own MP3 decoder). The PC needs a processor with AVX2 and FMA (2013 or newer) and a DirectX 12 graphics card.
- The compiler needs Microsoft's C runtime and Windows SDK. The Studio asks you to accept [Microsoft's licence](https://go.microsoft.com/fwlink/?LinkId=2086102) first; they are downloaded from Microsoft into the game's folder.
- You need `EBOOT.elf` next to `EBOOT.BIN`, decrypted with RPCS3 as for decompiling.
- The result is in `~/Games/PS3 Native/Recompiled/<game>`: start `<game>.exe`. For another PC copy the whole folder (`deps` and `.venv` can stay behind). On Linux, **Play the .exe** starts it through GE-Proton or umu-launcher.
- Building on Linux needs `python3`, `git`, `clang`, `lld` and `llvm`. On Windows the port brings its own tools; nothing is installed.
- Never share the result: it contains the game's code and files.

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

On **Windows**, unzip the Studio and run `ps3-decomp-studio.exe`. Unpack Ghidra into `C:\` or your Downloads folder, or pick its folder in **Options**. Settings and the name list are kept in `%LOCALAPPDATA%\PS3DS`. The Windows build was only tested under Wine, which covered adding a game and **Export .exe**; the Ghidra step, the Windows game page and recompiling on Windows haven't been tried on a real Windows PC.

Ghidra can't use a project inside a hidden folder (one whose name starts with a dot), so keep the Studio somewhere else.

## Command line

```
ps3-decomp-studio --add <game folder or file>
ps3-decomp-studio --decompile <game folder, file or project folder>
ps3-decomp-studio --export <project folder>      (write the C again)
ps3-decomp-studio --build-game-source <project folder> --accept-microsoft-license  (a playable .exe from decompiled C, Apache)
ps3-decomp-studio --build-source <project folder>          (compile the decompiled C, with a report)
ps3-decomp-studio --export-appimage <project folder>       (one AppImage file for Linux)
ps3-decomp-studio --export-appimage-full <project folder>  (the same with the game files)
ps3-decomp-studio --export-exe <project folder>       (a Windows folder with <game>.exe)
ps3-decomp-studio --export-exe-full <project folder>  (the same with the game files)
ps3-decomp-studio --recompile <project folder> --accept-microsoft-license  (a real .exe, Demon's Souls and Apache: Air Assault)
ps3-decomp-studio --list
```

## Building

```
cargo build --release
```

Put the program next to a `tools/ghidra` folder holding `PS3Symbols.java` and `PS3DecompileAll.java`, which come from `ghidra/`.

The kernel call names in `assets/lv2_syscalls.tsv` come from RPCS3's system call table.

The decompiled code is Ghidra's reconstruction, not the game's original source code. Keep it to yourself: it's still the game maker's copyrighted code.
