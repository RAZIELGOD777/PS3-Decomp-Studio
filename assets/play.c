/* <game>.exe of a recompiled game, made by the PS3 Decomp Studio: starts PLAY.bat beside it (the port's settings) without a console window. */
#ifndef UNICODE
#define UNICODE
#define _UNICODE
#endif
#include <windows.h>
#include <stdio.h>
#include <wchar.h>
#define N 4096
int WINAPI wWinMain(HINSTANCE inst, HINSTANCE prev, PWSTR args, int show) {
    static wchar_t here[N], bat[N], cmd[N * 2], title[N]; (void)inst; (void)prev; (void)args; (void)show;
    GetModuleFileNameW(NULL, here, N);
    wchar_t *cut = wcsrchr(here, L'\\'); _snwprintf(title, N - 1, L"%ls", cut ? cut + 1 : here); if (cut) *cut = 0;
    _snwprintf(bat, N - 1, L"%ls\\PLAY.bat", here);
    if (GetFileAttributesW(bat) == INVALID_FILE_ATTRIBUTES) {
        MessageBoxW(NULL, L"PLAY.bat is missing. Keep this program in the recompiled game's folder.", title, MB_ICONERROR); return 1;
    }
    SetEnvironmentVariableW(L"DES_LAUNCHER", L"1"); /* the batch file never waits for a key */
    STARTUPINFOW si = { .cb = sizeof si }; PROCESS_INFORMATION pi; DWORD code = 1;
    _snwprintf(cmd, N * 2 - 1, L"cmd.exe /d /c \"\"%ls\"\"", bat);
    if (!CreateProcessW(NULL, cmd, NULL, NULL, FALSE, CREATE_NO_WINDOW, NULL, here, &si, &pi)) {
        MessageBoxW(NULL, L"The game could not be started.", title, MB_ICONERROR); return 1;
    }
    WaitForSingleObject(pi.hProcess, INFINITE); GetExitCodeProcess(pi.hProcess, &code);
    if (code) {
        _snwprintf(cmd, N * 2 - 1, L"The game stopped with an error (code %lu). Its messages are in the logs folder.", code);
        MessageBoxW(NULL, cmd, title, MB_ICONWARNING);
    }
    return (int)code;
}
