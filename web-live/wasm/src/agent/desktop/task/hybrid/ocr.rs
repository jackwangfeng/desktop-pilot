//! Local OCR of an authorized crop. Only unique phrases grounded in the
//! original goal can become named actions. Never pass a transcript to the model.
use super::*;
use std::process::{Command, Stdio};

#[derive(Debug)]
struct Word {
    text: String,
    line: [u32; 3],
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
    confidence: f32,
}
fn words(tsv: &str, width: u32, height: u32) -> Vec<Word> {
    tsv.lines()
        .filter_map(|row| {
            let cols: Vec<_> = row.splitn(12, '\t').collect();
            if cols.len() != 12 || cols[0] != "5" {
                return None;
            }
            let n = |i: usize| cols[i].parse::<u32>().ok();
            let (left, top, w, h) = (n(6)?, n(7)?, n(8)?, n(9)?);
            let (right, bottom) = (left.checked_add(w)?, top.checked_add(h)?);
            let text = cols[11].trim();
            if right > width || bottom > height || w == 0 || h == 0 || !valid(text) {
                return None;
            }
            Some(Word {
                text: text.into(),
                line: [n(2)?, n(3)?, n(4)?],
                left,
                top,
                right,
                bottom,
                confidence: cols[10].parse().ok()?,
            })
        })
        .collect()
}
fn recognize(image: &Crop, light: bool) -> Result<Vec<Word>> {
    recognize_mode(image, light, "11")
}
fn recognize_mode(image: &Crop, light: bool, mode: &str) -> Result<Vec<Word>> {
    let bytes = STANDARD.decode(&image.png).map_err(|_| "invalid_png")?;
    let mut child = Command::new("/usr/bin/timeout")
        .args([
            "6",
            "/usr/bin/tesseract",
            "stdin",
            "stdout",
            "-l",
            "chi_sim+eng",
            "--psm",
            mode,
            "tsv",
        ])
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "ocr_unavailable")?;
    let written = child
        .stdin
        .take()
        .ok_or("ocr_unavailable")?
        .write_all(&bytes);
    let out = child.wait_with_output().map_err(|_| "ocr_unavailable")?;
    if written.is_err() || !out.status.success() {
        return Err("ocr_unavailable");
    }
    let mut tokens = words(
        &String::from_utf8_lossy(&out.stdout),
        image.width,
        image.height,
    );
    if light {
        for token in &mut tokens {
            token.line[0] |= 1 << 31;
        }
    }
    Ok(tokens)
}

#[derive(Default)]
pub(in crate::agent::desktop::task) struct Scan {
    tokens: Vec<Word>,
    pub(in crate::agent::desktop::task) passes: usize,
}
impl Scan {
    pub(in crate::agent::desktop::task) fn notification(
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<Self> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|_| "invalid_png")?;
        writer.write_image_data(rgba).map_err(|_| "invalid_png")?;
        writer.finish().map_err(|_| "invalid_png")?;
        let image = Crop {
            png: STANDARD.encode(bytes),
            rect: [0, 0, w, h],
            width: w,
            height: h,
            has_detail: true,
            hints: vec![],
        };
        // A small changed block often contains one message on a filled background.
        Ok(Self {
            tokens: recognize_mode(&image, false, "6")?,
            passes: 1,
        })
    }

    pub(in crate::agent::desktop::task) fn lines(&self) -> impl Iterator<Item = String> + '_ {
        self.tokens
            .chunk_by(|a, b| a.line == b.line)
            .map(|line| line.iter().map(|w| w.text.as_str()).collect())
    }

    pub(in crate::agent::desktop::task) fn read(
        s: &Value,
        rect: [u32; 4],
        targets: bool,
    ) -> Result<Self> {
        let image = Crop::render(s, rect, true)?;
        let mut tokens = recognize(&image, false)?;
        let mut passes = 1;
        // A second high-contrast pass recovers light lettering on filled buttons.
        if targets && let Ok(mut other) = recognize(&Crop::light(s, rect)?, true) {
            passes += 1;
            tokens.append(&mut other);
        }
        Ok(Self { tokens, passes })
    }
    // Only text is returned. Scaled boxes cannot be used as click coordinates.
    pub(in crate::agent::desktop::task) fn small_print(
        s: &Value,
        rect: [u32; 4],
    ) -> Result<Vec<String>> {
        let tokens = recognize(&Self::enlarged(s, rect, false)?, false)?;
        let scan = Self { tokens, passes: 1 };
        Ok(scan.lines().collect())
    }
    fn enlarged(s: &Value, rect: [u32; 4], contrast: bool) -> Result<Crop> {
        let mut crop = Crop::render(s, rect, true)?;
        let raw = STANDARD.decode(&crop.png).map_err(|_| "invalid_png")?;
        let mut reader = png::Decoder::new(io::Cursor::new(raw))
            .read_info()
            .map_err(|_| "invalid_png")?;
        let mut pixels = vec![0; reader.output_buffer_size().ok_or("invalid_png")?];
        reader.next_frame(&mut pixels).map_err(|_| "invalid_png")?;
        let mut gray = Vec::with_capacity((crop.width * crop.height * 4) as usize);
        for row in pixels.chunks_exact(crop.width as usize * 3) {
            let first = gray.len();
            for rgb in row.chunks_exact(3) {
                let y = (u16::from(rgb[0]) + 2 * u16::from(rgb[1]) + u16::from(rgb[2])) / 4;
                let v = if contrast {
                    (y.saturating_sub(192) * 4).min(255) as u8
                } else {
                    y as u8
                };
                gray.extend_from_slice(&[v, v]);
            }
            gray.extend_from_within(first..);
        }
        crop.width *= 2;
        crop.height *= 2;
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, crop.width, crop.height);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder
            .write_header()
            .and_then(|mut w| {
                w.write_image_data(&gray)?;
                w.finish()
            })
            .map_err(|_| "encode_failed")?;
        crop.png = STANDARD.encode(bytes);
        Ok(crop)
    }
    // A light placeholder can disappear when segmented with dark page text.
    // Keep the same scope, and merge all passes before deciding uniqueness.
    pub(in crate::agent::desktop::task) fn enhance(
        &mut self,
        s: &Value,
        rect: [u32; 4],
    ) -> Result<()> {
        let crop = Self::enlarged(s, rect, true)?;
        let mut extra = recognize(&crop, true)?;
        for word in &mut extra {
            word.line[0] |= 1 << 30;
            word.left /= 2;
            word.top /= 2;
            word.right = word.right.div_ceil(2);
            word.bottom = word.bottom.div_ceil(2);
        }
        self.tokens.extend(extra);
        self.passes += 1;
        Ok(())
    }
    pub(in crate::agent::desktop::task) fn receipt(&self, text: &str) -> Result<Option<String>> {
        let wanted: String = text.split_whitespace().collect();
        let count = self
            .tokens
            .chunk_by(|a, b| a.line == b.line)
            .filter(|line| line[0].line[0] & (1 << 31) == 0)
            .map(|line| {
                line.iter()
                    .map(|w| w.text.as_str())
                    .collect::<String>()
                    .matches(&wanted)
                    .count()
            })
            .sum::<usize>();
        match count {
            0 => Ok(None),
            1 => Ok(Some(text.into())),
            _ => Err("ambiguous_receipt"),
        }
    }
    fn candidates(&self, goal: &str) -> Vec<(String, u32, u32)> {
        let mut found: Vec<(String, u32, u32, bool)> = vec![];
        for (i, first) in self.tokens.iter().enumerate() {
            let mut phrase = String::new();
            let mut confidence = 0.;
            let mut minimum = 100f32;
            let mut last = first;
            for (j, w) in self.tokens[i..].iter().take(10).enumerate() {
                if w.line != first.line
                    || (j > 0
                        && (w.left < last.left
                            || w.left.saturating_sub(last.right)
                                > (w.bottom - w.top).max(last.bottom - last.top)
                            || w.top >= last.bottom
                            || w.bottom <= last.top))
                {
                    break;
                }
                let part = w.text.trim_matches(['“', '”', '‘', '’', '"']);
                if part.is_empty() {
                    break;
                }
                if phrase
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
                    && part.starts_with(|c: char| c.is_ascii_alphanumeric())
                {
                    phrase.push(' ');
                }
                phrase.push_str(part);
                if phrase.len() > 96 {
                    break;
                }
                confidence += w.confidence;
                minimum = minimum.min(w.confidence);
                last = w;
                if phrase.chars().filter(|c| c.is_alphabetic()).count() < 2
                    || !goal.contains(&phrase)
                {
                    continue;
                }
                let x = (first.left + w.right) / 2;
                let y = (first.top + first.bottom + w.top + w.bottom) / 4;
                let tol = ((first.bottom - first.top) / 2).max(3);
                let reliable = minimum >= 55. && confidence / (j + 1) as f32 >= 72.;
                if let Some(existing) = found.iter_mut().find(|(n, px, py, _)| {
                    *n == phrase && px.abs_diff(x) <= tol && py.abs_diff(y) <= tol
                }) {
                    existing.3 |= reliable;
                } else {
                    found.push((phrase.clone(), x, y, reliable));
                }
                if found.len() > 256 {
                    return vec![];
                }
            }
        }
        found
            .iter()
            .filter(|(name, _, _, ok)| {
                *ok && found.iter().filter(|(n, ..)| n == name).count() == 1
                    && !found
                        .iter()
                        .any(|(longer, ..)| longer != name && longer.contains(name))
            })
            .map(|(name, x, y, ..)| (name.clone(), *x, *y))
            .collect()
    }
    pub(in crate::agent::desktop::task) fn locate(
        &self,
        text: &str,
        [l, t, w, h]: [u32; 4],
    ) -> Result<[u32; 2]> {
        let (_, x, y) = self
            .candidates(text)
            .into_iter()
            .find(|(n, ..)| n == text)
            .ok_or("text_not_unique_or_missing")?;
        let (width, height) = Crop::ocr_size(w, h);
        Ok([l + center(x, w, width), t + center(y, h, height)])
    }
    pub(in crate::agent::desktop::task) fn offer(
        &self,
        p: &Profile,
        plan: &mut Plan,
        done: &[String],
    ) -> Result<usize> {
        let Some(rect) = p.hybrid.as_ref().and_then(|h| h.region) else {
            return Ok(0);
        };
        let [l, t, w, h] = rect;
        let (width, height) = Crop::ocr_size(w, h);
        let mut added = 0;
        for (label, x, y) in self.candidates(&p.goal) {
            let name = format!("OCR: {label}");
            if added >= 24 || plan.choices.len() >= 125 {
                break;
            }
            if done.contains(&name)
                || done.contains(&label)
                || plan.choices.iter().any(|(n, ..)| *n == label || *n == name)
            {
                continue;
            }
            if p.hybrid
                .as_ref()
                .is_some_and(|h| h.bound_fill && h.type_text)
            {
                let field = format!("Fill: {label}");
                if !done.contains(&field) && !plan.choices.iter().any(|(n, ..)| *n == field) {
                    plan.add(
                        field,
                        json!({"action":"fill_field","label":label,"region":rect}),
                    )?;
                }
            }
            plan.add(
                name,
                json!({"action":"click","x":l+center(x,w,width),"y":t+center(y,h,height)}),
            )?;
            added += 1;
        }
        if added > 0 && !plan.grant.invoke.iter().any(|v| v == INSPECT) {
            plan.add(INSPECT.into(), json!({"action":"inspect"}))?;
        }
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scan(rows: &[(u32, u32, &str, u32)]) -> Scan {
        let raw = rows
            .iter()
            .map(|(x, y, text, confidence)| {
                format!("5\t1\t1\t1\t1\t1\t{x}\t{y}\t40\t20\t{confidence}\t{text}\n")
            })
            .collect::<String>();
        Scan {
            tokens: words(&raw, 600, 300),
            passes: 1,
        }
    }
    #[test]
    fn join_neighbours_ignore_noise_and_unrequested_labels() {
        let s = scan(&[
            (2, 10, "目录", 96),
            (100, 10, "“保存", 80),
            (142, 10, "草稿", 92),
            (250, 10, "发送", 98),
        ]);
        assert_eq!(
            s.candidates("请保存草稿"),
            vec![("保存草稿".into(), 141, 20)]
        );
        assert!(s.candidates("请退出").is_empty());
        let rect = [90, 100, 600, 300];
        assert_eq!(s.locate("保存草稿", rect), Ok([231, 120]));
        assert_eq!(
            s.locate("保存草稿箱", rect),
            Err("text_not_unique_or_missing")
        );
        let duplicate = scan(&[(20, 10, "保存", 98), (200, 10, "保存", 97)]);
        assert_eq!(
            duplicate.locate("保存", rect),
            Err("text_not_unique_or_missing")
        );
    }
    #[test]
    fn field_is_bound_to_requested_text_and_effective_area() {
        let mut p:Profile=serde_json::from_value(json!({"goal":"City Paris","model":"test","port":1,"request_id":"fill-test","hybrid":{"browser":true,"type_text":true,"region":[30,30,200,100]},"expect":{"screen":"Done"}})).unwrap();
        p.hybrid.as_mut().unwrap().bind_browser(&json!({"foreground_app":"browser","width":300,"height":200,"browser_region":[40,10,200,150],"browser_fill":true})).unwrap();
        let mut plan = Plan {
            obs: Observation::default(),
            grant: Grant::default(),
            choices: vec![],
            visual: Some(AUTO),
        };
        let found = scan(&[(12, 10, "City", 99)]);
        found.offer(&p, &mut plan, &[]).unwrap();
        let action = Action::SetText {
            name: "Fill: City".into(),
            value: "Paris".into(),
        };
        assert_eq!(
            plan.event(&action, &p.goal).unwrap().1,
            json!({"action":"fill_field","label":"City","region":[40,30,190,100],"value":"Paris"})
        );
        assert!(plan.event(&action, "City").is_err());
    }
    #[test]
    fn native_first_and_project_to_crop() {
        let p: Profile = serde_json::from_value(json!({
            "goal":"Choose Save or Cancel","model":"test","port":1,"request_id":"ocr-test",
            "hybrid":{"anchor":"Workspace","controls":true,"region":[20,30,200,100]},
            "expect":{"label_prefix":"Done"}
        }))
        .unwrap();
        let mut plan = Plan {
            obs: Observation::default(),
            grant: Grant::default(),
            choices: vec![],
            visual: Some(AUTO),
        };
        plan.add("Save".into(), json!({"action":"invoke","id":"c1"}))
            .unwrap();
        let found = scan(&[(10, 10, "Save", 99), (100, 20, "Cancel", 98)]);
        assert_eq!(found.offer(&p, &mut plan, &[]), Ok(1));
        assert!(!plan.grant.invoke.contains(&"OCR: Save".to_owned()));
        let (_, event) = plan
            .event(
                &Action::Invoke {
                    name: "OCR: Cancel".into(),
                },
                &p.goal,
            )
            .unwrap();
        assert_eq!(event, json!({"action":"click","x":140,"y":60}));
        assert!(
            plan.event(
                &Action::Invoke {
                    name: "OCR: Submit".into()
                },
                &p.goal
            )
            .is_err()
        );
    }
    #[test]
    fn reject_repeated_weak_or_distant_text() {
        let s = scan(&[
            (0, 0, "Open", 98),
            (300, 0, "Open", 23),
            (90, 0, "Print", 23),
            (200, 0, "42", 99),
        ]);
        assert!(s.candidates("Open Print 42").is_empty());
        assert_eq!(s.receipt("Open"), Err("ambiguous_receipt"));
        let s = scan(&[(0, 0, "One", 99), (300, 0, "Two", 98)]);
        assert_eq!(s.candidates("One Two").len(), 2);
    }
}
