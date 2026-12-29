/* Apache: Air Assault (BLUS30555): the runtime settings this game needs, and where its folders are.
 * They are set before anything reads them; a variable that is already set from outside wins.
 * Folders, next to the build folder: game (the disc), hdd0, hdd1, gamedata (saves), no_flash (firmware's MP3 decoder). */
#include <stdlib.h>
#include <string>
#include <windows.h>

static void def(const char* name, const std::string& value)
{
    if (!getenv(name)) _putenv_s(name, value.c_str());
}

static int settings()
{
    char exe[MAX_PATH * 4] = "";
    GetModuleFileNameA(NULL, exe, sizeof exe - 1);
    std::string top = exe;                                       /* <top>\build\ApacheRecomp.exe */
    for (int i = 0; i < 2; i++) top = top.substr(0, top.find_last_of("\\/"));
    def("PS3_VFS_ROOT", top + "\\game");
    def("PS3_HDD0_ROOT", top + "\\hdd0");
    def("PS3_HDD1_ROOT", top + "\\hdd1");
    def("PS3_DEV_FLASH", top + "\\no_flash");
    def("PS3_GAMEDATA_ROOT", top + "\\gamedata");
    def("PS3_TITLE", "Apache: Air Assault");
    def("PS3_LANG", "1");                    /* English */
    def("PS3_LANGUAGE", "1");
    def("PS3_NP_STRICT_OFFLINE", "1");
    def("PS3_NO_SAIL", "1");                 /* films are skipped */
    def("RSX_LIVE_DRAW", "1");
    def("SPU_INTERP_UNLIFTED", "1");
    def("SPU_DMA_REPEAT_SECS", "100000");    /* the engine's GPU helper polls the same address for ever */
    def("GCM_RING_LIMIT", "1");              /* the engine fills holes in the command ring from SPU jobs: see cellGcmSys.c */
    def("GCM_NO_TITLE_RECYCLE", "1");
    def("GCM_PARK_GRACE_MS", "20000");
    def("JOBGUARD_RESCUE", "100");           /* a precaution: a sleeping job chain looks for work every 0.1 s, see cellSpurs.c */
    def("LD_RT_SYNC_MAIN", "1");             /* it reads its baked light map back strip by strip: see rsx_live_draw.c */
    return 0;
}
static const int s_settings = settings();
