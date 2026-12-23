// Synthetic test only. Primary output requires an explicit --primary.
#define UNICODE
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static RECT target;
static int primary;
static void pace(HANDLE timer, LONGLONG deadline, LONGLONG freq)
{
    LARGE_INTEGER now, wait;
    for (;;)
    {
        QueryPerformanceCounter(&now);
        LONGLONG remaining = deadline - now.QuadPart;
        if (remaining <= 0)
            return;
        if (timer && remaining > freq / 2500)
        {
            wait.QuadPart = -(remaining * 10000000 / freq - 1800);
            if (SetWaitableTimer(timer, &wait, 0, NULL, NULL, FALSE))
            {
                WaitForSingleObject(timer, 100);
                continue;
            }
        }
        YieldProcessor();
    }
}
static BOOL CALLBACK locate(HMONITOR m, HDC dc, LPRECT r, LPARAM arg)
{
    (void)dc;
    (void)arg;
    MONITORINFO info = {0};
    info.cbSize = sizeof(info);
    if (GetMonitorInfoW(m, &info) &&
        (primary ? !!(info.dwFlags & MONITORINFOF_PRIMARY)
                 : !(info.dwFlags & MONITORINFOF_PRIMARY) && r->right - r->left == 2560 &&
                       r->bottom - r->top == 1440))
        target = *r;
    return TRUE;
}
int main(int argc, char **argv)
{
    int rate = argc > 1 ? atoi(argv[1]) : 60;
    if (rate != 60 && rate != 90 && rate != 120)
        return 4;
    primary = argc > 2 && !strcmp(argv[2], "--primary");
    int large = argc > 3 && !strcmp(argv[3], "--large");
    int w = large ? 960 : 320, h = large ? 640 : 240;
    SetProcessDPIAware();
    EnumDisplayMonitors(NULL, NULL, locate, 0);
    if (target.right - target.left < w + 100 || target.bottom - target.top < h + 100)
        return 1;
    HWND wnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE, L"STATIC", L"", WS_POPUP | WS_VISIBLE,
                               target.left + 100, target.top + 100, w, h, NULL, NULL,
                               GetModuleHandleW(NULL), NULL);
    if (!wnd)
        return 2;
    UpdateWindow(wnd);
    HDC dc = GetDC(wnd);
    HDC mem = CreateCompatibleDC(dc);
    HBITMAP bitmap = CreateCompatibleBitmap(dc, w, h);
    HGDIOBJ old = SelectObject(mem, bitmap);
    HBRUSH a = CreateSolidBrush(RGB(28, 96, 219)), b = CreateSolidBrush(RGB(222, 64, 17));
    HBRUSH panel = CreateSolidBrush(RGB(40, 52, 60)), paper = CreateSolidBrush(RGB(65, 83, 92));
    HANDLE timer = CreateWaitableTimerExW(NULL, NULL, 2, TIMER_ALL_ACCESS);
    LARGE_INTEGER t, freq, origin;
    QueryPerformanceFrequency(&freq);
    QueryPerformanceCounter(&origin);
    for (int i = 1; i <= 250; i++)
    {
        MSG msg;
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE))
            DispatchMessageW(&msg);
        RECT all = {0, 0, w, h};
        FillRect(mem, &all, panel);
        if (large)
        {
            int x = abs(300 - (i * 8) % 600);
            RECT box = {x, 246, x + 650, 630};
            FillRect(mem, &box, paper);
            for (int y = 266; y < 620; y += 24)
            {
                RECT line = {x + 15, y, x + 550, y + 3};
                FillRect(mem, &line, panel);
            }
        }
        RECT bar = {(i % 38) * 8, 48, (i % 38) * 8 + 16, 232};
        FillRect(mem, &bar, a);
        for (int j = 0; j < 10; j++)
        {
            RECT rect = {j * 32, 0, j * 32 + 32, 32};
            FillRect(mem, &rect, (j == 0 || (j > 1 && (i & (1 << (j - 2))))) ? a : b);
        }
        pace(timer, origin.QuadPart + i * freq.QuadPart / rate, freq.QuadPart);
        QueryPerformanceCounter(&t);
        if (!BitBlt(dc, 0, 0, w, h, mem, 0, 0, SRCCOPY))
            return 3;
        GdiFlush();
        printf("%d %lld\n", i, t.QuadPart);
    }
    Sleep(80);
    if (timer)
        CloseHandle(timer);
    DeleteObject(panel);
    DeleteObject(paper);
    SelectObject(mem, old);
    DeleteObject(bitmap);
    DeleteObject(a);
    DeleteObject(b);
    DeleteDC(mem);
    ReleaseDC(wnd, dc);
    DestroyWindow(wnd);
    return 0;
}
