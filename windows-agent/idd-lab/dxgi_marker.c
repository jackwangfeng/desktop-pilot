#define COBJMACROS
#include <windows.h>
#include <initguid.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <stdio.h>
#define OK(e)                                                                                           \
    do                                                                                                  \
    {                                                                                                   \
        HRESULT result = (e);                                                                           \
        if (FAILED(result))                                                                             \
        {                                                                                               \
            printf("line %d error %lx\n", __LINE__, result);                                            \
            return 1;                                                                                   \
        }                                                                                               \
    } while (0)
// Compare only the controlled synthetic patch, with no network or disk capture.
static BYTE patch[640][960 * 4];
static int valid(int code)
{
    for (int y = 0; y < 240; ++y)
        for (int x = 0; x < 320; ++x)
        {
            int j = x / 32;
            int bit = y < 32 ? (j == 0 || (j > 1 && (code & (1 << (j - 2))))) : (code & 1);
            BYTE *p = patch[y] + x * 4;
            if (y >= 32 && !(y >= 48 && y < 232 && x >= (code % 38) * 8 && x < (code % 38) * 8 + 16))
            {
                if (p[0] != 60 || p[1] != 52 || p[2] != 40)
                    return 0;
                continue;
            }
            if (y >= 32)
                bit = 1;
            if (bit ? (p[0] != 219 || p[1] != 96 || p[2] != 28)
                    : (p[0] != 17 || p[1] != 64 || p[2] != 222))
                return 0;
        }
    return code;
}
int main(int argc, char **argv)
{
    int primary = argc > 1 && !strcmp(argv[1], "--primary");
    int large = argc > 2 && !strcmp(argv[2], "--large");
    int w = large ? 960 : 320, h = large ? 640 : 240;
    SetProcessDPIAware();
    IDXGIFactory1 *f = NULL;
    OK(CreateDXGIFactory1(&IID_IDXGIFactory1, (void **)&f));
    IDXGIAdapter1 *a = NULL;
    for (UINT i = 0; SUCCEEDED(IDXGIFactory1_EnumAdapters1(f, i, &a)); i++)
    {
        IDXGIOutput *o = NULL;
        for (UINT j = 0; SUCCEEDED(IDXGIAdapter1_EnumOutputs(a, j, &o)); j++)
        {
            DXGI_OUTPUT_DESC d;
            OK(IDXGIOutput_GetDesc(o, &d));
            int width = d.DesktopCoordinates.right - d.DesktopCoordinates.left,
                height = d.DesktopCoordinates.bottom - d.DesktopCoordinates.top;
            int mainScreen = d.DesktopCoordinates.left == 0 && d.DesktopCoordinates.top == 0;
            if (!d.AttachedToDesktop || width < w + 100 || height < h + 100 ||
                (primary ? !mainScreen : mainScreen || width != 2560 || height != 1440))
                continue;
            ID3D11Device *dev;
            ID3D11DeviceContext *ctx;
            OK(D3D11CreateDevice((IDXGIAdapter *)a, D3D_DRIVER_TYPE_UNKNOWN, NULL,
                                 D3D11_CREATE_DEVICE_BGRA_SUPPORT, NULL, 0, D3D11_SDK_VERSION, &dev,
                                 NULL, &ctx));
            IDXGIOutput1 *one;
            OK(IDXGIOutput_QueryInterface(o, &IID_IDXGIOutput1, (void **)&one));
            IDXGIOutputDuplication *dup;
            OK(IDXGIOutput1_DuplicateOutput(one, (IUnknown *)dev, &dup));
            DXGI_OUTDUPL_DESC desc;
            IDXGIOutputDuplication_GetDesc(dup, &desc);
            ID3D11Texture2D *stage = NULL;
            if (!desc.DesktopImageInSystemMemory)
            {
                D3D11_TEXTURE2D_DESC sd = {0};
                sd.Width = w;
                sd.Height = h;
                sd.MipLevels = sd.ArraySize = sd.SampleDesc.Count = 1;
                sd.Format = desc.ModeDesc.Format;
                sd.Usage = D3D11_USAGE_STAGING;
                sd.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
                OK(ID3D11Device_CreateTexture2D(dev, &sd, NULL, &stage));
            }
            if (desc.ModeDesc.Width != (UINT)width || desc.ModeDesc.Height != (UINT)height ||
                desc.ModeDesc.Format != DXGI_FORMAT_B8G8R8A8_UNORM)
                return 4;
            LARGE_INTEGER freq, stamp, now;
            QueryPerformanceFrequency(&freq);
            ULONGLONG t = GetTickCount64();
            int count = 0;
            while (GetTickCount64() - t < 6400)
            {
                DXGI_OUTDUPL_FRAME_INFO info;
                IDXGIResource *r = NULL;
                HRESULT hr = IDXGIOutputDuplication_AcquireNextFrame(dup, 16, &info, &r);
                if (hr == DXGI_ERROR_WAIT_TIMEOUT)
                    continue;
                OK(hr);
                QueryPerformanceCounter(&stamp);
                int code = 0;
                if (stage)
                {
                    ID3D11Texture2D *src;
                    OK(IDXGIResource_QueryInterface(r, &IID_ID3D11Texture2D, (void **)&src));
                    D3D11_BOX box = {100, 100, 0, 100 + w, 100 + h, 1};
                    ID3D11DeviceContext_CopySubresourceRegion(ctx, (ID3D11Resource *)stage, 0, 0, 0, 0,
                                                              (ID3D11Resource *)src, 0, &box);
                    ID3D11Texture2D_Release(src);
                    D3D11_MAPPED_SUBRESOURCE map;
                    OK(ID3D11DeviceContext_Map(ctx, (ID3D11Resource *)stage, 0, D3D11_MAP_READ, 0,
                                               &map));
                    if (map.RowPitch < (UINT)w * 4 || !map.pData)
                        return 5;
                    for (int y = 0; y < h; y++)
                        memcpy(patch[y], (BYTE *)map.pData + y * map.RowPitch, w * 4);
                    ID3D11DeviceContext_Unmap(ctx, (ID3D11Resource *)stage, 0);
                }
                else
                {
                    DXGI_MAPPED_RECT m;
                    OK(IDXGIOutputDuplication_MapDesktopSurface(dup, &m));
                    if (m.Pitch < width * 4 || !m.pBits)
                        return 5;
                    for (int y = 0; y < h; y++)
                        memcpy(patch[y], m.pBits + (100 + y) * m.Pitch + 400, w * 4);
                    OK(IDXGIOutputDuplication_UnMapDesktopSurface(dup));
                }
                QueryPerformanceCounter(&now);
                for (int k = 0; k < 10; k++)
                {
                    BYTE *p = patch[16] + 4 * (16 + k * 32);
                    int bit = (p[0] == 219 && p[1] == 96 && p[2] == 28);
                    if ((!bit && !(p[0] == 17 && p[1] == 64 && p[2] == 222)) ||
                        (k < 2 && bit != (k == 0)))
                    {
                        code = 0;
                        break;
                    }
                    if (k >= 2 && bit)
                        code |= 1 << (k - 2);
                }
                code = valid(code);
                IDXGIResource_Release(r);
                OK(IDXGIOutputDuplication_ReleaseFrame(dup));
                long long elapsed = (now.QuadPart - stamp.QuadPart) * 1000000 / freq.QuadPart;
                printf("%d %d %d %d %lld %lld dxgi %d %lld %lld %lld\n", ++count, width, height,
                       w * h * 4, elapsed, elapsed, code, stamp.QuadPart, freq.QuadPart, now.QuadPart);
            }
            return 0;
        }
    }
    return 3;
}
