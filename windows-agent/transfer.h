// UI-thread-only file drop and manual image clipboard operations. None are
// reachable from remote input events. File dropping is opt-in per dialog.
static wchar_t drop_path[32768];

__declspec(dllexport) const wchar_t *pilot_file_drop(int op) {
    if (op != 2) {
        DragAcceptFiles(frame, op == 1);
        drop_path[0] = 0;
    }
    return drop_path;
}

static void transfer_drop(HDROP drop) {
    drop_path[0] = 0;
    if (DragQueryFileW(drop, 0xffffffff, NULL, 0) == 1 &&
        DragQueryFileW(drop, 0, NULL, 0) < 32768)
        DragQueryFileW(drop, 0, drop_path, 32768);
    DragFinish(drop);
}

#define PILOT_PIXELS (16u * 1024 * 1024)
static bool valid_bitmap(int width, int height) {
    return width > 0 && width <= 16384 && height > 0 && height <= 16384 &&
           (unsigned)width * height <= PILOT_PIXELS;
}

// ABI: width, height followed by top-down opaque RGBA.
__declspec(dllexport) unsigned *pilot_bitmap(int op, unsigned *data, int width, int height) {
    if (op == 0) {
        free(data);
        return NULL;
    }
    if (op == 1 && valid_bitmap(width, height))
        return calloc((size_t)width * height + 2, sizeof(unsigned));
    if (!OpenClipboard(frame)) return NULL;
    unsigned *out = NULL;
    if (op == 2) {
        HGLOBAL memory = GetClipboardData(CF_DIB);
        SIZE_T size = memory ? GlobalSize(memory) : 0;
        BITMAPINFOHEADER *info = size >= sizeof(*info) ? GlobalLock(memory) : NULL;
        if (info) {
            width = info->biWidth;
            height = info->biHeight;
            if (height < 0 && height >= -16384) height = -height;
            int channels = info->biBitCount / 8;
            if (valid_bitmap(width, height) && info->biSize >= sizeof(*info) &&
                info->biPlanes == 1 && (info->biBitCount == 24 || info->biBitCount == 32) &&
                !info->biClrUsed && info->biCompression == BI_RGB) {
                int stride = (width * channels + 3) & ~3;
                if ((size_t)info->biSize + (size_t)stride * height <= size)
                    out = calloc((size_t)width * height + 2, sizeof(unsigned));
                if (out) {
                    out[0] = width;
                    out[1] = height;
                    for (int y = 0; y < height; ++y) {
                        int row = info->biHeight > 0 ? height - 1 - y : y;
                        BYTE *p = (BYTE *)info + info->biSize + row * stride;
                        for (int x = 0; x < width; ++x, p += channels)
                            out[2 + y * width + x] = 0xff000000u | (p[0] << 16) | (p[1] << 8) | p[2];
                    }
                }
            }
            GlobalUnlock(memory);
        }
    } else if (op == 3 && data && valid_bitmap(width, height)) {
        size_t bytes = (size_t)width * height * 4;
        HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, sizeof(BITMAPINFOHEADER) + bytes);
        BITMAPINFOHEADER *info = memory ? GlobalLock(memory) : NULL;
        if (info) {
            info->biSize = sizeof(*info);
            info->biWidth = width;
            info->biHeight = -height;
            info->biPlanes = 1;
            info->biBitCount = 32;
            info->biSizeImage = (DWORD)bytes;
            unsigned *dest = (unsigned *)(info + 1);
            for (int i = 0; i < width * height; ++i) {
                unsigned rgba = data[i+2];
                dest[i] = 0xff000000u | ((rgba & 255) << 16) | (rgba & 0xff00) | ((rgba >> 16) & 255);
            }
            GlobalUnlock(memory);
            if (EmptyClipboard() && SetClipboardData(CF_DIB, memory)) out = data;
        }
        if (!out && memory) GlobalFree(memory);
    }
    CloseClipboard();
    return out;
}
