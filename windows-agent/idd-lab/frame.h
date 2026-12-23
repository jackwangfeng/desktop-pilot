// DesktopPilot lab only. One device, one monitor, one local administrator reader.
// No network, persistence, or interaction with the production share.
#pragma once
#include <new>
#include <algorithm>
namespace pilot
{
constexpr GUID Interface = {
    0x69cca664, 0x61a3, 0x4e0e, {0xa3, 0x9d, 0x56, 0x2e, 0xba, 0x87, 0x83, 0xa1}};
constexpr ULONG Read = CTL_CODE(FILE_DEVICE_UNKNOWN, 0x8a2, METHOD_BUFFERED, FILE_READ_ACCESS);
struct Header
{
    UINT magic, width, height, x, y, w, h, sequence;
    LONGLONG acquired, ready, frequency, present;
};
static_assert(sizeof(Header) == 64);
constexpr size_t MaxBytes = 3840u * 2160 * 4;
struct Slot
{
    SRWLOCK lock = SRWLOCK_INIT;
    Header header{};
    std::unique_ptr<BYTE[]> pixels;
    LONGLONG delivered = 0;
    void clear()
    {
        AcquireSRWLockExclusive(&lock);
        delivered = 0;
        header = {};
        pixels.reset();
        ReleaseSRWLockExclusive(&lock);
    }
};
static Slot slot;
EVT_IDD_CX_DEVICE_IO_CONTROL Receive;
_Use_decl_annotations_ VOID Receive(WDFDEVICE, WDFREQUEST request, size_t capacity, size_t input,
                                    ULONG code)
{
    if (code != Read || input != sizeof(LONGLONG))
    {
        WdfRequestComplete(request, STATUS_INVALID_DEVICE_REQUEST);
        return;
    }
    // The single reader echoes its last complete reply. A restart, failed
    // delivery or unknown base still requires the entire current image.
    void *dest = nullptr, *src = nullptr;
    auto status = WdfRequestRetrieveInputBuffer(request, sizeof(LONGLONG), &src, nullptr);
    if (!NT_SUCCESS(status))
    {
        WdfRequestComplete(request, status);
        return;
    }
    LONGLONG base;
    memcpy(&base, src, sizeof(base));
    status = WdfRequestRetrieveOutputBuffer(request, sizeof(Header), &dest, nullptr);
    if (!NT_SUCCESS(status))
    {
        WdfRequestComplete(request, status);
        return;
    }
    size_t bytes = 0;
    AcquireSRWLockExclusive(&slot.lock);
    Header h = slot.header;
    if (h.ready && h.ready != base)
    {
        if (!base || base != slot.delivered)
        {
            h.x = h.y = 0;
            h.w = h.width;
            h.h = h.height;
        }
        memcpy(dest, &h, sizeof(h));
        bytes = sizeof(h);
        // A header-only reply asks for a larger buffer. No state advances.
        size_t row = size_t(h.w) * 4;
        if (capacity >= sizeof(h) + row * h.h)
        {
            for (UINT i = 0; i < h.h; ++i)
            {
                auto pos = (size_t(h.y + i) * h.width + h.x) * 4;
                memcpy(static_cast<BYTE *>(dest) + bytes, slot.pixels.get() + pos, row);
                bytes += row;
            }
            slot.delivered = h.ready;
        }
    }
    ReleaseSRWLockExclusive(&slot.lock);
    WdfRequestCompleteWithInformation(request, status, bytes);
}
class Capture
{
    Microsoft::WRL::ComPtr<ID3D11Texture2D> staging;
    UINT sw = 0, sh = 0;
    DXGI_FORMAT fmt = DXGI_FORMAT_UNKNOWN;
    Header packet{};
    bool valid = false;

  public:
    Capture()
    {
        slot.clear();
    }
    ~Capture()
    {
        slot.clear();
    }
    void submit(IDDCX_SWAPCHAIN chain, const IDDCX_METADATA &meta, ID3D11Device *device,
                ID3D11DeviceContext *context)
    {
        valid = false;
        LARGE_INTEGER acquired;
        QueryPerformanceCounter(&acquired);
        Microsoft::WRL::ComPtr<ID3D11Texture2D> src;
        if (meta.HwProtectedSurface || !meta.pSurface ||
            FAILED(meta.pSurface->QueryInterface(IID_PPV_ARGS(&src))))
        {
            slot.clear();
            return;
        }
        D3D11_TEXTURE2D_DESC desc{};
        src->GetDesc(&desc);
        const auto w = desc.Width, h = desc.Height;
        if (!w || !h || w > 3840 || h > 2160 || desc.SampleDesc.Count != 1 ||
            (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM &&
             desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM_SRGB))
        {
            slot.clear();
            return;
        }
        AcquireSRWLockShared(&slot.lock);
        bool delta = slot.header.width == w && slot.header.height == h;
        ReleaseSRWLockShared(&slot.lock);
        RECT area{0, 0, LONG(w), LONG(h)};
        if (delta && !meta.MoveRegionCount && meta.DirtyRectCount && meta.DirtyRectCount <= 64)
        {
            RECT rects[64]{};
            IDARG_IN_GETDIRTYRECTS in{64, rects};
            IDARG_OUT_GETDIRTYRECTS out{};
            if (SUCCEEDED(IddCxSwapChainGetDirtyRects(chain, &in, &out)) &&
                out.DirtyRectOutCount == meta.DirtyRectCount)
            {
                RECT bounds{LONG(w), LONG(h), 0, 0};
                for (UINT i = 0; i < out.DirtyRectOutCount; i++)
                {
                    const auto r = rects[i];
                    if (r.left < 0 || r.top < 0 || r.right > LONG(w) || r.bottom > LONG(h) ||
                        r.right <= r.left || r.bottom <= r.top)
                    {
                        bounds = area;
                        break;
                    }
                    bounds.left = std::min(bounds.left, r.left);
                    bounds.top = std::min(bounds.top, r.top);
                    bounds.right = std::max(bounds.right, r.right);
                    bounds.bottom = std::max(bounds.bottom, r.bottom);
                }
                area = bounds;
            }
        }
        const UINT x = area.left, y = area.top, rw = area.right - x, rh = area.bottom - y;
        // Reuse a high-water staging allocation as the dirty bounds fluctuate.
        if (!staging || sw < rw || sh < rh || fmt != desc.Format)
        {
            sw = w;
            sh = h;
            fmt = desc.Format;
            D3D11_TEXTURE2D_DESC d{};
            d.Width = w;
            d.Height = h;
            d.Format = fmt;
            d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
            d.Usage = D3D11_USAGE_STAGING;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            staging.Reset();
            if (FAILED(device->CreateTexture2D(&d, nullptr, &staging)))
            {
                slot.clear();
                return;
            }
        }
        D3D11_BOX box{x, y, 0, x + rw, y + rh, 1};
        context->CopySubresourceRegion(staging.Get(), 0, 0, 0, 0, src.Get(), 0, &box);
        LARGE_INTEGER freq;
        QueryPerformanceFrequency(&freq);
        packet = {0x31445044,
                  w,
                  h,
                  x,
                  y,
                  rw,
                  rh,
                  meta.PresentationFrameNumber,
                  acquired.QuadPart,
                  0,
                  freq.QuadPart,
                  LONGLONG(meta.PresentDisplayQPCTime)};
        valid = true;
    }
    // Only called after FinishedProcessingFrame. No OS swap-chain reference retained.
    void publish(ID3D11DeviceContext *context)
    {
        if (!valid)
            return;
        D3D11_MAPPED_SUBRESOURCE map{};
        if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map)))
        {
            slot.clear();
            return;
        }
        AcquireSRWLockExclusive(&slot.lock);
        if (!slot.pixels)
            slot.pixels.reset(new (std::nothrow) BYTE[MaxBytes]);
        const size_t row = packet.w * 4;
        if (slot.pixels && map.pData && map.RowPitch >= row)
        {
            for (UINT i = 0; i < packet.h; i++)
                memcpy(slot.pixels.get() + ((size_t(packet.y + i) * packet.width + packet.x) * 4),
                       static_cast<BYTE *>(map.pData) + size_t(i) * map.RowPitch, row);
            LARGE_INTEGER now;
            QueryPerformanceCounter(&now);
            packet.ready = now.QuadPart;
            // Pixel storage is already current. Retain the union of all unsent
            // damage until the reader gets a complete payload, even on retries.
            const auto &old = slot.header;
            if (old.width != packet.width || old.height != packet.height)
                slot.delivered = 0;
            if (slot.delivered && slot.delivered != old.ready)
            {
                const auto right = std::max(old.x + old.w, packet.x + packet.w);
                const auto bottom = std::max(old.y + old.h, packet.y + packet.h);
                packet.x = std::min(old.x, packet.x);
                packet.y = std::min(old.y, packet.y);
                packet.w = right - packet.x;
                packet.h = bottom - packet.y;
            }
            slot.header = packet;
        }
        else
        {
            slot.delivered = 0;
            slot.header = {};
        }
        ReleaseSRWLockExclusive(&slot.lock);
        context->Unmap(staging.Get(), 0);
    }
};
} // namespace pilot
