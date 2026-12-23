// Build with -DVIEWER_PID=... and for RustDesk also -DRD_HOST=L"...".
#include <math.h>
#include <stdio.h>
#include <windows.h>
static HWND viewer;
static FILE *logfile;
static LARGE_INTEGER freq, zero;
static double ms(void) {
  LARGE_INTEGER t;
  QueryPerformanceCounter(&t);
  return (t.QuadPart - zero.QuadPart) * 1000. / freq.QuadPart;
}
static BOOL CALLBACK pick(HWND h, LPARAM l) {
  DWORD pid;
  GetWindowThreadProcessId(h, &pid);
  if (pid != VIEWER_PID || !IsWindowVisible(h))
    return TRUE;
  char cls[128];
  GetClassNameA(h, cls, 128);
#ifdef RD_HOST
  WCHAR title[512] = {0};
  GetWindowTextW(h, title, 510);
  if (strcmp(cls, "RustdeskMultiWindow") || !wcsstr(title, RD_HOST))
    return TRUE;
#else
  if (strcmp(cls, "DesktopPilotFlutter"))
    return TRUE;
#endif
  viewer = h;
  return FALSE;
}
#define R(c) (((c) >> 16) & 255)
#define G(c) (((c) >> 8) & 255)
#define B(c) ((c) & 255)
static int match(unsigned c, char color) {
  switch (color) {
  case 'r':
    return R(c) > 155 && G(c) < 135 && B(c) < 135;
  case 'g':
    return G(c) > 140 && B(c) < 140 && R(c) < 145;
  case 'b':
    return B(c) > 140 && R(c) < 140 && G(c) < 145;
  default:
    return B(c) > 155 && R(c) > 155 && G(c) > 155;
  }
}
static int locate(unsigned *p, int w, int *width) {
  for (int i = 16; i < w - 420; i++) {
    if (!match(p[i], 'r') || !match(p[i - 12], 'b'))
      continue;
    int s = 1;
    while (s < 46 && match(p[i + s], 'r'))
      s++;
    if (s < 18 || s > 44)
      continue;
    int j = 1;
    while (j < 8 && match(p[i + j * s + s / 2], "rgbwbgrw"[j]))
      j++;
    if (j == 8) {
      *width = s;
      return i;
    }
  }
  return -1;
}
// Lock spacing at the initial scale so codec ringing at the red edge
// cannot accumulate into a large error by the eighth stripe.
static int spacing;
static int track(unsigned *p, int w) {
  for (int i = 16; i < w - 420; i++) {
    if (!match(p[i], 'r') || !match(p[i - 12], 'b'))
      continue;
    int j = 0;
    while (j < 8 && match(p[i + j * spacing + spacing / 2], "rgbwbgrw"[j]))
      j++;
    if (j == 8)
      return i;
  }
  return -1;
}
static int x, y;
static int valid(int a) {
  POINT pt;
  return GetCursorPos(&pt) && abs(pt.x - a) <= 2 && abs(pt.y - y) <= 2 &&
         GetAncestor(WindowFromPoint(pt), GA_ROOT) == viewer &&
         GetForegroundWindow() == viewer;
}
static HDC dc, tmp;
static int w;
static unsigned *data;
static DWORD WINAPI sample(void *arg) {
  double start = ms();
  while (ms() - start < 2250) {
    double a = ms();
    if (!BitBlt(tmp, 0, 0, w, 1, dc, 0, y, SRCCOPY))
      break;
    GdiFlush();
    double t = ms();
    HWND overlay = FindWindowExW(viewer, NULL, L"DesktopPilotDragSurface", NULL);
    int flip = overlay && IsWindowVisible(overlay);
    fprintf(logfile, "seen %.3f %d %.3f %d\n", t, track(data, w), t - a, flip);
    Sleep(2);
  }
  return 0;
}
static int drag(void) {
  MSG msg;
  while (PeekMessage(&msg, NULL, 0, 0, PM_REMOVE)) {
    TranslateMessage(&msg);
    DispatchMessage(&msg);
  }
  int key = GetAsyncKeyState(VK_LBUTTON);
  if (!valid(x) || (key & 0x8000)) {
    fprintf(logfile, "abort %d %d\n", valid(x), key);
    return 1;
  }
  mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
  fprintf(logfile, "down %.3f %d\n", ms(), x);
  Sleep(140);
  double start = ms();
  int last = x;
  int completed = 0;
  for (int i = 0; i <= 200; i++) {
    while (ms() < start + i * 8)
      SwitchToThread();
    if (!valid(last) || !(GetAsyncKeyState(VK_LBUTTON) & 0x8000))
      break;
    last = x + (100 - abs(100 - i)) * 5;
    if (!SetCursorPos(last, y))
      break;
    completed++;
    fprintf(logfile, "input %.3f %d\n", ms(), last);
  }
  mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
  fprintf(logfile, "up %.3f %d\n", ms(), last);
  return completed != 201;
}
int main(void) {
  SetProcessDPIAware();
  timeBeginPeriod(1);
  QueryPerformanceFrequency(&freq);
  QueryPerformanceCounter(&zero);
  logfile = fopen("out.txt", "w");
  EnumWindows(pick, 0);
  if (!viewer) {
    fprintf(logfile, "missing\n");
    return 2;
  }
  LASTINPUTINFO idle = {.cbSize = sizeof(idle)};
  while (ms() < 10000 && GetLastInputInfo(&idle) &&
         GetTickCount() - idle.dwTime < 3000)
    Sleep(100);
  if (!GetLastInputInfo(&idle) || GetTickCount() - idle.dwTime < 3000) {
    fprintf(logfile, "busy\n");
    return 1;
  }
  HWND prev = GetForegroundWindow();
  POINT saved;
  GetCursorPos(&saved);
  WINDOWPLACEMENT wp = {.length = sizeof(wp)};
  GetWindowPlacement(viewer, &wp);
  ShowWindowAsync(viewer, SW_MAXIMIZE);
  Sleep(400);
  if (GetForegroundWindow() != viewer) {
    DWORD foreground = GetWindowThreadProcessId(GetForegroundWindow(), NULL);
    DWORD self = GetCurrentThreadId();
    BOOL attached = AttachThreadInput(self, foreground, TRUE);
    BringWindowToTop(viewer);
    SetForegroundWindow(viewer);
    if (attached)
      AttachThreadInput(self, foreground, FALSE);
  }
  Sleep(1100);
  fprintf(logfile, "focused %d\n", GetForegroundWindow() == viewer);
  w = GetSystemMetrics(SM_CXSCREEN);
  int h = GetSystemMetrics(SM_CYSCREEN);
  fprintf(logfile, "screen %d %d %p\n", w, h, viewer);
  dc = GetDC(NULL);
  tmp = CreateCompatibleDC(dc);
  BITMAPINFO bi = {0};
  bi.bmiHeader =
      (BITMAPINFOHEADER){sizeof(BITMAPINFOHEADER), w, -h, 1, 32, BI_RGB};
  HBITMAP m = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, (void **)&data, 0, 0);
  SelectObject(tmp, m);
  int moved = 0;
  for (int trial = 0; trial < 5; trial++) {
    int pos = -1, size = 0;
    if (!BitBlt(tmp, 0, 0, w, h, dc, 0, 0, SRCCOPY))
      break;
    GdiFlush();
    for (int row = 80; row < h - 110; row += 5) {
      pos = locate(data + row * w, w, &size);
      if (pos >= 0 && abs(locate(data + (row + 55) * w, w, &size) - pos) < 3) {
        y = row + 33;
        break;
      }
      pos = -1;
    }
    fprintf(logfile, "marker %d %d %d %d\n", trial, pos, y, size);
    if (pos < 0 || pos + 800 >= w)
      break;
    spacing = size;
    x = pos + size / 2;
    if (GetAncestor(WindowFromPoint((POINT){x, y}), GA_ROOT) != viewer)
      break;
    for (int retry = 0; retry < 8 && GetForegroundWindow() != viewer; retry++) {
      SetForegroundWindow(viewer);
      Sleep(150);
    }
    if (GetForegroundWindow() != viewer) {
      fprintf(logfile, "no foreground\n");
      break;
    }
    SetCursorPos(x, y);
    moved = 1;
    Sleep(300);
    if (!BitBlt(tmp, 0, 0, w, 1, dc, 0, y, SRCCOPY))
      break;
    GdiFlush();
    int check = locate(data, w, &size);
    if (abs(check - pos) > 2 || !valid(x)) {
      POINT actual;GetCursorPos(&actual);fprintf(logfile,"delta %ld %ld foreground %d\n",actual.x-x,actual.y-y,viewer==GetForegroundWindow());
      fprintf(logfile, "focus/marker changed %d %d\n", check, valid(x));
      break;
    }
    HANDLE th = CreateThread(NULL, 0, sample, NULL, 0, NULL);
    if (!th)
      break;
    int status = drag();
    WaitForSingleObject(th, INFINITE);
    CloseHandle(th);
    fflush(logfile);
    if (status) {
      moved = 0;
      break;
    }
  }
  if (moved && valid(x))
    SetCursorPos(saved.x, saved.y);
  SetWindowPlacement(viewer, &wp);
  if (prev != viewer)
    SetForegroundWindow(prev);
  fclose(logfile);
  timeEndPeriod(1);
  return 0;
}
