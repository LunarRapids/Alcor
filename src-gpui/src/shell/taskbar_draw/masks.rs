//! Reuse DirectWrite coverage for unchanged readings, names and units.
use super::*;
use windows::Win32::Foundation::RECT;

// One frame only. Raised for large/XLarge multi-metric taskbars and High-DPI screens.
const MAX_RUNS: usize = 64;
const MAX_BYTES_PER_RUN: usize = 16_384;

/// Coverage key excludes `paint` and `shade` so warning/charging color shifts never evict glyph masks.
#[derive(Default)]
struct RunKey {
    valid: bool,
    x: i32,
    baseline: i32,
    size: i32,
    value: bool,
    text: String,
}

impl RunKey {
    fn matches(&self, run: &Run) -> bool {
        self.valid
            && self.x == run.x
            && self.baseline == run.baseline
            && self.size == run.size
            && self.value == run.value
            && self.text == run.text
    }

    fn set(&mut self, run: &Run) {
        self.valid = true;
        self.x = run.x;
        self.baseline = run.baseline;
        self.size = run.size;
        self.value = run.value;
        self.text.clear();
        self.text.push_str(&run.text);
    }
}

#[derive(Default)]
pub(super) struct RunMasks(Vec<(RunKey, Mask)>);

impl RunMasks {
    pub(super) fn paint<'a>(
        &mut self,
        painter: &Painter,
        runs: impl Iterator<Item = &'a Run>,
        scratch: &mut PaintScratch,
        width: i32,
        colors: &Colors,
    ) {
        let mut count = 0;
        for (i, run) in runs.enumerate() {
            // Keep the absolute origin in the key. Subpixel coverage can
            // depend on where DirectWrite placed a fallback face.
            let slot = i.min(MAX_RUNS);
            if slot == self.0.len() {
                self.0.push(Default::default());
            }
            count = slot + 1;
            let (key, mask) = &mut self.0[slot];
            if !key.matches(run) {
                mask.clear();
                key.valid = false;
                let Some(layout) = painter.text(&run.text, run.size as f32, run.value) else {
                    continue;
                };
                let origin = [run.x as f32, run.baseline as f32];
                if painter.rasterize(&layout, mask, &mut scratch.samples, origin)
                    && mask.ink.capacity() <= MAX_BYTES_PER_RUN
                    && run.text.len() <= 128
                {
                    key.set(run);
                }
            }
            mask.paint(
                painter,
                &mut scratch.pixels,
                width,
                colors.paint(run.paint),
                colors.shade(run.shade),
            );
            if !key.valid {
                *mask = Mask::default();
            }
        }
        self.0.truncate(count.min(MAX_RUNS));
    }
}

/// One layout may deliver several overlapping glyph runs. Keep their
/// individual bounds and paint them in order with the current contrast.
#[derive(Default)]
pub(super) struct Mask {
    bounds: Vec<RECT>,
    ink: Vec<u8>,
}

impl Mask {
    pub(super) fn clear(&mut self) {
        self.bounds.clear();
        self.ink.clear();
    }

    pub(super) fn record(&mut self, rect: RECT, samples: &[u8], stride: usize, weights: [u16; 3]) {
        self.bounds.push(rect);
        if stride == 1 {
            self.ink.extend_from_slice(samples);
            return;
        }
        let [w0, w1, w2] = weights;
        self.ink.reserve(samples.len() / 3);
        for rgb in samples.chunks_exact(3) {
            let sum = u16::from(rgb[0]) * w0 + u16::from(rgb[1]) * w1 + u16::from(rgb[2]) * w2;
            self.ink.push(((sum + 128) / 256).min(255) as u8);
        }
    }

    pub(super) fn paint(
        &self,
        painter: &Painter,
        pixels: &mut [[f32; 4]],
        width: i32,
        color: Rgb,
        alpha: f32,
    ) {
        let height = pixels.len() as i32 / width;
        let brightness = color_brightness(color);
        let contrast = light_on_dark_contrast(painter.contrast, brightness);
        let mut offset = 0;
        for bounds in &self.bounds {
            let columns = bounds.right - bounds.left;
            for y in bounds.top.max(0)..bounds.bottom.min(height) {
                let row = offset + ((y - bounds.top) * columns) as usize;
                for x in bounds.left.max(0)..bounds.right.min(width) {
                    let coverage = self.ink[row + (x - bounds.left) as usize];
                    if coverage == 0 {
                        continue;
                    }
                    let corrected = apply_alpha_correction(
                        enhance_contrast(f32::from(coverage) / 255., contrast),
                        brightness,
                        painter.gamma,
                    );
                    let pixel = &mut pixels[(y * width + x) as usize];
                    blend(pixel, color, corrected.clamp(0., 1.) * alpha);
                }
            }
            offset += (columns * (bounds.bottom - bounds.top)) as usize;
        }
    }

    /// Directly composites glyphs clipped to `[cx0..cx1, cy0..cy1]` with smooth horizontal
    /// edge fade, eliminating per-frame temporary framebuffer allocations during marquee scrolling.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_clipped_fade(
        &self,
        painter: &Painter,
        pixels: &mut [[f32; 4]],
        width: i32,
        clip_rect: [i32; 4],
        fade_left_px: f32,
        fade_right_px: f32,
        color: Rgb,
        alpha: f32,
    ) {
        let [cx0, cy0, cx1, cy1] = clip_rect;
        let cw = cx1 - cx0;
        if cw <= 0 || cy1 <= cy0 {
            return;
        }
        let brightness = color_brightness(color);
        let contrast = light_on_dark_contrast(painter.contrast, brightness);
        let mut offset = 0;
        for bounds in &self.bounds {
            let columns = bounds.right - bounds.left;
            for y in bounds.top.max(cy0)..bounds.bottom.min(cy1) {
                let row = offset + ((y - bounds.top) * columns) as usize;
                for x in bounds.left.max(cx0)..bounds.right.min(cx1) {
                    let coverage = self.ink[row + (x - bounds.left) as usize];
                    if coverage == 0 {
                        continue;
                    }
                    let lx = (x - cx0) as f32;
                    let mut edge_mask = 1.0f32;
                    if fade_left_px > 0.5 && lx < fade_left_px {
                        edge_mask *= ((lx + 0.5) / fade_left_px).clamp(0.0, 1.0);
                    }
                    let from_right = (cw - 1 - (x - cx0)) as f32;
                    if fade_right_px > 0.5 && from_right < fade_right_px {
                        edge_mask *= ((from_right + 0.5) / fade_right_px).clamp(0.0, 1.0);
                    }
                    let corrected = apply_alpha_correction(
                        enhance_contrast(f32::from(coverage) / 255., contrast),
                        brightness,
                        painter.gamma,
                    );
                    let pixel = &mut pixels[(y * width + x) as usize];
                    blend(pixel, color, corrected.clamp(0., 1.) * alpha * edge_mask);
                }
            }
            offset += (columns * (bounds.bottom - bounds.top)) as usize;
        }
    }
}
