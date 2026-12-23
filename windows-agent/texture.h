// One viewer per Flutter window. The platform thread publishes validated
// RGBA regions. Flutter's raster thread only reads an immutable descriptor.
#include <d3d11.h>
#include <immintrin.h>

// ANGLE's shared texture is BGRA. Keep the validated RGBA reference immutable.
// Only the source may have a gap between rows. No unaligned load crosses the
// supplied region, even on the last row of an odd-width desktop.
static inline void texture_row(uint32_t *dst, const uint8_t *src, int n) {
    const __m128i ga = _mm_set1_epi32(0xff00ff00);
    const __m128i mask = _mm_set1_epi32(0xff);
    int x = 0;
    for (; x + 4 <= n; x += 4) {
        __m128i p = _mm_loadu_si128((const __m128i *)(src + x * 4));
        __m128i red = _mm_slli_epi32(_mm_and_si128(p, mask), 16);
        __m128i blue = _mm_and_si128(_mm_srli_epi32(p, 16), mask);
        _mm_storeu_si128((__m128i *)(dst + x),
            _mm_or_si128(_mm_and_si128(p, ga), _mm_or_si128(red, blue)));
    }
    for (; x < n; ++x) {
        uint32_t p;
        memcpy(&p, src + x * 4, 4);
        dst[x] = (p & 0xff00ff00u) | ((p & 255) << 16) | ((p >> 16) & 255);
    }
}

__attribute__((target("avx2")))
static void texture_avx2(uint32_t *dst, const uint8_t *src, int stride, int w, int h) {
    const __m256i swizzle = _mm256_broadcastsi128_si256(
        _mm_setr_epi8(2,1,0,3,6,5,4,7,10,9,8,11,14,13,12,15));
    for (int y = 0; y < h; ++y) {
        const uint8_t *in = src + y * stride * 4;
        uint32_t *out = dst + y * w;
        int x = 0;
        for (; x + 8 <= w; x += 8) {
            __m256i p = _mm256_loadu_si256((const __m256i *)(in + x * 4));
            _mm256_storeu_si256((__m256i *)(out + x), _mm256_shuffle_epi8(p, swizzle));
        }
        if (x != w) texture_row(out + x, in + x * 4, w - x);
    }
}

static void texture_pack(uint32_t *dst, const uint8_t *src, int stride, int w, int h) {
    if (stride == w) {
        w *= h;
        h = 1;
    }
    if (w >= 8 && __builtin_cpu_supports("avx2")) {
        texture_avx2(dst, src, stride, w, h);
        return;
    }
    for (int y = 0; y < h; ++y)
        texture_row(dst + y * w, src + y * stride * 4, w);
}

#ifndef PILOT_TEXTURE_PACK_TEST

typedef struct {
    int64_t id;
    uint32_t *bgra;
    ID3D11Device *device;
    ID3D11DeviceContext *context;
    ID3D11Texture2D *image;
    FlutterDesktopGpuSurfaceDescriptor surface;
} PilotTexture;

static FlutterDesktopTextureRegistrarRef textures;
static PilotTexture *active_texture;
#include "drag_surface.h"

static const FlutterDesktopGpuSurfaceDescriptor *texture_frame(size_t w, size_t h, void *data) {
    return &((PilotTexture *)data)->surface;
}

static void texture_free(void *data) {
    PilotTexture *t = data;
    if (t->image) ID3D11Texture2D_Release(t->image);
    if (t->context) ID3D11DeviceContext_Release(t->context);
    if (t->device) ID3D11Device_Release(t->device);
    free(t->bgra);
    free(t);
}

__declspec(dllexport) void pilot_texture_close(int64_t id) {
    PilotTexture *t = active_texture;
    if (!t || t->id != id) return;
    drag_destroy();
    active_texture = NULL;
    FlutterDesktopTextureRegistrarUnregisterExternalTexture(textures, id, texture_free, t);
}

__declspec(dllexport) int64_t pilot_texture_create(int w, int h) {
    if (!controller || !textures || active_texture || w < 1 || h < 1 || w > 3840 || h > 2160) return -1;
    PilotTexture *t = calloc(1, sizeof(*t));
    if (!t) return -1;
    t->bgra = malloc((size_t)w * h * 4);
    if (!t->bgra) goto fail;
    IDXGIAdapter *adapter = FlutterDesktopViewGetGraphicsAdapter(
        FlutterDesktopViewControllerGetView(controller));
    if (!adapter) goto fail;
    DXGI_ADAPTER_DESC desc;
    if (FAILED(IDXGIAdapter_GetDesc(adapter, &desc)) || desc.VendorId == 0x1414) {
        IDXGIAdapter_Release(adapter);
        goto fail;
    }
    HRESULT hr = D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, NULL,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, NULL, 0, D3D11_SDK_VERSION, &t->device, NULL, &t->context);
    IDXGIAdapter_Release(adapter);
    if (FAILED(hr)) goto fail;
    D3D11_TEXTURE2D_DESC spec = {
        .Width = w, .Height = h, .MipLevels = 1, .ArraySize = 1,
        .Format = DXGI_FORMAT_B8G8R8A8_UNORM, .SampleDesc = {1, 0},
        .Usage = D3D11_USAGE_DEFAULT,
        .BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
        .MiscFlags = D3D11_RESOURCE_MISC_SHARED
    };
    if (FAILED(ID3D11Device_CreateTexture2D(t->device, &spec, NULL, &t->image))) goto fail;
    IDXGIResource *shared = NULL;
    if (FAILED(ID3D11Texture2D_QueryInterface(t->image, &IID_IDXGIResource, (void **)&shared))) goto fail;
    HANDLE handle = NULL;
    hr = IDXGIResource_GetSharedHandle(shared, &handle);
    IDXGIResource_Release(shared);
    if (FAILED(hr) || !handle) goto fail;
    // This legacy DXGI handle is owned by the texture, never CloseHandle it.
    t->surface = (FlutterDesktopGpuSurfaceDescriptor){
        .struct_size = sizeof(t->surface), .handle = handle,
        .width = w, .height = h, .visible_width = w, .visible_height = h,
        .format = kFlutterDesktopPixelFormatBGRA8888
    };
    FlutterDesktopTextureInfo info = {
        .type = kFlutterDesktopGpuSurfaceTexture,
        .gpu_surface_config = {
            .struct_size = sizeof(FlutterDesktopGpuSurfaceTextureConfig),
            .type = kFlutterDesktopGpuSurfaceTypeDxgiSharedHandle,
            .callback = texture_frame, .user_data = t
        }
    };
    t->id = FlutterDesktopTextureRegistrarRegisterExternalTexture(textures, &info);
    if (t->id < 0) goto fail;
    active_texture = t;
    return t->id;
fail:
    texture_free(t);
    return -1;
}

__declspec(dllexport) int pilot_texture_update(int64_t id, const uint8_t *rgba,
        int w, int h, int l, int top, int r, int b) {
    PilotTexture *t = active_texture;
    if (!t || !rgba || t->id != id || w != (int)t->surface.width || h != (int)t->surface.height ||
        l < 0 || top < 0 || r <= l || b <= top || r > w || b > h) return 0;
    // UpdateSubresource consumes the source bytes before it returns. Pack
    // just the damage box so small vertical strips stay contiguous in cache.
    texture_pack(t->bgra, rgba + ((size_t)top * w + l) * 4, w, r - l, b - top);
    D3D11_BOX region = {l, top, 0, r, b, 1};
    ID3D11DeviceContext_UpdateSubresource(t->context, (ID3D11Resource *)t->image,
        0, &region, t->bgra, (r - l) * 4, 0);
    drag_present(t);
    ID3D11DeviceContext_Flush(t->context);
    return SUCCEEDED(ID3D11Device_GetDeviceRemovedReason(t->device)) &&
        FlutterDesktopTextureRegistrarMarkExternalTextureFrameAvailable(textures, id);
}
#endif
