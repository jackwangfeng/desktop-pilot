// Test fixture only. One DLL caller and a separate synthetic top-level window.
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static LRESULT CALLBACK panel(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == WM_PAINT || msg == WM_PRINTCLIENT) {
        PAINTSTRUCT ps;
        HDC dc = msg == WM_PAINT ? BeginPaint(w, &ps) : (HDC)wp;
        RECT area;
        GetClientRect(w, &area);
        HBRUSH paint = CreateSolidBrush(RGB(30, 168, 140));
        FillRect(dc, &area, paint);
        DeleteObject(paint);
        if (msg == WM_PAINT) EndPaint(w, &ps);
        return 0;
    }
    if (msg == WM_DESTROY) PostQuitMessage(0);
    return DefWindowProcA(w,msg,wp,lp);
}

static int draw(void) {
    WNDCLASSA wc = {0};
    wc.lpszClassName = "PilotWindowTest";
    wc.lpfnWndProc = panel;
    wc.hInstance = GetModuleHandleA(NULL);
    if (!RegisterClassA(&wc)) return 2;
    HWND w = CreateWindowA(wc.lpszClassName, "PilotTarget", WS_OVERLAPPEDWINDOW | WS_VISIBLE,
        90, 70, 540, 320, NULL, NULL, wc.hInstance, NULL);
    if (!w) return 3;
    CreateWindowA("BUTTON", "Test button", WS_CHILD | WS_VISIBLE,
        30, 32, 130, 32, w, NULL, wc.hInstance, NULL);
    UpdateWindow(w);
    MSG m;
    while (GetMessageA(&m,NULL,0,0)>0) {
        TranslateMessage(&m);
        DispatchMessageA(&m);
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1],"draw")) return draw();
    HMODULE dll = LoadLibraryA("pilot_windows.dll");
    if (!dll) return 4;
    char *(*list)(void) = (void *)GetProcAddress(dll,"host_list");
    char *(*start)(unsigned,unsigned,unsigned) = (void *)GetProcAddress(dll,"host_start");
    char *(*monitors)(void) = (void *)GetProcAddress(dll,"host_monitors");
    char *(*share)(unsigned long long,unsigned) = (void *)GetProcAddress(dll,"host_start_monitor");
    void (*stop)(void) = (void *)GetProcAddress(dll,"host_stop");
    void (*release)(char *) = (void *)GetProcAddress(dll,"host_free");
    if (!list || !start || !stop || !release || !monitors || !share) return 5;

    STARTUPINFOA si = {0};
    PROCESS_INFORMATION pi = {0};
    si.cb = sizeof(si);
    char command[] = "probe.exe draw";
    if (!CreateProcessA(NULL,command,NULL,NULL,FALSE,0,NULL,NULL,&si,&pi)) return 6;
    WaitForInputIdle(pi.hProcess,5000);
    char line[64];
    while (fgets(line,sizeof(line),stdin)) {
        char *json = NULL;
        if (line[0]=='L') json = list();
        else if (line[0]=='S') json = start(strtoul(line+1,NULL,10),0,0);
        else if (line[0]=='D') json = start(strtoul(line+1,NULL,10),1,0);
        else if (line[0]=='M') json = monitors();
        else if (line[0]=='V') json = share(strtoull(line+1,NULL,10),0);
        else if (line[0]=='P') json = start(0,2,0);
        else if (line[0]=='X') stop();
        else break;
        puts(json ? json : "{\"ok\":true}");
        fflush(stdout);
        if (json) release(json);
    }
    stop();
    TerminateProcess(pi.hProcess,0);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    FreeLibrary(dll);
    return 0;
}
