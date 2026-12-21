use crate::protocol::Result;
use base64::{Engine, engine::general_purpose::STANDARD};

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 280;
pub const BYTES: usize = (WIDTH * HEIGHT * 4) as usize;

#[derive(PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    data: Vec<u8>,
}
impl Frame {
    pub fn bgrx(bytes: Vec<u8>) -> Result<Self> {
        Self::sized(bytes, WIDTH, HEIGHT)
    }
    pub fn sized(mut bytes: Vec<u8>, width: u32, height: u32) -> Result<Self> {
        if width == 0
            || height == 0
            || width > 1920
            || height > 1080
            || bytes.len() != (width * height * 4) as usize
        {
            return Err("unexpected_frame");
        }
        for px in bytes.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok(Self {
            width,
            height,
            data: bytes,
        })
    }
    pub fn png(&self) -> Result<String> {
        let mut data = Vec::new();
        let mut enc = png::Encoder::new(&mut data, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_compression(png::Compression::Fast);
        {
            let mut writer = enc.write_header().map_err(|_| "png_error")?;
            writer
                .write_image_data(&self.data)
                .map_err(|_| "png_error")?;
        }
        Ok(STANDARD.encode(data))
    }
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    pub fn validate(self, frame: &Frame) -> Result<()> {
        if self.width == 0
            || self.height == 0
            || self.width > frame.width
            || self.height > frame.height
            || self.x > frame.width - self.width
            || self.y > frame.height - self.height
        {
            return Err("invalid_region");
        }
        Ok(())
    }
    fn rows(self, frame: &Frame) -> impl Iterator<Item = &[u8]> {
        (self.y..self.y + self.height).map(move |y| {
            let start = ((frame.width * y + self.x) * 4) as usize;
            &frame.data[start..start + self.width as usize * 4]
        })
    }
    pub fn differs(self, a: &Frame, b: &Frame, minimum: u32) -> Result<bool> {
        self.validate(a)?;
        self.validate(b)?;
        if minimum == 0 || minimum > self.width * self.height {
            return Err("invalid_threshold");
        }
        let mut remaining = minimum as usize;
        for (left, right) in self.rows(a).zip(self.rows(b)) {
            if left == right {
                continue;
            }
            if remaining == 1 {
                return Ok(true);
            }
            let count = left
                .chunks_exact(4)
                .zip(right.chunks_exact(4))
                .filter(|(x, y)| x != y)
                .take(remaining)
                .count();
            remaining -= count;
            if remaining == 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Frame {
    pub fn bounds(&self) -> Region {
        Region {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }
    pub fn crop(&self, region: Region) -> Result<Self> {
        region.validate(self)?;
        let mut data = Vec::with_capacity((region.width * region.height * 4) as usize);
        for row in region.rows(self) {
            data.extend_from_slice(row)
        }
        Ok(Self {
            width: region.width,
            height: region.height,
            data,
        })
    }
    pub fn same_size(&self, other: &Self) -> bool {
        (self.width, self.height) == (other.width, other.height)
    }
    pub fn allows_click(
        &self,
        current: &Self,
        x: u32,
        y: u32,
        guard: Option<Region>,
    ) -> Result<bool> {
        if !self.same_size(current) || x >= self.width || y >= self.height {
            return Ok(false);
        }
        let Some(area) = guard else {
            return Ok(self == current);
        };
        // A custom guard can include context away from the button. Protect both.
        let left = x.saturating_sub(16);
        let top = y.saturating_sub(16);
        let button = Region {
            x: left,
            y: top,
            width: (x + 17).min(self.width) - left,
            height: (y + 17).min(self.height) - top,
        };
        Ok(!area.differs(self, current, 1)? && !button.differs(self, current, 1)?)
    }
}

impl Frame {
    /// Bounded, scaled grayscale input for a single line of UI text.
    pub fn text_image(&self, region: Region) -> Result<Vec<u8>> {
        region.validate(self)?;
        if region.width > 1024 || region.height > 128 {
            return Err("ocr_region_too_large");
        }
        let mut data =
            format!("P5\n{} {}\n255\n", region.width * 3, region.height * 3).into_bytes();
        for row in region.rows(self) {
            let start = data.len();
            for pixel in row.chunks_exact(4) {
                let gray =
                    (77 * pixel[0] as u32 + 150 * pixel[1] as u32 + 29 * pixel[2] as u32) >> 8;
                data.extend_from_slice(&[gray as u8; 3]);
            }
            let end = data.len();
            data.extend_from_within(start..end);
            data.extend_from_within(start..end);
        }
        Ok(data)
    }
}

impl Frame {
    pub fn enlarged(&self, scale: u32) -> Result<Self> {
        if !(1..=4).contains(&scale) || self.width * scale > 1920 || self.height * scale > 1080 {
            return Err("unsupported_scale");
        }
        let mut data = Vec::with_capacity(self.data.len() * (scale * scale) as usize);
        for row in self.bounds().rows(self) {
            let start = data.len();
            for pixel in row.chunks_exact(4) {
                for _ in 0..scale {
                    data.extend_from_slice(pixel)
                }
            }
            let end = data.len();
            for _ in 1..scale {
                data.extend_from_within(start..end)
            }
        }
        Ok(Self {
            width: self.width * scale,
            height: self.height * scale,
            data,
        })
    }
}
