use crate::win;
use windows::{
    Graphics::SizeInt32,
    Win32::Graphics::{Direct3D11::*, Dxgi::Common::*},
};

pub fn multiplier(input: i32, hz: f64) -> i32 {
    ((hz / input as f64 + 0.012).floor() as i32).clamp(1, 8)
}

#[cfg(test)]
mod tests {
    use super::{multiplier, change_units};
    #[test]
    fn measures_intervals_without_counting_the_initial_frame() {
        for fps in [24, 25, 30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180] {
            let mut meter = super::Meter::default();
            let frequency = i64::from(fps) * 100;
            for i in 0..4 * fps {
                assert_eq!(meter.record(1 + i64::from(i) * 100, frequency, true), None);
            }
            assert_eq!(meter.record(1 + 4 * frequency, frequency, true), Some(fps));
            assert_eq!(meter.observed, f64::from(fps));
        }
    }

    #[test]
    fn static_content_and_duplicate_frames_do_not_inflate_rate() {
        let mut meter = super::Meter::default();
        for i in 0..=600 {
            assert_eq!(meter.record(i + 1, 120, false), None);
        }
        assert_eq!(meter.observed, 0.);
        let mut meter = super::Meter::default();
        for i in 0..480 {
            assert_eq!(meter.record(i + 1, 120, i % 4 == 0), None);
        }
        assert_eq!(meter.record(481, 120, true), Some(30));
    }
    #[test]
    fn detects_each_color_without_counting_alpha_or_small_noise() {
        let previous = [100, 100, 100, 100];
        for channel in 0..3 {
            let mut pixel = previous;
            pixel[channel] += 120;
            assert!(change_units(pixel, previous) > 6 * 16);
        }
        assert!(change_units([109, 90, 110, 999], previous) < 6 * 16);
        assert_eq!(super::perceptual_table()[0x3c00], 255);
        assert!(!super::distinct(5 * 7680, 1, 0, 7680));
        assert!(super::distinct(5 * 7680, 8, 5, 7680));
    }

    #[test]
    fn picks_the_highest_supported_factor_under_refresh_rate() {
        assert_eq!(multiplier(24, 180.0), 7);
        assert_eq!(multiplier(60, 179.82), 3);
        assert_eq!(multiplier(120, 60.0), 1);
        assert_eq!(multiplier(24, 360.0), 8);
    }
}

// Compare perceptual changes rather than raw half-float bit patterns. In
// dark areas even a tiny amount of decoder noise crosses many FP16 codes.
fn perceptual_table() -> &'static [u16] {
    static TABLE: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| (0..65536u32).map(|bits| {
        if bits >= 0x7c00 { return 0; }
        let x = if bits < 1024 { bits as f32 / 16777216. }
            else { f32::from_bits((bits << 13) + 0x38000000) };
        let code = if x < 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1./2.4) - 0.055 };
        (code * 255.).round().min(2047.) as u16
    }).collect())
}

#[inline]
fn change_units(a: [u16; 4], b: [u16; 4]) -> usize {
    usize::from(a[0].abs_diff(b[0])) + 2*usize::from(a[1].abs_diff(b[1])) + usize::from(a[2].abs_diff(b[2]))
}

fn distinct(total: usize, changed: usize, strong: usize, n: usize) -> bool {
    total * 100 >= n * 16 * 47 || changed * 1000 >= n * 5 || strong * 1600 >= n
}

pub struct Probe {
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    area: D3D11_BOX,
    pixels: Vec<[u16; 4]>,
    sample: Vec<[u16; 4]>,
    source_height: u32,
    initialized: bool,
    meter: Meter,
}

#[derive(Default)]
struct Meter {
    start: i64,
    last_change: i64,
    changes: u32,
    intervals: Vec<f64>,
    candidate: i32,
    repeats: u8,
    observed: f64,
}

impl Probe {
    pub fn new(texture: &ID3D11Texture2D, size: SizeInt32) -> windows::core::Result<Self> {
        if size.Width < 4 || size.Height < 1 { return Err(windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG)); }
        let width = size.Width as u32;
        let height = size.Height.min(48) as u32;
        let left = 0;
        let top = 0;
        let mut staging = None;
        let context = unsafe {
            let device = texture.GetDevice()?;
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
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
            )?;
            device.GetImmediateContext()?
        };
        Ok(Self {
            context,
            staging: staging.expect("D3D11 staging texture"),
            area: D3D11_BOX {
                left,
                top,
                front: 0,
                right: left + width,
                bottom: top + height,
                back: 1,
            },
            pixels: vec![[0; 4]; (width.min(160) * height) as usize],
            sample: vec![[0; 4]; (width.min(160) * height) as usize],
            source_height: size.Height as u32,
            initialized: false,
            meter: Meter { intervals: Vec::with_capacity(360), ..Default::default() },
        })
    }

    pub fn measure(
        &mut self,
        texture: &ID3D11Texture2D,
        time: i64,
    ) -> windows::core::Result<Option<i32>> {
        // Capture already excludes the system cursor. Track only the image.
        let difference = self.difference(texture)?;
        Ok(self.meter.record(time, win::frequency(), difference > 0.))
    }

    pub fn observed(&self) -> f64 {
        self.meter.observed
    }
}

impl Meter {
    fn record(&mut self, time: i64, frequency: i64, changed: bool) -> Option<i32> {
        if self.start == 0 {
            self.start = time;
            self.last_change = time;
            return None;
        }
        if changed {
            self.changes += 1;
            if self.last_change != 0 && time > self.last_change {
                self.intervals
                    .push((time - self.last_change) as f64 / frequency as f64);
            }
            self.last_change = time;
        }
        let elapsed = (time - self.start) as f64 / frequency as f64;
        if elapsed < 2. {
            return None;
        }

        let mut measured = self.changes as f64 / elapsed;
        if self.intervals.len() >= 12 {
            self.intervals.sort_unstable_by(f64::total_cmp);
            let typical = 1. / self.intervals[self.intervals.len() / 2];
            if measured >= 35. && typical > measured * 1.10 && typical < measured * 1.25 {
                measured = typical;
            }
        }
        self.changes = 0;
        self.start = time;
        self.intervals.clear();
        self.observed = measured;
        const RATES: [i32; 19] = [8, 10, 12, 15, 20, 24, 25, 30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180];
        let best = RATES
            .into_iter()
            .min_by(|a, b| {
                (*a as f64 - measured)
                    .abs()
                    .total_cmp(&(*b as f64 - measured).abs())
            })
            .unwrap();
        if (best as f64 - measured).abs() / best as f64 > 0.085 {
            self.repeats = 0;
            return None;
        }
        self.repeats = if self.candidate == best {
            self.repeats.saturating_add(1)
        } else {
            1
        };
        self.candidate = best;
        (self.repeats >= 2).then_some(best)
    }
}

impl Probe {
    pub fn difference(&mut self, texture: &ID3D11Texture2D) -> windows::core::Result<f32> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            // Sample the whole image, including the sides and subtitle region.
            // Stagger columns so thin vertical features do not always fall in gaps.
            for y in 0..self.area.bottom {
                let top = (2 * y + 1) * self.source_height / (2 * self.area.bottom);
                let strip = D3D11_BOX { top, bottom: top + 1, ..self.area };
                self.context.CopySubresourceRegion(&self.staging, 0, 0, y, 0, texture, 0, Some(&strip));
            }
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let data = mapped.pData.cast::<u8>();
            let width = (self.area.right - self.area.left) as usize;
            let height = (self.area.bottom - self.area.top) as usize;
            let mut changed = 0;
            let mut strong = 0;
            let mut total = 0;
            let table = perceptual_table();
            let mut index = 0;
            let cols = width.min(160);
            for y in 0..height {
                let row = data.add(y * mapped.RowPitch as usize).cast::<[u16; 4]>();
                for column in 0..cols {
                    let x = (column * width + (y * 13 % width)) / cols;
                    let mut value = [0u16; 4];
                    let start = x.saturating_sub(1).min(width-4);
                    for offset in 0..4 {
                        let point = *row.add(start + offset);
                        for ch in 0..3 { value[ch] += table[point[ch] as usize]; }
                    }
                    self.sample[index] = value;
                    let delta = change_units(value, self.pixels[index]);
                    total += delta;
                    changed += usize::from(delta > 6 * 16);
                    strong += usize::from(delta > 28 * 16);
                    index += 1;
                }
            }
            self.context.Unmap(&self.staging, 0);
            // Retain the last accepted drawing. Tiny changes accumulate relative
            // to this anchor, so slow pans do not disappear indefinitely.
            if self.initialized && !distinct(total, changed, strong, index) {
                return Ok(0.);
            }
            self.initialized = true;
            std::mem::swap(&mut self.pixels, &mut self.sample);
            Ok(changed.max(1) as f32 / index as f32)
        }
    }
}

