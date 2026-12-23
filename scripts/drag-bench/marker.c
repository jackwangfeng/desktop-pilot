// Interactive Windows host for scan.c. Only the marker itself is draggable.
#define UNICODE
#include <windows.h>
#include <stdio.h>

static void paint(HDC dc, int x) {
  RECT box = {0, 0, 860, 500};
  FillRect(dc, &box, GetStockObject(WHITE_BRUSH));
  box.bottom = 100;
  HBRUSH brush = GetStockObject(DC_BRUSH);
  const COLORREF red = RGB(255,0,0), green = RGB(0,255,0);
  const COLORREF blue = RGB(0,0,255), white = RGB(255,255,255);
  const COLORREF stripes[] = {red,green,blue,white,blue,green,red,white};
  SetDCBrushColor(dc, blue);
  FillRect(dc, &box, brush);
  // At 75% fit, 32 remote pixels become 24 viewer pixels.
  for (int n=0; n<8; n++) {
    box.left = 60 + 32*n;
    box.right = box.left + 32;
    SetDCBrushColor(dc, stripes[n]);
    FillRect(dc, &box, brush);
  }
  // Source position plus its complement. A local translation of stale
  // pixels cannot count as a confirmed movement in the Mac sampler.
  for (int n=0; n<13; ++n) {
    box.left = 60 + 32*(8+n);
    box.right = box.left + 32;
    int set = (x >> n) & 1;
    for (int j=0; j<2; ++j) {
      box.top = j*50;
      box.bottom = box.top + 50;
      SetDCBrushColor(dc, set != j ? white : RGB(0,0,0));
      FillRect(dc, &box, brush);
    }
  }
  for (int i=0; i<14; i++) {
    WCHAR line[96];
    int len = swprintf(line, 96, L"DesktopPilot    Drag latency test    0123456789    清晰度测试   %d", i);
    if (len > 0) TextOutW(dc, 22, 110 + 27*i, line, len);
  }
}

static LRESULT CALLBACK proc(HWND h, UINT msg, WPARAM w, LPARAM l) {
  RECT rect;
  switch(msg) {
    case WM_PAINT: {
      PAINTSTRUCT ps;
      GetWindowRect(h, &rect);
      paint(BeginPaint(h, &ps),rect.left);
      EndPaint(h, &ps);
      return 0;
    }
    case WM_MOVE:
      InvalidateRect(h, NULL, FALSE);
      UpdateWindow(h);
      return 0;
    case WM_NCHITTEST: return HTCAPTION;
    case WM_ENTERSIZEMOVE:
    case WM_EXITSIZEMOVE:
      GetWindowRect(h, &rect);
      printf("%s %ld\n", msg == WM_ENTERSIZEMOVE ? "drag" : "end", rect.left);
      fflush(stdout);
      return 0;
    case WM_TIMER: PostMessage(h, WM_CLOSE, 0, 0); return 0;
    case WM_DESTROY: PostQuitMessage(0); return 0;
  }
  return DefWindowProc(h,msg,w,l);
}

int main(int argc,char **argv) {
  SetProcessDPIAware();
  if (argc == 2 && !strcmp(argv[1],"--self-test")) {
    HDC dc = CreateCompatibleDC(NULL);
    HDC screen = GetDC(NULL);
    HBITMAP bitmap = CreateCompatibleBitmap(screen,860,500);
    ReleaseDC(NULL, screen);
    HGDIOBJ prior = SelectObject(dc,bitmap);
    paint(dc, 1);
    int ok = GetPixel(dc,332,30)==RGB(255,255,255) && GetPixel(dc,332,70)==0
         && GetPixel(dc,364,30)==0 && GetPixel(dc,364,70)==RGB(255,255,255)
         && GetPixel(dc,40,30)==RGB(0,0,255) && GetPixel(dc,76,30)==RGB(255,0,0)
         && GetPixel(dc,108,30)==RGB(0,255,0) && GetPixel(dc,300,30)==RGB(255,255,255);
    SelectObject(dc,prior);
    DeleteObject(bitmap);
    DeleteDC(dc);
    return !ok;
  }
  WNDCLASS wc = {0};
  wc.lpfnWndProc = proc;
  wc.hInstance = GetModuleHandle(NULL);
  wc.hCursor = LoadCursor(NULL,IDC_ARROW);
  wc.lpszClassName = L"PilotBenchmarkMarker";
  if (!RegisterClass(&wc)) return 2;
  HWND h = CreateWindowEx(WS_EX_TOPMOST|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW,
      wc.lpszClassName,L"Drag marker",WS_POPUP,240,240,860,500,NULL,NULL,wc.hInstance,NULL);
  if (!h || !SetTimer(h,1,32000,NULL)) return 3;
  ShowWindow(h,SW_SHOWNOACTIVATE);
  MSG m;
  while (GetMessage(&m,NULL,0,0)>0) {
    TranslateMessage(&m);
    DispatchMessage(&m);
  }
  return 0;
}
