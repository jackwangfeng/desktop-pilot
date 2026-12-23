// A compositor-scaled flip surface during motion. The Flutter texture remains
// current underneath. No predicted pixels, readbacks, or independent input path.
#include <dxgi1_3.h>

static HWND drag_window;
static IDXGISwapChain1 *drag_chain;
static bool drag_active;
static bool drag_failed;
static D3D11_BOX drag_source;
static UINT drag_width, drag_height;

static LRESULT CALLBACK drag_proc(HWND hwnd, UINT msg, WPARAM w, LPARAM l) {
    if (msg == WM_NCHITTEST) return HTTRANSPARENT;
    if (msg == WM_ERASEBKGND) return 1;
    if (msg == WM_NCDESTROY && hwnd == drag_window) drag_window = NULL;
    return DefWindowProcW(hwnd, msg, w, l);
}

static void drag_hide(void) {
    drag_active = false;
    if (drag_window) ShowWindow(drag_window, SW_HIDE);
}

static void drag_destroy(void) {
    drag_hide();
    if (drag_chain) IDXGISwapChain1_Release(drag_chain);
    drag_chain = NULL;
    if (drag_window) DestroyWindow(drag_window);
    drag_failed = false;
}

static bool drag_create(PilotTexture *t, int x, int y, int w, int h) {
    IDXGIDevice1 *device = NULL;
    IDXGIAdapter *adapter = NULL;
    IDXGIFactory2 *factory = NULL;
    WNDCLASSW wc = {.lpfnWndProc = drag_proc, .hInstance = GetModuleHandleW(NULL),
                    .lpszClassName = L"DesktopPilotDragSurface"};
    if (!RegisterClassW(&wc) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) return false;
    drag_window = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, wc.lpszClassName,
        NULL, WS_CHILD, x, y, w, h, frame, NULL, wc.hInstance, NULL);
    if (!drag_window) return false;
    DXGI_SWAP_CHAIN_DESC1 desc = {
        .Width = drag_width, .Height = drag_height,
        .Format = DXGI_FORMAT_B8G8R8A8_UNORM, .SampleDesc = {1,0},
        .BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT, .BufferCount = 2,
        .Scaling = DXGI_SCALING_STRETCH, .SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD,
        .AlphaMode = DXGI_ALPHA_MODE_IGNORE
    };
    if (SUCCEEDED(ID3D11Device_QueryInterface(t->device, &IID_IDXGIDevice1, (void **)&device)) &&
        SUCCEEDED(IDXGIDevice1_GetAdapter(device, &adapter)) &&
        SUCCEEDED(IDXGIAdapter_GetParent(adapter, &IID_IDXGIFactory2, (void **)&factory)) &&
        SUCCEEDED(IDXGIFactory2_CreateSwapChainForHwnd(factory, (IUnknown *)t->device,
            drag_window, &desc, NULL, NULL, &drag_chain))) {
        IDXGIFactory2_MakeWindowAssociation(factory, frame, DXGI_MWA_NO_ALT_ENTER);
        IDXGIDevice1_SetMaximumFrameLatency(device, 1);
    }
    if (factory) IDXGIFactory2_Release(factory);
    if (adapter) IDXGIAdapter_Release(adapter);
    if (device) IDXGIDevice1_Release(device);
    return drag_chain != NULL;
}

static void drag_present(PilotTexture *t) {
    if (!drag_active) return;
    if (!IsWindowVisible(frame) || IsIconic(frame)) { drag_hide(); return; }
    ID3D11Texture2D *buffer = NULL;
    if (!drag_window || !drag_chain || GetForegroundWindow() != frame ||
        FAILED(IDXGISwapChain1_GetBuffer(drag_chain, 0, &IID_ID3D11Texture2D, (void **)&buffer))) {
        drag_hide();
        return;
    }
    // Only copy the visible pixels at 1:1. The swap chain never extends
    // over the Flutter toolbar or status bar.
    ID3D11DeviceContext_CopySubresourceRegion(t->context, (ID3D11Resource *)buffer,
        0, 0, 0, 0, (ID3D11Resource *)t->image, 0, &drag_source);
    ID3D11Texture2D_Release(buffer);
    HRESULT result = IDXGISwapChain1_Present(drag_chain, 0, DXGI_PRESENT_DO_NOT_WAIT);
    if (result == DXGI_ERROR_WAS_STILL_DRAWING) {
        // A previous flip is still queued. Let Flutter show this frame, and
        // try again with the next real update instead of disabling the drag.
        if (IsWindowVisible(drag_window)) ShowWindow(drag_window, SW_HIDE);
        return;
    }
    if (result != S_OK) {
        // Never block the platform thread or cover a newer texture with stale pixels.
        drag_hide();
        return;
    }
    if (!IsWindowVisible(drag_window)) ShowWindow(drag_window, SW_SHOWNOACTIVATE);
}

__declspec(dllexport) void pilot_motion_surface(int64_t id, int x, int y, int w, int h,
        int sx, int sy) {
    PilotTexture *t = active_texture;
    RECT client;
    drag_hide();
    if (!t || t->id != id || drag_failed || w <= 0 || h <= 0 ||
        !GetClientRect(frame, &client) || x < 0 || y < 0 ||
        x > client.right - w || y > client.bottom - h ||
        GetForegroundWindow() != frame) return;
    WCHAR option[2];
    if (GetEnvironmentVariableW(L"PILOT_DRAG_SURFACE", option, 2) == 1 && option[0] == L'0') return;
    const bool crop = sx >= 0 && sy >= 0;
    if (!crop && (sx != -1 || sy != -1)) return;
    int sw = (int)t->surface.width, sh = (int)t->surface.height;
    if (crop && (sx > sw - w || sy > sh - h)) return;
    UINT bw = crop ? w : sw, bh = crop ? h : sh;
    if (drag_chain && (bw != drag_width || bh != drag_height)) drag_destroy();
    drag_width = bw;
    drag_height = bh;
    UINT l = crop ? sx : 0, top = crop ? sy : 0;
    drag_source = (D3D11_BOX){l, top, 0, l + bw, top + bh, 1};
    if (!drag_chain && !drag_create(t,x,y,w,h)) {
        drag_destroy();
        drag_failed = true;
        return;
    }
    if (!SetWindowPos(drag_window, HWND_TOP, x,y,w,h,SWP_NOACTIVATE)) return;
    // The current frame is already visible in Flutter. Presenting it here
    // would use the only queue slot just before the first motion frame.
    drag_active = true;
}

__declspec(dllexport) void pilot_drag_surface(int64_t id, int x, int y, int w, int h) {
    pilot_motion_surface(id, x, y, w, h, -1, -1);
}
