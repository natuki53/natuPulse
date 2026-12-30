//! 使用率パネルの小さな折れ線グラフ。表示領域だけを描き、GDI に一度で転送する。

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};

use crate::theme::{hex, Palette};
use crate::ui::Canvas;

type Pixel = [u8; 4]; // 32 bit DIB の B, G, R, 未使用
type Point = (f32, f32);

fn pixel(color: COLORREF) -> Pixel {
    let [r, g, b, _] = color.0.to_le_bytes();
    [b, g, r, 0]
}

/// 凡例と共通の配色。アクセントが橙に近い場合だけ副系列を青緑に切り替える。
pub fn inks(p: &Palette) -> [COLORREF; 2] {
    if p.high_contrast {
        return [p.text, if p.link == p.card { p.text } else { p.link }];
    }
    let warm = hex(if p.dark { 0xffb777 } else { 0xab4d10 });
    let cool = hex(if p.dark { 0x65dfd2 } else { 0x00776f });
    let distance: u32 = pixel(p.accent)
        .into_iter()
        .zip(pixel(warm))
        .map(|(a, b)| u32::from(a.abs_diff(b)))
        .sum();
    [p.accent, if distance < 180 { cool } else { warm }]
}

fn blend(dst: &mut Pixel, ink: Pixel, coverage: f32) {
    let alpha = (coverage.clamp(0., 1.) * 256.) as u32;
    for i in 0..3 {
        dst[i] = ((u32::from(dst[i]) * (256 - alpha) + u32::from(ink[i]) * alpha + 128) >> 8) as u8;
    }
}

struct Plot {
    w: i32,
    h: i32,
    pixels: Vec<Pixel>,
}

impl Plot {
    fn at(&mut self, x: i32, y: i32) -> &mut Pixel {
        &mut self.pixels[(y * self.w + x) as usize]
    }

    /// 線分への距離で境界の 1 px だけを補間する。両端が同じ点なら円になる。
    fn stroke(&mut self, a: Point, b: Point, radius: f32, ink: Pixel, dash: f32) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let inv = 1. / (dx * dx + dy * dy).max(f32::EPSILON);
        let edge = radius + 0.5;
        let x0 = ((a.0.min(b.0) - edge) as i32).max(0);
        let x1 = ((a.0.max(b.0) + edge) as i32).min(self.w - 1);
        let y0 = ((a.1.min(b.1) - edge) as i32).max(0);
        let y1 = ((a.1.max(b.1) + edge) as i32).min(self.h - 1);
        for x in x0..=x1 {
            if dash > 0. && x as f32 % dash > dash * 0.65 {
                continue;
            }
            for y in y0..=y1 {
                let (u, v) = (x as f32 - a.0, y as f32 - a.1);
                let t = ((u * dx + v * dy) * inv).clamp(0., 1.);
                let d = ((u - t * dx).powi(2) + (v - t * dy).powi(2)).sqrt();
                if d < edge {
                    blend(self.at(x, y), ink, edge - d);
                }
            }
        }
    }

    fn shade(&mut self, a: Point, b: Point, base: f32, ink: Pixel) {
        for x in a.0.ceil() as i32..b.0.ceil() as i32 {
            let t = (x as f32 - a.0) / (b.0 - a.0);
            let top = a.1 + (b.1 - a.1) * t;
            for y in top.ceil() as i32..base as i32 {
                let alpha = 0.03 + 0.15 * (base - y as f32) / (base - top).max(1.);
                blend(self.at(x, y), ink, alpha);
            }
        }
    }

    fn paint(&mut self, p: &Palette, scale: f32, points: &[(f32, Option<[f32; 2]>)], dual: bool) {
        let pad = (2.5 * scale)
            .ceil()
            .min((self.w.min(self.h) - 1) as f32 / 2.);
        let right = (self.w - 1) as f32 - pad;
        let base = (self.h - 1) as f32 - pad;
        if !p.high_contrast {
            let mut grid = pixel(p.card);
            blend(&mut grid, pixel(p.text), 0.09);
            for i in 1..4 {
                let x = (pad + (right - pad) * i as f32 / 4.).round();
                self.stroke((x, pad), (x, base), 0.5, grid, 0.);
            }
            for y in [((pad + base) / 2.).round(), base] {
                self.stroke((pad, y), (right, y), 0.5, grid, 0.);
            }
        }
        for (channel, ink) in inks(p)
            .map(pixel)
            .into_iter()
            .take(if dual { 2 } else { 1 })
            .enumerate()
        {
            // コントラストテーマでは同色でも副系列を破線で識別できるようにする。
            let dash = if channel == 1 && p.high_contrast {
                8. * scale
            } else {
                0.
            };
            let width = if p.high_contrast { 1. } else { 0.8 } * scale;
            let mut previous = None;
            for &(x, sample) in points {
                let Some(y) = sample
                    .map(|s| s[channel])
                    .filter(|y| y.is_finite() && x.is_finite())
                else {
                    previous = None;
                    continue;
                };
                let b = (
                    pad + x.clamp(0., 1.) * (right - pad),
                    base - y.clamp(0., 1.) * (base - pad),
                );
                let a = previous.unwrap_or(b);
                if channel == 0 && !p.high_contrast {
                    self.shade(a, b, base, ink);
                }
                self.stroke(a, b, width, ink, dash);
                previous = Some(b);
            }
            if let Some(end) = previous {
                self.stroke(end, end, 2.2 * scale, ink, 0.);
            }
        }
    }
}

pub fn draw(c: &Canvas, r: RECT, p: &Palette, points: &[(f32, Option<[f32; 2]>)], dual: bool) {
    let (w, h) = (
        r.right.saturating_sub(r.left),
        r.bottom.saturating_sub(r.top),
    );
    let Some(area) = w.checked_mul(h).filter(|_| w > 0 && h > 0) else {
        return;
    };
    let mut plot = Plot {
        w,
        h,
        pixels: vec![pixel(p.card); area as usize],
    };
    plot.paint(p, c.dpi as f32 / 96., points, dual);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: 物理ピクセルと同じ寸法のトップダウン DIB。転送中はバッファを保持する。
    unsafe {
        SetDIBitsToDevice(
            c.dc,
            r.left,
            r.top,
            w as u32,
            h as u32,
            0,
            0,
            0,
            h as u32,
            plot.pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_and_missing_are_distinct() {
        let p = Palette::standard(false, None);
        let mut plot = Plot {
            w: 107,
            h: 27,
            pixels: vec![pixel(p.card); 107 * 27],
        };
        let sample = Some([0., 1.]);
        plot.paint(
            &p,
            1.,
            &[(0., sample), (0.2, sample), (0.5, None), (1., sample)],
            true,
        );
        let [low, high] = inks(&p).map(pixel);
        assert_eq!(*plot.at(13, 23), low);
        assert_eq!(*plot.at(13, 3), high);
        assert_eq!(*plot.at(43, 6), pixel(p.card));
        assert_ne!(*plot.at(43, 23), low);
        assert_eq!(*plot.at(103, 23), low);
    }
}
