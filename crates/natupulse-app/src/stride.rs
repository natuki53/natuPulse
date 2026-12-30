//! 歩行・走行原画が同じ周期で、専用の小走り原画がないパック用。
//! 頭・腰・足元に別の支点を置き、読み込み時に前傾と歩幅を段階化する。
//! 1 コマには 1 つの姿勢だけを描き、輪郭を半透明で重ねない。

use natupulse_core::animation::JOG_LEVELS;

#[derive(Clone, Copy)]
struct Pose {
    top: f32,
    head: f32,
    floor: f32,
    // 背中より後ろに広がる髪・尻尾の重心。靴は含めない。
    trail: Option<[f32; 2]>,
}

impl Pose {
    /// 髪の毛の先などの外れ値を除いて、頭頂・頭の中心・靴底を求める。
    fn measure(pixels: &[u8], side: usize) -> Self {
        let mut top = side;
        let mut floor = 0;
        let mut moment = 0;
        let mut mass = 0;
        let (mut sx, mut sy, mut area) = (0, 0, 0);
        for (y, row) in pixels.chunks_exact(side * 4).enumerate() {
            let mut count = 0;
            let mut sum = 0;
            for (x, pixel) in row.chunks_exact(4).enumerate() {
                if pixel[3] >= 145 {
                    count += 1;
                    sum += x;
                    if x * 3 < side && (side / 4..side * 3 / 4).contains(&y) {
                        sx += x;
                        sy += y;
                        area += 1;
                    }
                }
            }
            if count >= (side / 40).max(1) {
                top = top.min(y);
                floor = y;
                if (side / 10..side / 5).contains(&(y - top)) {
                    mass += count;
                    moment += sum;
                }
            }
        }
        Self {
            top: top.min(floor) as f32,
            head: if mass > 0 {
                moment as f32 / mass as f32
            } else {
                side as f32 * 0.5
            },
            floor: floor as f32,
            trail: (area > side * side / 160)
                .then_some([sx as f32 / area as f32, sy as f32 / area as f32]),
        }
    }

    /// 同じ歩様の頭頂の振れ幅を約 2% 以内に抑える。靴の接地は変えない。
    fn stabilize(poses: &[Self], side: f32) -> Vec<Self> {
        let mean = poses.iter().map(|p| p.top).sum::<f32>() / poses.len() as f32;
        let radius = side * 0.009;
        poses
            .iter()
            .map(|p| {
                let delta = (p.top - mean).clamp(-radius, radius);
                Self {
                    top: (mean + delta).clamp(p.top - side * 0.05, p.top + side * 0.05),
                    ..*p
                }
            })
            .collect()
    }
}

/// 乗算済み BGRA のままサブピクセル位置を双線形サンプリングする。
fn sample(src: &[u8], side: usize, x: f32, y: f32, out: &mut [u8]) {
    if x < 0. || y < 0. || x >= side as f32 || y >= side as f32 {
        return;
    }
    let (ix, iy) = (x as usize, y as usize);
    let (fx, fy) = (
        ((x - ix as f32) * 256.) as u32,
        ((y - iy as f32) * 256.) as u32,
    );
    let a = (iy * side + ix) * 4;
    let b = if ix + 1 < side { a + 4 } else { a };
    let step = if iy + 1 < side { side * 4 } else { 0 };
    if src[a + 3] | src[b + 3] | src[a + step + 3] | src[b + step + 3] == 0 {
        return;
    }
    for (i, v) in out.iter_mut().enumerate() {
        let line = |offset| {
            u32::from(src[a + i + offset]) * (256 - fx) + u32::from(src[b + i + offset]) * fx
        };
        *v = ((line(0) * (256 - fy) + line(step) * fy + 32768) >> 16) as u8;
    }
}

fn pose_frame(src: &[u8], side: usize, from: Pose, to: Pose, reach: f32) -> Vec<u8> {
    let n = side as f32;
    let height = (to.floor - to.top).max(1.);
    let lean = (to.head - from.head).clamp(-n * 0.12, n * 0.12);
    let tilt = lean / height * 1.25;
    let hip = n * 0.54;
    let [tx, ty] = match (from.trail, to.trail) {
        (Some([x, y]), Some([u, v])) => [
            (u - x).clamp(-n * 0.06, n * 0.06),
            (v - y).clamp(-n * 0.105, n * 0.105),
        ],
        _ => [0., 0.],
    };
    let mut frame = vec![0; src.len()];
    for (y, row) in frame.chunks_exact_mut(side * 4).enumerate() {
        let part = ((y as f32 - to.top) / height).clamp(0., 1.);
        // 頭部は一体で傾け、腰から下で歩幅を変える。足裏は元の接地線を保つ。
        let upper = ((0.76 - part) / 0.46).clamp(0., 1.);
        let lower = ((part - 0.68) / 0.25).clamp(0., 1.);
        let dx = lean * upper;
        let sy = y as f32 + (from.top - to.top) * upper + (from.floor - to.floor) * lower;
        let stride = 1. + reach * lower;
        // 加速すると背後の髪や尻尾が浮く。頭と足首は巻き込まない。
        let back = ((part - 0.12) / 0.23).clamp(0., 1.) * ((0.93 - part) / 0.2).clamp(0., 1.);
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let x = x as f32;
            let trail = back * ((n * 0.5 - x) / (n * 0.26)).clamp(0., 1.);
            let angle = tilt * upper * (1. - trail);
            let sx = hip + (x - hip) / stride - dx * (1. - trail) - tx * trail
                + angle * (y as f32 - to.top - height * 0.22);
            let sy = sy - angle * (x - to.head) - ty * trail;
            sample(src, side, sx, sy, px);
        }
    }
    frame
}

/// 入力は [走行, 歩行, 待機]、出力は [走行, 歩行, 小走り 1〜5, 待機]。
pub fn prepare(frames: &mut Vec<Vec<u8>>, side: usize, count: usize) {
    let idle = frames.pop().expect("idle");
    let anchors: Vec<_> = frames
        .iter()
        .map(|pixels| Pose::measure(pixels, side))
        .collect();
    let (running, walking) = anchors.split_at(count);
    let run = Pose::stabilize(running, side as f32);
    let walk = Pose::stabilize(walking, side as f32);
    frames.reserve(count * JOG_LEVELS + 1);
    for level in 1..=JOG_LEVELS {
        let weight = level as f32 / (JOG_LEVELS + 1) as f32;
        let mix = |a: f32, b: f32| a + weight * (b - a);
        for i in 0..count {
            let (a, b) = (walk[i], run[i]);
            let to = Pose {
                top: mix(a.top, b.top),
                head: mix(a.head, b.head),
                floor: mix(a.floor, b.floor),
                trail: a
                    .trail
                    .zip(b.trail)
                    .map(|(u, v)| [mix(u[0], v[0]), mix(u[1], v[1])]),
            };
            let (source, reach) = if weight < 0.5 {
                (count + i, weight * 0.32)
            } else {
                (i, (weight - 1.) * 0.32)
            };
            frames.push(pose_frame(
                &frames[source],
                side,
                anchors[source],
                to,
                reach,
            ));
        }
    }
    for (i, &to) in run.iter().chain(&walk).enumerate() {
        if (anchors[i].top - to.top).abs() > 0.01 {
            frames[i] = pose_frame(&frames[i], side, anchors[i], to, 0.);
        }
    }
    frames.push(idle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stabilizes_head_but_keeps_ground_and_idle() {
        let side = 128;
        let image = |top: usize| {
            let mut buf = vec![0; side * side * 4];
            for y in top..120 {
                for x in 42..84 {
                    let i = (y * side + x) * 4;
                    buf[i..i + 4].copy_from_slice(&[7, 10, 40, 255]);
                }
            }
            buf
        };
        let idle = image(6);
        let mut bank = vec![image(12), image(20), image(6), image(7), idle.clone()];
        prepare(&mut bank, side, 2);
        assert_eq!(bank.len(), 2 * (2 + JOG_LEVELS) + 1);
        assert_eq!(bank.last().unwrap(), &idle);
        let poses: Vec<_> = bank.iter().map(|p| Pose::measure(p, side)).collect();
        assert!((poses[0].top - poses[1].top).abs() <= 3.);
        assert!(poses.iter().all(|p| p.floor == 119.));
    }
}
