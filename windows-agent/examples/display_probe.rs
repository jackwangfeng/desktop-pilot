//! Run in the interactive Windows session. No frame acquisition or mode changes.
#[cfg(not(windows))]
fn main() {
    eprintln!("This probe requires Windows.");
}

#[cfg(windows)]
fn main() -> Result<(), String> {
    use serde_json::json;
    use windows::Win32::{
        Devices::Display::*,
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HMODULE, LUID},
        Graphics::{Direct3D::*, Direct3D11::*, Dxgi::*},
    };
    fn id(luid: LUID) -> String {
        format!("{:08x}{:08x}", luid.HighPart, luid.LowPart)
    }
    fn wide(s: &[u16]) -> String {
        String::from_utf16_lossy(s.split(|c| *c == 0).next().unwrap_or_default())
    }

    // SAFETY: buffers are sized by Windows, zeroed, and kept alive through
    // each call. Retry a changing topology rather than reporting stale paths.
    unsafe {
        let mut adapters = Vec::new();
        let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| e.to_string())?;
        for index in 0.. {
            let a = match factory.EnumAdapters1(index) {
                Ok(a) => a,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e.to_string()),
            };
            let d = a.GetDesc1().map_err(|e| e.to_string())?;
            let (mut device, mut level) = (None, D3D_FEATURE_LEVEL::default());
            let created = D3D11CreateDevice(
                &a,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                None,
            );
            let mut outputs = Vec::new();
            for j in 0.. {
                let o = match a.EnumOutputs(j) {
                    Ok(o) => o,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(e) => return Err(e.to_string()),
                };
                let desc = o.GetDesc().map_err(|e| e.to_string())?;
                let r = desc.DesktopCoordinates;
                outputs.push(json!({"name":wide(&desc.DeviceName),"attached":desc.AttachedToDesktop.as_bool(),"size":[r.right-r.left,r.bottom-r.top]}));
            }
            let bench = if std::env::args().any(|s| s == "--bench")
                && outputs.iter().any(|o| o["attached"] == true)
            {
                device.as_ref().map(readback).transpose()?
            } else {
                None
            };
            adapters.push(json!({
                "name":wide(&d.Description),"id":id(d.AdapterLuid),
                "dxgiSoftwareFlag":d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 !=0,
                "d3d11":created.is_ok(),"featureLevel":format!("{:#x}",level.0),
                "outputs":outputs,"synthetic1440p":bench
            }));
        }
        for _ in 0..4 {
            let (mut n, mut m) = (0, 0);
            let status = GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut m);
            if status != ERROR_SUCCESS {
                return Err(format!("GetDisplayConfigBufferSizes {status:?}"));
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
            let status = QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut n,
                paths.as_mut_ptr(),
                &mut m,
                modes.as_mut_ptr(),
                None,
            );
            if status == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if status != ERROR_SUCCESS {
                return Err(format!("QueryDisplayConfig {status:?}"));
            }
            let mut active = Vec::new();
            for p in &paths[..n as usize] {
                let t = p.targetInfo;
                let r = t.refreshRate;
                let kind = match t.outputTechnology {
                    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL => "indirect_virtual",
                    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED => "indirect_wired",
                    _ => "other",
                };
                active.push(json!({
                    "sourceAdapter":id(p.sourceInfo.adapterId),"source":p.sourceInfo.id,
                    "targetAdapter":id(t.adapterId),"target":t.id,"type":kind,
                    "technology":t.outputTechnology.0,"reportedHz":[r.Numerator,r.Denominator]
                }));
            }
            println!("{}", json!({"adapters":adapters,"paths":active}));
            return Ok(());
        }
    }
    Err("Display topology changed repeatedly".into())
}

// A lower-level cost probe only. No compositor, IDD, cross-process handoff or encoder.
#[cfg(windows)]
fn readback(
    device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    use std::time::Instant;
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};
    const ROW: usize = 2560 * 4;
    const HEIGHT: usize = 1440;
    fn stats(mut samples: Vec<u64>) -> serde_json::Value {
        samples.sort_unstable();
        json!({"medianUs": samples[samples.len()/2], "p95Us":samples[(95*samples.len()).div_ceil(100)-1]})
    }
    let mut results = json!({});
    let mut textures = Vec::new();
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: 2560,
        Height: HEIGHT as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    // SAFETY: initialized sources have exactly HEIGHT full BGRA rows.
    // Only read mapped bytes within RowPitch, and unmap before reuse.
    unsafe {
        let ctx = device.GetImmediateContext().map_err(|e| e.to_string())?;
        for seed in [39u8, 181] {
            let pixels: Vec<_> = (0..ROW * HEIGHT)
                .map(|i| ((i ^ (i / ROW)) as u8).wrapping_add(seed))
                .collect();
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: ROW as u32,
                SysMemSlicePitch: 0,
            };
            let mut src = None;
            device
                .CreateTexture2D(&desc, Some(&init), Some(&mut src))
                .map_err(|e| e.to_string())?;
            textures.push((src.ok_or("missing texture")?, pixels));
        }
        for (label, width, height) in [("full", 2560, 1440), ("region", 640, 480)] {
            desc.Width = width;
            desc.Height = height;
            let stride = width as usize * 4;
            let mut dst = vec![0u8; stride * height as usize];
            let mut maps = Vec::new();
            let mut totals = Vec::new();
            desc.BindFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .map_err(|e| e.to_string())?;
            let staging = staging.ok_or("missing staging")?;
            for i in 0..111 {
                let (src, expected) = &textures[i % 2];
                let mut data = D3D11_MAPPED_SUBRESOURCE::default();
                let start = Instant::now();
                if stride == ROW {
                    ctx.CopyResource(&staging, src);
                } else {
                    let region = D3D11_BOX {
                        right: width,
                        bottom: height,
                        back: 1,
                        ..Default::default()
                    };
                    ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, src, 0, Some(&region));
                }
                ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut data))
                    .map_err(|e| e.to_string())?;
                let ready = start.elapsed();
                let pitch = data.RowPitch as usize;
                if data.pData.is_null() || pitch < stride {
                    ctx.Unmap(&staging, 0);
                    return Err("invalid texture layout".into());
                }
                for (y, line) in dst.chunks_exact_mut(stride).enumerate() {
                    std::ptr::copy_nonoverlapping(
                        data.pData.cast::<u8>().add(y * pitch),
                        line.as_mut_ptr(),
                        stride,
                    );
                }
                ctx.Unmap(&staging, 0);
                let total = start.elapsed();
                if !dst
                    .chunks_exact(stride)
                    .zip(expected.chunks_exact(ROW))
                    .all(|(a, b)| a == &b[..stride])
                {
                    return Err("readback mismatch".into());
                }
                if i >= 10 {
                    maps.push(ready.as_micros() as u64);
                    totals.push(total.as_micros() as u64);
                }
            }
            results[label] = json!({"width":width,"height":height,"samples":maps.len(),"copyToMap":stats(maps),"includingCpuCopy":stats(totals)});
        }
    }
    Ok(results)
}
