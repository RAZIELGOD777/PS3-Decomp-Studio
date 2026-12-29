/* The game's own .exe, made by the PS3 Decomp Studio: finds the game files and starts them in the runtime folder beside it.
   game.ini (UTF-8): title=..., id=... ; gamepath.txt remembers a folder the player picked. */
#ifndef UNICODE
#define UNICODE
#define _UNICODE
#endif
#include <windows.h>
#include <shlobj.h>
#include <stdio.h>
#include <wchar.h>
#define N 4096
static wchar_t here[N], title[256] = L"PS3 game", id[64], boot[N];

static int is_file(const wchar_t *p) { DWORD a = GetFileAttributesW(p); return a != INVALID_FILE_ATTRIBUTES && !(a & FILE_ATTRIBUTE_DIRECTORY); }
static int tell(const wchar_t *s, UINT kind) { return MessageBoxW(NULL, s, title, kind); }

/* the disc folder, PS3_GAME, USRDIR or an installed game */
static int look(const wchar_t *dir) {
    static const wchar_t *t[] = { L"PS3_GAME\\USRDIR\\EBOOT.BIN", L"USRDIR\\EBOOT.BIN", L"EBOOT.BIN" };
    for (int i = 0; i < 3; i++) { _snwprintf(boot, N - 1, L"%ls\\%ls", dir, t[i]); if (is_file(boot)) return 1; }
    return 0;
}
static int read_utf8(const wchar_t *path, wchar_t *out, int n) {
    char b[N * 3]; HANDLE h = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL); DWORD got = 0;
    if (h == INVALID_HANDLE_VALUE) return 0;
    ReadFile(h, b, sizeof b - 1, &got, NULL); CloseHandle(h); b[got] = 0;
    return MultiByteToWideChar(CP_UTF8, 0, b, -1, out, n) > 1;
}
static void save_utf8(const wchar_t *path, const wchar_t *s) {
    char b[N * 3]; int n = WideCharToMultiByte(CP_UTF8, 0, s, -1, b, sizeof b, NULL, NULL); DWORD put;
    HANDLE h = CreateFileW(path, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, 0, NULL);
    if (h == INVALID_HANDLE_VALUE) return;
    if (n > 1) WriteFile(h, b, n - 1, &put, NULL);
    CloseHandle(h);
}
static void setting(const wchar_t *all, const wchar_t *key, wchar_t *out, int n) {
    const wchar_t *p = wcsstr(all, key); int i = 0;
    if (!p) return;
    for (p += wcslen(key); *p && *p != L'\r' && *p != L'\n' && i < n - 1; p++) out[i++] = *p;
    out[i] = 0;
}
static int pick(void) {
    wchar_t msg[512], dir[MAX_PATH], keep[N]; BROWSEINFOW b = { 0 };
    _snwprintf(msg, 511, L"Pick the folder of %ls%ls%ls%ls (the one with PS3_GAME in it)", title, id[0] ? L" [" : L"", id, id[0] ? L"]" : L""); msg[511] = 0;
    for (;;) {
        b.lpszTitle = msg; b.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        PIDLIST_ABSOLUTE got = SHBrowseForFolderW(&b);
        if (!got) return 0;
        int ok = SHGetPathFromIDListW(got, dir); CoTaskMemFree(got);
        if (ok && look(dir)) { _snwprintf(keep, N - 1, L"%ls\\gamepath.txt", here); save_utf8(keep, dir); return 1; }
        if (tell(L"There is no PS3_GAME\\USRDIR\\EBOOT.BIN in that folder. Pick another one?", MB_RETRYCANCEL | MB_ICONWARNING) != IDRETRY) return 0;
    }
}
int WINAPI wWinMain(HINSTANCE inst, HINSTANCE prev, PWSTR args, int show) {
    static wchar_t p[N], text[N], cmd[N * 2]; (void)inst; (void)prev; (void)show;
    GetModuleFileNameW(NULL, here, N); wchar_t *cut = wcsrchr(here, L'\\'); if (cut) *cut = 0;
    CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    _snwprintf(p, N - 1, L"%ls\\game.ini", here); if (read_utf8(p, text, N)) { setting(text, L"title=", title, 256); setting(text, L"id=", id, 64); }
    _snwprintf(p, N - 1, L"%ls\\game", here); int ok = look(p);
    _snwprintf(p, N - 1, L"%ls\\gamepath.txt", here);
    if (!ok && read_utf8(p, text, N)) { text[wcscspn(text, L"\r\n")] = 0; ok = look(text); }
    if (!ok && !pick()) return 1;
    _snwprintf(p, N - 1, L"%ls\\runtime\\rpcs3.exe", here);
    if (!is_file(p)) { tell(L"The runtime folder is missing. Keep it next to this program.", MB_ICONERROR); return 1; }
    _snwprintf(cmd, N * 2 - 1, L"\"%ls\" --no-gui %ls\"%ls\"", p, wcsstr(args, L"--window") ? L"" : L"--fullscreen ", boot);
    STARTUPINFOW si = { sizeof si }; PROCESS_INFORMATION pi; wchar_t dir[N]; _snwprintf(dir, N - 1, L"%ls\\runtime", here);
    if (!CreateProcessW(p, cmd, NULL, NULL, FALSE, 0, NULL, dir, &si, &pi)) { tell(L"The runtime could not start. Install Microsoft's Visual C++ Redistributable (x64) and try again.", MB_ICONERROR); return 1; }
    WaitForSingleObject(pi.hProcess, INFINITE); DWORD code = 0; GetExitCodeProcess(pi.hProcess, &code);
    if (code == 0xC0000135) tell(L"A Windows library is missing. Install Microsoft's Visual C++ Redistributable (x64) and try again.", MB_ICONERROR);
    return (int)code;
}
