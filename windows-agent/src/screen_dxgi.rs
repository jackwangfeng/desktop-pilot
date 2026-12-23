//! One duplication per viewer thread, pinned to the selected monitor.
//! Unsupported adapters, rotated desktops and lost devices fall back to GDI.
use super::{Dib, Display};
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::Interface,
};

pub(super) struct Duplication {
    output: IDXGIOutputDuplication,
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    pub pixels: Option<Dib>,
    size: (i32, i32),
    pub(super) system_memory: bool,
    ready: bool,
    masked: bool,
    pub(super) damage: Option<RECT>,
}

impl Duplication {
    pub fn open(display: Display) -> Option<Self> {
        let (w, h) = display.size;
        if !(1..=3840).contains(&w) || !(1..=2160).contains(&h) {
            return None;
        }
        // SAFETY: windows-rs owns each COM reference. Only use outputs on the
        // same adapter as the device, with matching physical screen geometry.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for i in 0..32 {
                let adapter = factory.EnumAdapters1(i).ok()?;
                for j in 0..32 {
                    let Ok(output) = adapter.EnumOutputs(j) else {
                        break;
                    };
                    let desc = output.GetDesc().ok()?;
                    let rect = desc.DesktopCoordinates;
                    if desc.Monitor.0 as isize != display.handle
                        || !desc.AttachedToDesktop.as_bool()
                        || (rect.left, rect.top) != display.origin
                        || (rect.right - rect.left, rect.bottom - rect.top) != display.size
                    {
                        continue;
                    }
                    if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
                        return None;
                    }
                    let (mut device, mut context) = (None, None);
                    D3D11CreateDevice(
                        &adapter.cast::<IDXGIAdapter>().ok()?,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                    .ok()?;
                    let device = device?;
                    let output = output
                        .cast::<IDXGIOutput1>()
                        .ok()?
                        .DuplicateOutput(&device)
                        .ok()?;
                    let mode = output.GetDesc().ModeDesc;
                    if mode.Width != w as u32
                        || mode.Height != h as u32
                        || mode.Format != DXGI_FORMAT_B8G8R8A8_UNORM
                    {
                        return None;
                    }
                    let mut staging = None;
                    device
                        .CreateTexture2D(
                            &D3D11_TEXTURE2D_DESC {
                                Width: mode.Width,
                                Height: mode.Height,
                                Format: mode.Format,
                                MipLevels: 1,
                                ArraySize: 1,
                                SampleDesc: DXGI_SAMPLE_DESC {
                                    Count: 1,
                                    Quality: 0,
                                },
                                Usage: D3D11_USAGE_STAGING,
                                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                                ..Default::default()
                            },
                            None,
                            Some(&mut staging),
                        )
                        .ok()?;
                    return Some(Self {
                        context: context?,
                        staging: staging?,
                        pixels: None,
                        size: (w, h),
                        system_memory: output.GetDesc().DesktopImageInSystemMemory.as_bool(),
                        output,
                        ready: false,
                        masked: false,
                        damage: None,
                    });
                }
            }
        }
        None
    }

    // Some(false) means DXGI confirms no new presentation. Never reuse
    // cached pixels after an actual acquisition or device error.
    // Some virtual display drivers initially report a pointer-only frame
    // or a black staging surface before the desktop has been presented.
    // Retry within one small budget, then use the ordinary GDI path.
    pub fn update(&mut self, wait: bool, mut rgb: Option<&mut [u8]>, cached: bool) -> Option<bool> {
        for _ in 0..3 {
            let first = !self.ready;
            let (changed, mapped) =
                self.acquire(wait, cached && rgb.is_some(), rgb.as_deref_mut())?;
            if !changed && first {
                continue;
            }
            if changed || !cached {
                let blank = match mapped {
                    Some(blank) => blank,
                    None => self.read(rgb.as_deref_mut(), first)?,
                };
                if blank && !self.masked {
                    self.ready = false;
                    continue;
                }
            }
            return Some(changed);
        }
        None
    }

    /// One GPU copy per frame. Bound both dirty and move destinations;
    /// the current texture already contains the final moved pixels.
    /// Treat missing, oversized or inconsistent metadata as a full frame.
    fn bounds(&self, bytes: u32) -> Option<RECT> {
        let mut dirty = [RECT::default(); 128];
        let mut moves = [DXGI_OUTDUPL_MOVE_RECT::default(); 64];
        if bytes == 0 || bytes as usize > size_of_val(&dirty) + size_of_val(&moves) {
            return None;
        }
        let (mut d, mut m) = (0, 0);
        // SAFETY: Output owns a frame, byte capacities exactly match the
        // initialized arrays. MORE_DATA or any error falls back to full.
        unsafe {
            self.output
                .GetFrameDirtyRects(size_of_val(&dirty) as u32, dirty.as_mut_ptr(), &mut d)
                .ok()?;
            self.output
                .GetFrameMoveRects(size_of_val(&moves) as u32, moves.as_mut_ptr(), &mut m)
                .ok()?;
        }
        if d.checked_add(m)? != bytes
            || !(d as usize).is_multiple_of(size_of::<RECT>())
            || !(m as usize).is_multiple_of(size_of::<DXGI_OUTDUPL_MOVE_RECT>())
        {
            return None;
        }
        let dirty = dirty.get(..d as usize / size_of::<RECT>())?;
        let moves = moves.get(..m as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>())?;
        damage_bounds(
            self.size,
            dirty
                .iter()
                .copied()
                .chain(moves.iter().map(|r| r.DestinationRect)),
        )
    }

    fn acquire(
        &mut self,
        wait: bool,
        partial: bool,
        rgb: Option<&mut [u8]>,
    ) -> Option<(bool, Option<bool>)> {
        self.damage = None;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: no other thread accesses the immediate context. Release
        // every acquired frame, including on map/cast failures.
        unsafe {
            if let Err(err) = self.output.AcquireNextFrame(
                if !self.ready {
                    20
                } else if wait {
                    16
                } else {
                    0
                },
                &mut info,
                &mut resource,
            ) {
                return (err.code() == DXGI_ERROR_WAIT_TIMEOUT).then_some((false, None));
            }
            let result = (|| {
                if info.LastPresentTime == 0 && !info.ProtectedContentMaskedOut.as_bool() {
                    return Some((false, None));
                }
                let texture = resource?.cast::<ID3D11Texture2D>().ok()?;
                let masked = info.ProtectedContentMaskedOut.as_bool();
                if partial && self.ready && !self.masked && !masked {
                    self.damage = self.bounds(info.TotalMetadataBufferSize);
                }
                self.masked = masked;
                // Software adapters can expose the desktop directly. Map only
                // while the frame is held, and fall back to staging if unsupported.
                if self.system_memory
                    && let Some(dst) = rgb
                {
                    if let Ok(surface) = self.output.MapDesktopSurface() {
                        let result = self.copy_rows(
                            surface.pBits,
                            surface.Pitch.max(0) as usize,
                            Some(dst),
                            !self.ready,
                        );
                        self.output.UnMapDesktopSurface().ok()?;
                        return result.map(|blank| (true, Some(blank)));
                    }
                    self.system_memory = false;
                }
                if let Some(rect) = self.damage {
                    let region = D3D11_BOX {
                        left: rect.left as u32,
                        top: rect.top as u32,
                        right: rect.right as u32,
                        bottom: rect.bottom as u32,
                        front: 0,
                        back: 1,
                    };
                    self.context.CopySubresourceRegion(
                        &self.staging,
                        0,
                        region.left,
                        region.top,
                        0,
                        &texture,
                        0,
                        Some(&region),
                    );
                } else {
                    self.context.CopyResource(&self.staging, &texture);
                }
                Some((true, None))
            })();
            self.output.ReleaseFrame().ok()?;
            self.ready = result.is_some_and(|(changed, _)| changed || self.ready);
            result
        }
    }

    /// Native control can convert the mapped staging rows directly. Only
    /// scaling and cursor compositing need a separate GDI bitmap.
    fn read(&mut self, rgb: Option<&mut [u8]>, first: bool) -> Option<bool> {
        let (w, h) = self.size;
        if rgb.is_none() && self.pixels.is_none() {
            self.pixels = Some(Dib::new(w, h, 0).ok()?);
        }
        // SAFETY: the staging texture has the exact size and format checked
        // at creation. Only access the active bytes of each padded GPU row.
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .ok()?;
            let result = self.copy_rows(mapped.pData.cast(), mapped.RowPitch as usize, rgb, first);
            self.context.Unmap(&self.staging, 0);
            result
        }
    }

    // SAFETY: source is a live map for the validated BGRA output, with h rows.
    unsafe fn copy_rows(
        &mut self,
        source: *const u8,
        pitch: usize,
        rgb: Option<&mut [u8]>,
        first: bool,
    ) -> Option<bool> {
        let (w, h) = self.size;
        let row = w as usize * 4;
        unsafe {
            let valid = !source.is_null() && pitch >= row;
            let mut blank = first;
            if valid {
                if first {
                    blank = (0..h as usize).all(|y| {
                        std::slice::from_raw_parts(source.add(y * pitch), row)
                            .chunks_exact(4)
                            .all(|px| px[..3] == [0, 0, 0])
                    });
                }
                if let Some(rgb) = rgb {
                    let area = self.damage.unwrap_or(RECT {
                        left: 0,
                        top: 0,
                        right: w,
                        bottom: h,
                    });
                    let x = area.left as usize;
                    let count = (area.right - area.left) as usize;
                    for y in area.top as usize..area.bottom as usize {
                        let offset = (y * w as usize + x) * 3;
                        super::convert(
                            std::slice::from_raw_parts(source.add(y * pitch + x * 4), count * 4),
                            &mut rgb[offset..offset + count * 3],
                        );
                    }
                } else if let Some(dib) = &mut self.pixels {
                    for y in 0..h as usize {
                        std::ptr::copy_nonoverlapping(
                            source.add(y * pitch),
                            dib.pixels.add(y * row),
                            row,
                        );
                    }
                }
            }
            valid.then_some(blank)
        }
    }
}

fn damage_bounds((w, h): (i32, i32), rects: impl Iterator<Item = RECT>) -> Option<RECT> {
    let mut area = RECT {
        left: w,
        top: h,
        right: 0,
        bottom: 0,
    };
    for r in rects {
        if r.left < 0
            || r.top < 0
            || r.right > w
            || r.bottom > h
            || r.left >= r.right
            || r.top >= r.bottom
        {
            return None;
        }
        area.left = area.left.min(r.left);
        area.top = area.top.min(r.top);
        area.right = area.right.max(r.right);
        area.bottom = area.bottom.max(r.bottom);
    }
    // Avoid partial-copy overhead for large damage.
    (area.left < area.right && (area.right - area.left) * (area.bottom - area.top) * 4 < w * h * 3)
        .then_some(area)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damage_is_bounded_and_all_or_nothing() {
        let r = RECT {
            left: 120,
            top: 10,
            right: 140,
            bottom: 90,
        };
        let s = RECT {
            left: 11,
            top: 70,
            right: 20,
            bottom: 99,
        };
        let bounds = |rs: &[RECT]| damage_bounds((1920, 1080), rs.iter().copied());
        assert_eq!(
            bounds(&[r, s]),
            Some(RECT {
                left: 11,
                top: 10,
                right: 140,
                bottom: 99
            })
        );
        assert_eq!(bounds(&[]), None);
        for invalid in [
            RECT { left: -1, ..r },
            RECT { right: 1921, ..r },
            RECT { bottom: 9, ..r },
            RECT {
                bottom: 1080,
                right: 1920,
                ..r
            },
        ] {
            assert_eq!(bounds(&[r, invalid]), None);
        }
    }
}
