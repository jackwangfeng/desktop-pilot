// Keep the DXGI reference clean. Composite only onto the outgoing worker
// buffer. Native DrawIconEx also handles monochrome AND/XOR cursors.
use super::{Cursor, Dib, Display, Dpi, Result, convert};

#[derive(Default)]
pub(super) struct Stamp {
    tile: Option<(usize, usize, Dib)>,
}

impl Stamp {
    pub(super) fn paint(&mut self, display: Display, rgb: &mut [u8]) -> Result<Option<[i32; 4]>> {
        let _dpi = Dpi::enter()?;
        let Some(cursor) = Cursor::current().and_then(Cursor::shape) else {
            return Ok(None);
        };
        let (w, h) = display.size;
        let x = cursor.pos.x.saturating_sub(display.origin.0);
        let y = cursor.pos.y.saturating_sub(display.origin.1);
        if !(0..w).contains(&x) || !(0..h).contains(&y) {
            return Ok(None);
        }
        let (left, top) = (x - cursor.hx, y - cursor.hy);
        self.draw(&cursor, rgb, w, h, left, top)?;
        Ok(Some([
            left.max(0),
            top.max(0),
            (left + cursor.w).min(w),
            (top + cursor.h).min(h),
        ]))
    }

    fn draw(
        &mut self,
        cursor: &Cursor,
        rgb: &mut [u8],
        w: i32,
        h: i32,
        x: i32,
        y: i32,
    ) -> Result<()> {
        let left = x.max(0);
        let top = y.max(0);
        let width = ((x + cursor.w).min(w) - left) as usize;
        let height = ((y + cursor.h).min(h) - top) as usize;
        if self
            .tile
            .as_ref()
            .is_none_or(|(a, b, _)| (*a, *b) != (width, height))
        {
            self.tile = Some((width, height, Dib::new(width as i32, height as i32, 0)?));
        }
        let dib = &mut self.tile.as_mut().unwrap().2;
        let start = (top * w + left) as usize * 3;
        let stride = w as usize * 3;
        // SAFETY: tile has exactly width * height BGRA pixels, is owned by
        // this thread, and each previous GDI draw was flushed by Dib::read.
        let pixels = unsafe { std::slice::from_raw_parts_mut(dib.pixels, dib.len) };
        for (row, dst) in pixels.chunks_exact_mut(width * 4).enumerate() {
            let i = start + row * stride;
            for (a, b) in rgb[i..i + width * 3]
                .chunks_exact(3)
                .zip(dst.chunks_exact_mut(4))
            {
                b.copy_from_slice(&[a[2], a[1], a[0], 255]);
            }
        }
        cursor.draw(dib, x - left, y - top, cursor.w, cursor.h)?;
        for (row, src) in dib.read()?.chunks_exact(width * 4).enumerate() {
            let i = start + row * stride;
            convert(src, &mut rgb[i..i + width * 3]);
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn cursor_tile_matches_full_surface_at_edges() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CURSORINFO, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, LoadCursorW,
    };
    let mut stamp = Stamp::default();
    let (w, h) = (119, 77);
    for id in [IDC_ARROW, IDC_IBEAM, IDC_CROSS, IDC_HAND] {
        // SAFETY: the shared system resource lives throughout the test.
        let handle = unsafe { LoadCursorW(None, id) }.unwrap();
        let c = Cursor::shape(CURSORINFO {
            hCursor: handle,
            ..Default::default()
        })
        .unwrap();
        for (x, y) in [
            (0, 0),
            (w - 1, 0),
            (0, h - 1),
            (w - 1, h - 1),
            (53, 29),
            (51, 32),
        ] {
            let mut full = Dib::new(w, h, 0).unwrap();
            // SAFETY: a new uniquely owned DIB with no pending draws.
            let px = unsafe { std::slice::from_raw_parts_mut(full.pixels, full.len) };
            for (i, p) in px.chunks_exact_mut(4).enumerate() {
                p.copy_from_slice(&[i as u8, (i / 13) as u8, (i / 37) as u8, 255]);
            }
            let mut got = vec![0; (w * h * 3) as usize];
            convert(px, &mut got);
            let mut expected = got.clone();
            c.draw(&mut full, x - c.hx, y - c.hy, c.w, c.h).unwrap();
            convert(full.read().unwrap(), &mut expected);
            stamp.draw(&c, &mut got, w, h, x - c.hx, y - c.hy).unwrap();
            assert!(got == expected, "cursor mismatch at {x},{y}");
        }
    }
}
