#!/usr/bin/env python3
"""Apache: Air Assault (BLUS30555) as a Windows program: translates the game's own code (from the EBOOT.elf that RPCS3
decrypted) with ps3recomp and compiles it. Uses the setup modules of timboat/demons-souls-recomp (MIT) for the
compilers and ps3recomp itself; everything about this game is in this folder.

    run.py --image DISC_FOLDER [--flash RPCS3_DEV_FLASH] [--rpcs3 PROGRAM]

Finished steps are skipped. Events for the Studio: setup/progress.py."""
import argparse, glob, hashlib, os, shutil, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, os.path.join(ROOT, 'setup'))
os.environ.setdefault('DS_PROGRESS', 'jsonl')
import run as kit                                                # noqa: E402
import progress                                                  # noqa: E402
progress.set_root(ROOT)

STEPS = [('venv', 'Setting up Python tools', 1), ('ps3recomp', 'Fetching ps3recomp', 2),
         ('lift', "Translating the game's code to C++", 12), ('compiler', 'Fetching the compiler files', 5),
         ('game', "Copying the game's files", 3), ('build', 'Compiling the program', 40)]
EBOOT_SHA = '51b668752215524b749d65c1f4cc604cb5b86f34763f7af65ce7523f7a16c351'
CHUNKS = 48


def sha(*files):
    h = hashlib.sha256()
    for f in files:
        with open(f, 'rb') as g:
            h.update(g.read())
    return h.hexdigest()


def done(name, key):
    try:
        with open(os.path.join(ROOT, 'port', name)) as f:
            return f.read() == key
    except OSError:
        return False


def mark(name, key):
    os.makedirs(os.path.join(ROOT, 'port'), exist_ok=True)
    with open(os.path.join(ROOT, 'port', name), 'w') as f:
        f.write(key)


def head(f):
    with open(f, 'rb') as g:
        return g.read(4)


def unpack(src, to, rpcs3):
    """RPCS3 decrypts a copy of one of the game's data archives (.sdat); the user's own file is only read."""
    if not rpcs3:
        progress.fail('internal', os.path.basename(src) + ' is encrypted and RPCS3 was not found to unpack it')
    tmp = os.path.join(ROOT, 'port', 'unpack')
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(os.path.join(tmp, 'config'))
    copy = os.path.join(tmp, os.path.basename(src))
    shutil.copyfile(src, copy)
    env = dict(os.environ, XDG_CONFIG_HOME=os.path.join(tmp, 'config'), XDG_CACHE_HOME=os.path.join(tmp, 'config'), QT_QPA_PLATFORM='offscreen')
    if os.name == 'nt':
        env.pop('QT_QPA_PLATFORM')
    own = os.path.join(os.path.dirname(rpcs3), 'portable')      # Windows: settings of its own, gone afterwards
    mine = os.name == 'nt' and not os.path.isdir(own)
    if mine:
        os.makedirs(own)
    try:
        r = subprocess.run([rpcs3, '--headless', '--decrypt', copy], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, timeout=300)
        text = r.stdout.decode('utf-8', 'replace')[-500:]
    except (OSError, subprocess.SubprocessError) as e:
        text = str(e)
    if mine:
        shutil.rmtree(own, ignore_errors=True)
    if not os.path.isfile(copy + '.unedat') or head(copy + '.unedat') != b'VRFS':
        progress.fail('internal', 'RPCS3 could not unpack ' + os.path.basename(src) + ': ' + text)
    if os.path.lexists(to):
        os.remove(to)
    shutil.move(copy + '.unedat', to)
    shutil.rmtree(tmp, ignore_errors=True)


PLAY_BAT = r"""@echo off
rem Starts Apache: Air Assault, recompiled. Its messages go to the logs folder.
rem Settings: ps3recomp's variables can be set before starting; the game's own ones are in apache\settings.cpp.
cd /d "%~dp0"
if not exist logs mkdir logs
build\ApacheRecomp.exe game\PS3_GAME\USRDIR\@ELF@ > logs\last_run_out.txt 2> logs\last_run_err.txt
exit /b %errorlevel%
"""
PLAY_SH = r"""#!/bin/sh
# Starts Apache: Air Assault, recompiled, on Linux: through GE-Proton (PROTON=folder) or umu-launcher.
D=$(cd "$(dirname "$0")/.." && pwd); cd "$D" || exit 1
mkdir -p logs wineprefix
w() { printf 'Z:%s' "$D/$1" | tr / '\\'; }
set -- "$(w build/ApacheRecomp.exe)" "$(w game/PS3_GAME/USRDIR/@ELF@)"
if [ -x "${PROTON:-}/proton" ]; then
  export STEAM_COMPAT_DATA_PATH="$D/wineprefix" STEAM_COMPAT_CLIENT_INSTALL_PATH="${STEAM_COMPAT_CLIENT_INSTALL_PATH:-$HOME/.steam/steam}"
  exec "$PROTON/proton" run "$@" > logs/last_run_out.txt 2> logs/last_run_err.txt
fi
WINEPREFIX="$D/wineprefix" GAMEID=umu-default exec umu-run "$@" > logs/last_run_out.txt 2> logs/last_run_err.txt
"""


def main():
    a = argparse.ArgumentParser()
    a.add_argument('--image', required=True)
    a.add_argument('--flash')
    a.add_argument('--rpcs3')
    a = a.parse_args()
    if not os.environ.get('APACHE_VENV'):
        progress.emit('plan', steps=[dict(id=i, title=t, weight=w) for i, t, w in STEPS])
        kit.step_venv(ROOT)
        py = os.path.join(ROOT, '.venv', 'Scripts' if os.name == 'nt' else 'bin', 'python' + ('.exe' if os.name == 'nt' else ''))
        sys.exit(subprocess.call([py, '-X', 'utf8', '-u', os.path.abspath(__file__), *sys.argv[1:]],
                                 env=dict(os.environ, APACHE_VENV='1', PYTHONUTF8='1')))
    import build
    import patch_sync
    import setup
    REC = os.path.join(ROOT, 'deps', 'ps3recomp')
    PORT = os.path.join(ROOT, 'port')
    LOGS = os.path.join(ROOT, 'logs')
    os.makedirs(LOGS, exist_ok=True)
    usr = os.path.join(a.image, 'PS3_GAME', 'USRDIR')
    names = {n.lower(): n for n in os.listdir(usr)}
    elf = os.path.join(usr, names.get('eboot.elf', 'EBOOT.elf'))
    if not os.path.isfile(elf):
        progress.fail('internal', 'EBOOT.elf is missing next to EBOOT.BIN: decrypt it with RPCS3 first')
    if sha(elf) != EBOOT_SHA:
        progress.fail('eboot_hash', 'this is another version of the game than the one this port was made for (BLUS30555 '
                      'without an update): the translated code would not match')

    # --- ps3recomp at the tested version, the kit's patch, then this game's
    progress.step('ps3recomp', 'start')
    fix = os.path.join(HERE, 'ps3recomp-apache.patch')
    key = sha(fix, os.path.join(ROOT, 'patches', 'ps3recomp-local.patch'))
    if not done('.runtime', key):
        m = os.path.join(REC, '.ds_patched')
        if os.path.isfile(m):
            os.remove(m)
        setup.step_ps3recomp()
        r = subprocess.run(['git', *patch_sync.GIT_EOL, 'apply', '--whitespace=nowarn', fix], cwd=REC, capture_output=True, text=True)
        if r.returncode:
            progress.fail('patch_failed', 'the changes for this game did not apply to ps3recomp: ' + r.stderr[-600:])
        mark('.runtime', key)
    progress.step('ps3recomp', 'done')

    # --- translate the game's PowerPC code and its SPU programs
    progress.step('lift', 'start')
    tools = os.path.join(REC, 'tools')
    no_flash = os.path.join(ROOT, 'no_flash', 'sys', 'external')
    os.makedirs(no_flash, exist_ok=True)
    pics = []
    for n in ('flashMP3.pic', 'flashATRAC.pic'):   # the console's own MP3/ATRAC decoders, from the firmware RPCS3 has installed
        to, src = os.path.join(no_flash, n), os.path.join(a.flash or '', 'sys', 'external', n)
        if not os.path.isfile(to) and a.flash and os.path.isfile(src):
            shutil.copyfile(src, to)
        if os.path.isfile(to):
            pics.append(to)
    if not pics:
        progress.msg("RPCS3's installed firmware was not found: the game will have no music or speech", 'warn')
    own = [os.path.join(HERE, n) for n in ('find_jobs.py', 'post_lift.py', 'fmod_modules.py')]
    key = sha(elf, *own, fix, os.path.join(ROOT, 'tools', 'lift_spurs_jobs.py'), *pics)
    if not done('.lifted', key):
        st = os.path.join(PORT, 'stage')
        shutil.rmtree(st, ignore_errors=True)
        os.makedirs(st)
        shutil.copyfile(elf, os.path.join(st, 'EBOOT.ELF'))

        def go(name, *cmd, watch=None):
            progress.check_cancel()
            setup.run([sys.executable, *cmd], st, os.path.join(LOGS, name + '.log'), code='lift_failed', watch=watch)

        def chunks():
            progress.progress('lift', len(glob.glob(os.path.join(st, 'recompiled', 'ppu_recomp_[0-9]*.cpp'))), CHUNKS + 14, 'chunks')
        T = lambda n: os.path.join(tools, n)
        go('loader', T('ppu_loader.py'), 'EBOOT.ELF', '-o', 'out/')
        go('lifter', T('ppu_lifter.py'), 'EBOOT.ELF', '--functions', 'out/EBOOT.functions.json', '--hle-stubs', 'out/EBOOT.imports.json',
           '--code-end', '0x798a24', '--chunks', str(CHUNKS), '--output', 'recompiled/', '--jobs', str(build.default_jobs()), watch=chunks)
        go('header', own[1], 'recompiled/ppu_recomp.h', os.path.join(ROOT, 'patches', 'lifted-code.patch'))
        go('spu_images', T('extract_spu_images.py'), 'EBOOT.ELF', '--output', 'spu/images')
        go('spu', T('build_spu_workloads.py'), '--images', 'spu/images', '--lifted', 'spu', '--out', 'spu/spu_workloads.c', '--constructor')
        os.makedirs(os.path.join(st, 'jobs'))
        go('find_jobs', own[0], 'EBOOT.ELF', 'jobs')
        go('spu_jobs', os.path.join(ROOT, 'tools', 'lift_spurs_jobs.py'), REC, 'jobs', 'spu')
        go('fmod', own[2], 'spu', tools, *pics)
        patch_sync.merge_tree(os.path.join(st, 'recompiled'), os.path.join(PORT, 'recompiled'))
        patch_sync.merge_tree(os.path.join(st, 'spu'), os.path.join(PORT, 'spu'))
        shutil.rmtree(st, ignore_errors=True)
        mark('.lifted', key)
    progress.step('lift', 'done')

    progress.step('compiler', 'start')
    if build.ensure_compiler() is None:
        progress.fail('compiler', 'clang-cl, lld-link, CMake or the Microsoft files are missing (see the log)')
    progress.step('compiler', 'done')

    # --- the game's files: hard links where the disc's copy is on the same drive, else copies
    progress.step('game', 'start')
    files = [os.path.join(d, f) for d, _, fs in os.walk(a.image) for f in fs]
    packed = []
    for i, f in enumerate(files):
        to = os.path.join(ROOT, 'game', os.path.relpath(f, a.image))
        if f.lower().endswith('.sdat') and head(f) == b'NPD\0':
            packed.append((f, to))                         # still encrypted: RPCS3 unpacks a copy, below
        elif not (os.path.isfile(to) and os.path.getsize(to) == os.path.getsize(f)):
            os.makedirs(os.path.dirname(to), exist_ok=True)
            if os.path.lexists(to):
                os.remove(to)
            try:
                os.link(f, to)
            except OSError:
                try:
                    shutil.copyfile(f, to)
                except OSError as e:
                    progress.fail_from(e)
        progress.progress('game', i + 1, len(files), 'files')
        progress.check_cancel()
    for f, to in packed:
        if os.path.isfile(to) and head(to) not in (b'NPD\0', b''):
            continue
        os.makedirs(os.path.dirname(to), exist_ok=True)
        unpack(f, to, a.rpcs3)
    for d in ('hdd0', 'hdd1', 'gamedata'):
        os.makedirs(os.path.join(ROOT, d), exist_ok=True)
    progress.step('game', 'done')

    # --- compile
    progress.step('build', 'start')
    llvm = build.find_llvm_cross()
    if build.xwin_sdk() is None or not llvm:
        progress.fail('compiler', "the Microsoft files or LLVM's clang-cl are missing")
    inc, lib, msc = build.xwin_paths(build.XWIN_DIR)
    env = dict(os.environ, INCLUDE=';'.join(inc), LIB=';'.join(lib))
    env.pop('EXTERNAL_INCLUDE', None)
    f, b = build.fwd, os.path.join(ROOT, 'build')
    ninja = build.pip_tool('ninja')
    cfg = [build.pip_tool('cmake'), '-S', f(HERE), '-B', f(b), '-G', 'Ninja', '-DCMAKE_MAKE_PROGRAM=' + f(ninja),
           '-DCMAKE_TOOLCHAIN_FILE=' + f(os.path.join(ROOT, 'setup', 'clang-cl-xwin.cmake')), '-DDS_LLVM_BIN=' + f(llvm[1]),
           '-DDS_MSVC_COMPAT=' + msc, '-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded', '-DCMAKE_BUILD_TYPE=Fast',
           '-DPython3_EXECUTABLE=' + f(sys.executable), '-DPS3RECOMP_DIR=' + f(REC),
           '-DRECOMP_DIR=' + f(os.path.join(PORT, 'recompiled')), '-DSPU_DIR=' + f(os.path.join(PORT, 'spu'))]
    progress.check_cancel()
    if build.run_quiet(cfg, env=env, what='configuring'):
        progress.fail('build_failed', 'CMake could not set up the build (see the log)')
    if build.run_quiet([ninja, '-C', b, '-j', str(build.default_jobs()), 'ApacheRecomp'], env=env):
        progress.fail('build_failed', 'compiling failed (see the log)')
    progress.check_written(os.path.join(b, 'ApacheRecomp.exe'), 'ApacheRecomp.exe')
    os.makedirs(os.path.join(ROOT, 'linux'), exist_ok=True)
    for name, text, eol in (('PLAY.bat', PLAY_BAT, '\r\n'), ('linux/play.sh', PLAY_SH, '\n')):
        with open(os.path.join(ROOT, name), 'w', newline=eol) as f:
            f.write(text.replace('@ELF@', os.path.basename(elf)))
    progress.step('build', 'done')


if __name__ == '__main__':
    main()
