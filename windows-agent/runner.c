// Minimal Flutter Windows host for the shared Dart UI. No native plugins required.
#define _UNICODE
#define COBJMACROS
#define _WIN32_WINNT 0x0A00
#include <windows.h>
#include <imm.h>
#include <shellapi.h>
#include <commctrl.h>
#include <wtsapi32.h>
#include <string.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include "flutter_windows.h"

static FlutterDesktopViewControllerRef controller;
static HWND child, frame;
#include "transfer.h"
#include "texture.h"
typedef void (*CloseViewer)(void);
static CloseViewer close_viewer, stop_service;
__declspec(dllexport) void pilot_on_service_stop(CloseViewer callback) {
    stop_service = callback;
}

// Only a confirmed absence can authorize the embedded listener.
static int service_state(const WCHAR *name) {
    SC_HANDLE manager = OpenSCManagerW(NULL, NULL, SC_MANAGER_CONNECT);
    if (!manager) return -1;
    SC_HANDLE service = OpenServiceW(manager, name, SERVICE_QUERY_STATUS);
    DWORD error = GetLastError();
    CloseServiceHandle(manager);
    if (!service) return error == ERROR_SERVICE_DOES_NOT_EXIST ? 0 : -1;
    SERVICE_STATUS status;
    BOOL ok = QueryServiceStatus(service, &status);
    CloseServiceHandle(service);
    if (!ok) return -1;
    if (status.dwCurrentState == SERVICE_STOPPED) return 1;
    return status.dwCurrentState == SERVICE_RUNNING ? 2 : 3;
}
__declspec(dllexport) int pilot_service_state(void) {
    int broker = service_state(L"DesktopPilotBroker");
    if (broker != 0 && broker != 1) return broker;
    int worker = service_state(L"DesktopPilotSystem");
    if (worker < 0) return -1;
    if (worker >= 2) return 3;
    return broker || worker ? 1 : 0;
}
__declspec(dllexport) void pilot_on_close(CloseViewer callback) {
    close_viewer = callback;
}
// The merged Flutter platform thread owns staging, the snapshot used for DPI
// changes, and the HCURSOR. No per-frame overlay or cursor warping is needed.
#define CURSOR_SIDE 96
#define CURSOR_CAPACITY (CURSOR_SIDE * CURSOR_SIDE * 4)
static unsigned char staging[CURSOR_CAPACITY];
static struct {
    HCURSOR handle;
    UINT dpi;
    int w, h, hot_x, hot_y;
    unsigned char bgra[CURSOR_CAPACITY];
} remote_cursor;

__declspec(dllexport) unsigned char *pilot_cursor_buffer(void) {
    return staging;
}

static void clear_cursor(void) {
    HCURSOR old = remote_cursor.handle;
    if (!old) return;
    remote_cursor.handle = NULL;
    // Flutter may have already selected its next system cursor.
    if (GetCursor() == old) SetCursor(LoadCursorW(NULL, IDC_ARROW));
    DestroyCursor(old);
}

static void apply_cursor(const unsigned char *pixels, int w, int h, int hx, int hy) {
    UINT dpi = GetDpiForWindow(child);
    if (!dpi) dpi = USER_DEFAULT_SCREEN_DPI;
    size_t bytes = (size_t)w * h * 4;
    HCURSOR old = remote_cursor.handle;
    if (old && dpi == remote_cursor.dpi && w == remote_cursor.w && h == remote_cursor.h &&
        hx == remote_cursor.hot_x && hy == remote_cursor.hot_y &&
        !memcmp(remote_cursor.bgra, pixels, bytes)) {
        if (GetCursor() != old) SetCursor(old);
        return;
    }

    int width = max(1, MulDiv(w, dpi, USER_DEFAULT_SCREEN_DPI));
    int height = max(1, MulDiv(h, dpi, USER_DEFAULT_SCREEN_DPI));
    BITMAPINFO bi = {0};
    bi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bi.bmiHeader.biWidth = width;
    bi.bmiHeader.biHeight = -height;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP color = CreateDIBSection(NULL, &bi, DIB_RGB_COLORS, &bits, NULL, 0);
    // A monochrome AND mask has WORD-aligned scanlines. Alpha lives in the DIB.
    size_t mask_size = (size_t)((width + 15) / 16) * 2 * height;
    BYTE *zeros = calloc(1, mask_size);
    HBITMAP mask = zeros ? CreateBitmap(width, height, 1, 1, zeros) : NULL;
    free(zeros);
    if (color && bits && mask) {
        // Scale the premultiplied pixels directly to preserve their alpha.
        for (int y = 0; y < height; ++y) {
            int sy = y * h / height;
            for (int x = 0; x < width; ++x) {
                int sx = x * w / width;
                memcpy((BYTE *)bits + 4 * (y * width + x),
                       pixels + 4 * (sy * w + sx), 4);
            }
        }
        ICONINFO info = {0};
        info.xHotspot = min(width - 1, MulDiv(hx, width, w));
        info.yHotspot = min(height - 1, MulDiv(hy, height, h));
        info.hbmMask = mask;
        info.hbmColor = color;
        HCURSOR next = (HCURSOR)CreateIconIndirect(&info);
        if (next) {
            remote_cursor.handle = next;
            remote_cursor.dpi = dpi;
            remote_cursor.w = w;
            remote_cursor.h = h;
            remote_cursor.hot_x = hx;
            remote_cursor.hot_y = hy;
            if (pixels != remote_cursor.bgra) memcpy(remote_cursor.bgra, pixels, bytes);
            if (pixels == staging || GetCursor() == old) SetCursor(next);
            if (old) DestroyCursor(old);
        }
    }
    if (mask) DeleteObject(mask);
    if (color) DeleteObject(color);
}

__declspec(dllexport) void pilot_cursor_apply(int width, int height, int hotX, int hotY) {
    if (!child || GetCurrentThreadId() != GetWindowThreadProcessId(child, NULL)) return;
    if (width == 0 && height == 0) {
        clear_cursor();
        return;
    }
    if (width <= 0 || width > CURSOR_SIDE || height <= 0 || height > CURSOR_SIDE ||
        hotX < 0 || hotX >= width || hotY < 0 || hotY >= height) return;
    apply_cursor(staging, width, height, hotX, hotY);
}

static LRESULT CALLBACK cursor_proc(HWND hwnd, UINT msg, WPARAM w, LPARAM l,
                                    UINT_PTR id, DWORD_PTR context) {
    (void)context;
    if (msg == WM_SETCURSOR && (HWND)w == hwnd && LOWORD(l) == HTCLIENT &&
        remote_cursor.handle) {
        SetCursor(remote_cursor.handle);
        return TRUE;
    }
    if (msg == WM_NCDESTROY) {
        clear_cursor();
        RemoveWindowSubclass(hwnd, cursor_proc, id);
    }
    return DefSubclassProc(hwnd, msg, w, l);
}

// Detach only the viewer window's IME during Mac-side composition.
#define PILOT_REMOTE_KEYBOARD (WM_APP + 18)
__declspec(dllexport) void pilot_remote_keyboard(int enable) {
    PostMessageW(frame, PILOT_REMOTE_KEYBOARD, enable, 0);
}
#define PILOT_FULLSCREEN (WM_APP + 17)

__declspec(dllexport) void pilot_fullscreen(int enable) {
    PostMessageW(frame, PILOT_FULLSCREEN, enable, 0);
}

static void fullscreen(HWND hwnd, bool enable) {
    static WINDOWPLACEMENT saved = { .length = sizeof(WINDOWPLACEMENT) };
    static LONG_PTR style;
    static bool active;
    if (active == enable) return;
    if (enable) {
        MONITORINFO info = { .cbSize = sizeof(MONITORINFO) };
        if (!GetWindowPlacement(hwnd, &saved) ||
            !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &info)) return;
        style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if (IsZoomed(hwnd)) ShowWindow(hwnd, SW_RESTORE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, (style & ~(WS_OVERLAPPEDWINDOW | WS_MAXIMIZE)) | WS_POPUP);
        RECT r = info.rcMonitor;
        SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right-r.left, r.bottom-r.top,
                     SWP_FRAMECHANGED | SWP_NOOWNERZORDER);
    } else {
        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        SetWindowPlacement(hwnd, &saved);
        SetWindowPos(hwnd, NULL, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE |
                     SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER);
    }
    active = enable;
}

static void resize(HWND parent) {
    RECT bounds;
    if (child && GetClientRect(parent, &bounds)) {
        MoveWindow(child, 0, 0, bounds.right, bounds.bottom, TRUE);
    }
}

// UI thread only. System interruptions revoke the live grants but keep
// an explicit startup grant eligible for a fresh session after unlock.
static bool resident_requested, session_blocked, power_blocked;
__declspec(dllexport) int pilot_resident(int command) {
    if (command == 1) resident_requested = true;
    if (command == 2) resident_requested = false;
    if (!resident_requested) return 0;
    if (session_blocked || power_blocked) return 1;
    HDESK desk = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
    if (!desk) return 1;
    WCHAR name[128]; DWORD required;
    BOOL available = GetUserObjectInformationW(desk, UOI_NAME, name, sizeof(name), &required);
    CloseDesktop(desk);
    return available && _wcsicmp(name, L"Default") == 0 ? 2 : 1;
}

static void stop_share(void) {
    HMODULE lib = GetModuleHandleW(L"pilot_windows.dll");
    if (lib) {
        void (*stop)(void) = (void *)GetProcAddress(lib, "host_stop");
        if (stop) stop();
    }
}

#define PILOT_TRAY (WM_APP + 19)
#define PILOT_EXIT_RESULT (WM_APP + 27)
static bool exiting;
#define PILOT_EXIT 0x1F10
static UINT taskbar_created;
static NOTIFYICONDATAW tray;

static bool ensure_tray(HWND hwnd) {
    tray.cbSize = sizeof(tray);
    tray.hWnd = hwnd;
    tray.uID = 1;
    tray.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    tray.uCallbackMessage = PILOT_TRAY;
    tray.hIcon = LoadIconW(GetModuleHandleW(NULL), MAKEINTRESOURCEW(101));
    if (!tray.hIcon) tray.hIcon = LoadIconW(NULL, IDI_APPLICATION);
    lstrcpyW(tray.szTip, L"DesktopPilot · 单击打开，右键退出");
    return Shell_NotifyIconW(NIM_MODIFY, &tray) || Shell_NotifyIconW(NIM_ADD, &tray);
}

static void restore_frame(HWND hwnd) {
    ShowWindow(hwnd, IsIconic(hwnd) ? SW_RESTORE : SW_SHOW);
    SetForegroundWindow(hwnd);
    if (child) SetFocus(child);
}

// Post back to the window thread. Never tear down Flutter from a Dart FFI call.
__declspec(dllexport) void pilot_exit_result(int stopped) {
    if (frame) PostMessageW(frame, PILOT_EXIT_RESULT, stopped, 0);
}

static void request_exit(HWND hwnd) {
    if (exiting) return;
    int state = pilot_service_state();
    if (state == 0 || state == 1) {
        DestroyWindow(hwnd);
    } else if (stop_service) {
        exiting = true;
        stop_service();
    } else {
        restore_frame(hwnd);
        MessageBoxW(hwnd, L"客户端尚未就绪，请稍后再试。", L"DesktopPilot", MB_OK);
    }
}

static void tray_menu(HWND hwnd) {
    POINT where;
    GetCursorPos(&where);
    HMENU menu = CreatePopupMenu();
    if (!menu) return;
    AppendMenuW(menu, MF_STRING | (exiting ? MF_GRAYED : 0), PILOT_EXIT, L"退出");
    SetForegroundWindow(hwnd);
    UINT action = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                                 where.x, where.y, 0, hwnd, NULL);
    DestroyMenu(menu);
    PostMessageW(hwnd, WM_NULL, 0, 0);
    if (action == PILOT_EXIT) request_exit(hwnd);
}

static LRESULT CALLBACK host_proc(HWND hwnd, UINT msg, WPARAM w, LPARAM l) {
    if (msg == WM_DROPFILES) { transfer_drop((HDROP)w); return 0; }
    if (msg == WM_SIZE || msg == WM_CLOSE || msg == WM_DPICHANGED || msg == WM_DISPLAYCHANGE ||
        (msg == WM_ACTIVATE && LOWORD(w) == WA_INACTIVE)) drag_hide();
    // Intercept close before Flutter translates it into an application exit.
    if (msg == WM_CLOSE) {
        if (close_viewer) close_viewer();
        ShowWindow(hwnd, ensure_tray(hwnd) ? SW_HIDE : SW_MINIMIZE);
        return 0;
    }
    if (msg == PILOT_TRAY) {
        if (l == WM_LBUTTONUP) restore_frame(hwnd);
        if (l == WM_RBUTTONUP) tray_menu(hwnd);
        return 0;
    }
    if (taskbar_created && msg == taskbar_created) {
        if (!ensure_tray(hwnd) && !IsWindowVisible(hwnd)) ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        return 0;
    }
    if (msg == PILOT_EXIT_RESULT) {
        if (!exiting) return 0;
        exiting = false;
        int state = pilot_service_state();
        if (w && (state == 0 || state == 1)) {
            DestroyWindow(hwnd);
        } else {
            restore_frame(hwnd);
            MessageBoxW(hwnd, L"未确认服务已停止，客户端已保留。请检查服务状态或管理员授权。", L"DesktopPilot", MB_OK | MB_ICONWARNING);
        }
        return 0;
    }
    if (msg == WM_SYSCOMMAND && (w & 0xfff0) == PILOT_EXIT) {
        request_exit(hwnd);
        return 0;
    }
    LRESULT result = 0;
    if (controller && FlutterDesktopViewControllerHandleTopLevelWindowProc(
            controller, hwnd, msg, w, l, &result)) {
        return result;
    }
    switch (msg) {
    case PILOT_REMOTE_KEYBOARD: {
        static HIMC saved;
        static bool detached;
        if (child && w && !detached) {
            saved = ImmAssociateContext(child, NULL);
            detached = true;
        } else if (child && !w && detached) {
            ImmAssociateContext(child, saved);
            detached = false;
        }
        return 0;
    }
    case PILOT_FULLSCREEN:
        fullscreen(hwnd, w != 0);
        return 0;
    case WM_SIZE:
        resize(hwnd);
        return 0;
    case WM_SETFOCUS:
        if (child) SetFocus(child);
        return 0;
    case WM_DPICHANGED: {
        const RECT *r = (const RECT *)l;
        SetWindowPos(hwnd, NULL, r->left, r->top, r->right-r->left, r->bottom-r->top,
                     SWP_NOACTIVATE | SWP_NOZORDER);
        if (child && remote_cursor.handle) {
            apply_cursor(remote_cursor.bgra, remote_cursor.w, remote_cursor.h,
                         remote_cursor.hot_x, remote_cursor.hot_y);
        }
        return 0;
    }
    case WM_DISPLAYCHANGE: {
        HMODULE lib = GetModuleHandleW(L"pilot_windows.dll");
        void (*changed)(void) = lib ? (void *)GetProcAddress(lib, "host_display_changed") : NULL;
        if (changed) changed();
        else stop_share();
        return 0;
    }
    case WM_WTSSESSION_CHANGE:
        if (w == WTS_SESSION_LOCK || w == WTS_CONSOLE_DISCONNECT || w == WTS_REMOTE_DISCONNECT) {
            session_blocked = true;
            stop_share();
        } else if (w == WTS_SESSION_UNLOCK || w == WTS_CONSOLE_CONNECT || w == WTS_REMOTE_CONNECT) {
            session_blocked = false;
        }
        return 0;
    case WM_POWERBROADCAST:
        if (w == PBT_APMSUSPEND) {
            power_blocked = true;
            stop_share();
        } else if (w == PBT_APMRESUMEAUTOMATIC || w == PBT_APMRESUMESUSPEND) {
            power_blocked = false;
        }
        return TRUE;
    case WM_DESTROY:
        frame = NULL;
        Shell_NotifyIconW(NIM_DELETE, &tray);
        WTSUnRegisterSessionNotification(hwnd);
        stop_share();
        clear_cursor();
        if (controller) {
            FlutterDesktopViewControllerRef active = controller;
            if (active_texture) pilot_texture_close(active_texture->id);
            child = NULL;
            controller = NULL;
            close_viewer = NULL;
            stop_service = NULL;
            FlutterDesktopViewControllerDestroy(active);
        }
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(hwnd, msg, w, l);
}

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE prev, PWSTR args, int show) {
    (void)prev;
    (void)args;
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    if (FAILED(CoInitializeEx(NULL, COINIT_APARTMENTTHREADED))) return 1;
    WNDCLASSW wc = {0};
    wc.hInstance = instance;
    wc.hIcon = LoadIconW(instance, MAKEINTRESOURCEW(101));
    wc.lpszClassName = L"DesktopPilotFlutter";
    wc.lpfnWndProc = host_proc;
    wc.hCursor = LoadCursorW(NULL, IDC_ARROW);
    wc.hbrBackground = GetStockObject(BLACK_BRUSH);
    if (!RegisterClassW(&wc)) return 2;
    HWND parent = CreateWindowExW(0, wc.lpszClassName, L"DesktopPilot",
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT,
        1100, 760, NULL, NULL, instance, NULL);
    if (!parent) return 3;
    frame = parent;
    WTSRegisterSessionNotification(parent, NOTIFY_FOR_THIS_SESSION);
    RECT r;
    GetClientRect(parent, &r);
    FlutterDesktopEngineProperties props = {0};
    props.assets_path = L"data\\flutter_assets";
    props.icu_data_path = L"data\\icudtl.dat";
    props.aot_library_path = L"data\\app.so";
    props.ui_thread_policy = RunOnPlatformThread;
    FlutterDesktopEngineRef engine = FlutterDesktopEngineCreate(&props);
    if (!engine) return 4;
    textures = FlutterDesktopEngineGetTextureRegistrar(engine);
    controller = FlutterDesktopViewControllerCreate(r.right, r.bottom, engine);
    if (!controller) return 5;
    child = FlutterDesktopViewGetHWND(FlutterDesktopViewControllerGetView(controller));
    if (!child) return 6;
    SetParent(child, parent);
    SetWindowSubclass(child, cursor_proc, 1, 0);
    resize(parent);
    taskbar_created = RegisterWindowMessageW(L"TaskbarCreated");
    ensure_tray(parent);
    // The title bar context menu also works without an Explorer tray.
    HMENU system = GetSystemMenu(parent, FALSE);
    AppendMenuW(system, MF_SEPARATOR, 0, NULL);
    AppendMenuW(system, MF_STRING, PILOT_EXIT, L"退出 DesktopPilot");
    ShowWindow(parent, show);
    ShowWindow(child, SW_SHOW);
    SetFocus(child);
    FlutterDesktopViewControllerForceRedraw(controller);
    MSG msg;
    while (GetMessageW(&msg, NULL, 0, 0) > 0) {
        if (msg.message == WM_HOTKEY && msg.wParam == 0x4450) {
            resident_requested = false;
            stop_share();
            continue;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    CoUninitialize();
    return 0;
}
