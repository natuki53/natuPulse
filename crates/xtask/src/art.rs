//! プレースホルダーキャラクター（動作検証用の独自デザイン）とアプリアイコンの生成。
//!
//! キャラクターは 64×64、吹き出しとパルスのアイコンは 1024×1024 の座標系で描く。

use std::fs;
use std::path::Path;

use natupulse_core::animation::JOG_LEVELS;

use crate::png;

fn circle(px: f32, py: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r
}

fn capsule(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    let (pax, pay) = (px - ax, py - ay);
    let (bax, bay) = (bx - ax, by - ay);
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    ((pax - bax * h).powi(2) + (pay - bay * h).powi(2)).sqrt() - r
}

type Point = (f32, f32);

#[derive(Clone, Copy)]
struct Pose {
    head: Point,
    shoulder: Point,
    hip: Point,
    arms: [[Point; 2]; 2], // 手前・奥の順に [肘, 手]
    legs: [[Point; 2]; 2], // 手前・奥の順に [膝, 足]
}

const IDLE_POSE: Pose = Pose {
    head: (32., 11.),
    shoulder: (32., 23.),
    hip: (32., 36.),
    arms: [[(25., 31.), (20., 40.)], [(39., 31.), (44., 40.)]],
    legs: [[(28., 47.5), (24., 59.)], [(36., 47.5), (40., 59.)]],
};

// 歩行も走行も手前の足の着地から始める。歩行では片足を常に地面に残す。
const WALK_STEP: [Pose; 4] = [
    Pose {
        head: (33.5, 12.5),
        shoulder: (32.5, 24.),
        hip: (31.5, 37.),
        arms: [[(25., 32.), (20., 41.)], [(38., 33.), (47., 39.)]],
        legs: [[(37.5, 47.5), (42., 59.)], [(27., 48.5), (22., 59.)]],
    },
    Pose {
        head: (33.5, 12.5),
        shoulder: (32.5, 24.),
        hip: (31.5, 37.),
        arms: [[(27., 33.), (24., 43.)], [(36., 34.), (44., 41.)]],
        legs: [[(37.5, 47.5), (37., 59.)], [(30., 49.), (20., 55.5)]],
    },
    Pose {
        head: (33.5, 11.),
        shoulder: (32.5, 22.5),
        hip: (31.5, 35.5),
        arms: [[(33., 33.), (42., 38.5)], [(28., 32.), (25., 42.)]],
        legs: [[(33., 47.), (32., 59.)], [(37., 46.), (28., 54.5)]],
    },
    Pose {
        head: (33.5, 11.5),
        shoulder: (32.5, 23.),
        hip: (31.5, 36.),
        arms: [[(37., 32.5), (45., 39.)], [(26., 31.), (22., 41.)]],
        legs: [[(30., 47.5), (27., 59.)], [(40., 45.), (39., 57.)]],
    },
];

// 走行では上体を前に傾け、蹴り出した後の一コマで両足を浮かせる。
const RUN_STEP: [Pose; 4] = [
    Pose {
        head: (40., 13.),
        shoulder: (36., 24.),
        hip: (30., 36.),
        arms: [[(25.5, 25.), (19., 33.)], [(43., 32.), (53., 27.)]],
        legs: [[(38., 46.), (40., 59.)], [(25., 47.), (12., 45.)]],
    },
    Pose {
        head: (40., 15.),
        shoulder: (36., 26.),
        hip: (30., 38.),
        arms: [[(25.5, 29.), (23., 39.)], [(38., 36.), (48., 35.)]],
        legs: [[(37., 48.), (31., 59.)], [(32., 50.), (19.5, 48.)]],
    },
    Pose {
        head: (40., 12.5),
        shoulder: (36., 23.5),
        hip: (30., 35.5),
        arms: [[(40., 33.), (50., 30.)], [(26., 25.), (21., 34.)]],
        legs: [[(27., 47.5), (22., 59.)], [(41., 42.), (35., 53.)]],
    },
    Pose {
        head: (40., 11.),
        shoulder: (36., 22.),
        hip: (30., 34.),
        arms: [[(44., 29.), (52., 21.)], [(25., 21.), (18., 29.)]],
        legs: [[(21., 43.), (8., 45.)], [(42., 38.), (46., 50.)]],
    },
];

fn cycle(step: &[Pose; 4]) -> impl Iterator<Item = Pose> + '_ {
    let other_step = step.iter().copied().map(|mut pose| {
        pose.arms.swap(0, 1);
        pose.legs.swap(0, 1);
        pose
    });
    step.iter().copied().chain(other_step)
}

// 足運びが同じコマの関節を補間する。接地中の足の高さと、頭の丸み・線幅を保つ。
fn jog_pose(walk: Pose, run: Pose, level: usize) -> Pose {
    let t = level as f32 / (JOG_LEVELS + 1) as f32;
    let point = |a: Point, b: Point| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    let limbs = |a: [[Point; 2]; 2], b: [[Point; 2]; 2]| {
        [0, 1].map(|side| [0, 1].map(|i| point(a[side][i], b[side][i])))
    };
    Pose {
        head: point(walk.head, run.head),
        shoulder: point(walk.shoulder, run.shoulder),
        hip: point(walk.hip, run.hip),
        arms: limbs(walk.arms, run.arms),
        legs: limbs(walk.legs, run.legs),
    }
}

/// `size`×`size` の RGBA を 4×4 スーパーサンプリングで描く。
fn render(size: u32, mut shade: impl FnMut(f32, f32) -> [f32; 4]) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    const SS: u32 = 4;
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32 * 64.0;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32 * 64.0;
                    let c = shade(x, y); // 乗算済みアルファ
                    for k in 0..4 {
                        acc[k] += c[k];
                    }
                }
            }
            let n = (SS * SS) as f32;
            let a = acc[3] / n;
            let i = ((py * size + px) * 4) as usize;
            if a > 0.0 {
                for k in 0..3 {
                    out[i + k] = ((acc[k] / n / a).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
                out[i + 3] = (a * 255.0).round() as u8;
            }
        }
    }
    out
}

fn stick_figure(size: u32, pose: Pose, moving: bool, gray: f32) -> Vec<u8> {
    render(size, |x, y| {
        let line = |a: Point, b: Point, r| capsule(x, y, a.0, a.1, b.0, b.1, r) <= 0.;
        let limb = |root, [joint, tip]: [Point; 2]| line(root, joint, 2.7) || line(joint, tip, 2.7);
        let alpha = if circle(x, y, pose.head.0, pose.head.1, 8.5) <= 0.
            || line(pose.head, pose.hip, 3.)
            || limb(pose.shoulder, pose.arms[0])
            || limb(pose.hip, pose.legs[0])
        {
            1.
        } else if limb(pose.shoulder, pose.arms[1]) || limb(pose.hip, pose.legs[1]) {
            // 自動着色でも左右の振りがわかるように、移動中だけ奥の手足を薄くする。
            if moving {
                0.7
            } else {
                1.
            }
        } else {
            0.
        };
        let value = gray * alpha;
        [value, value, value, alpha]
    })
}

/// 白い吹き出しの輪郭までの符号付き距離。左右対称なので右半分だけ計算する。
fn bubble(x: f32, y: f32) -> f32 {
    let dx = (x - 512.0).abs();
    if y > 700.0 && dx < 134.0 {
        // しっぽは先端の円と根元の円弧を共通接線でつなぐ。
        let (nx, ny) = (0.819152, 0.573576); // 接線の法線（35°）
        if dx * ny < (y - 835.0) * nx {
            return circle(dx, y, 0.0, 835.0, 23.0);
        }
        if (dx - 134.0) * ny > (y - 816.0) * nx {
            return -circle(dx, y, 134.0, 816.0, 76.0);
        }
        return dx * nx + (y - 835.0) * ny - 23.0;
    }
    let qx = dx - 280.0;
    let qy = (y - 462.0).abs() - 138.0;
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - 140.0
}

/// 波形は中央を通る線分と、点対称の両端から成る。線幅は 72px。
fn pulse(x: f32, y: f32) -> bool {
    if capsule(x, y, 462.0, 294.0, 562.0, 630.0, 36.0) <= 0.0 {
        return true;
    }
    let (x, y) = if x > 512.0 {
        (1024.0 - x, 924.0 - y)
    } else {
        (x, y)
    };
    // 水平線から山へは半径 60px の円弧で滑らかにつなぐ。
    let (dx, dy) = (x - 324.0, y - 402.0);
    if dx <= 0.0 {
        capsule(x, y, 212.0, 462.0, 324.0, 462.0, 36.0) <= 0.0
    } else if dx <= 2.0 * dy {
        circle(dx, dy, 0.0, 0.0, 60.0).abs() <= 36.0
    } else {
        capsule(x, y, 377.67, 428.83, 447.0, 290.17, 36.0) <= 0.0
            || capsule(x, y, 447.0, 290.17, 454.0, 286.75, 36.0) <= 0.0
            || capsule(x, y, 454.0, 286.75, 462.0, 294.0, 36.0) <= 0.0
    }
}

fn app_icon(size: u32) -> Vec<u8> {
    // 小さいアイコンでも黒縁を 1px 以上確保する。
    let border = (1024.0 / size as f32).max(48.0);
    render(size, |x, y| {
        let (x, y) = (x * 16.0, y * 16.0);
        let d = bubble(x, y);
        if d > border {
            [0.0; 4]
        } else if d <= 0.0 && !pulse(x, y) {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        }
    })
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    // 同じアプリアイコンの再書き込みで本体の再ビルドを誘発しない。
    if fs::read(path).is_ok_and(|current| current == data) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("wrote {}", path.display());
    Ok(())
}

pub fn generate(root: &Path) -> Result<(), String> {
    let pack = root.join("assets/characters/placeholder");
    const SIZE: u32 = 128;
    for (i, (walk, run)) in cycle(&WALK_STEP).zip(cycle(&RUN_STEP)).enumerate() {
        let frame = |gait: &str, pose| {
            let rgba = stick_figure(SIZE, pose, true, 1.);
            write(
                &pack.join(format!("frames/{gait}_{i:02}.png")),
                &png::encode_rgba(SIZE, SIZE, &rgba),
            )
        };
        frame("walk", walk)?;
        frame("run", run)?;
        for level in 1..=JOG_LEVELS {
            frame(&format!("jog_{level}"), jog_pose(walk, run, level))?;
        }
    }
    write(
        &pack.join("frames/idle.png"),
        &png::encode_rgba(SIZE, SIZE, &stick_figure(SIZE, IDLE_POSE, false, 1.)),
    )?;
    write(
        &pack.join("preview.png"),
        &png::encode_rgba(SIZE, SIZE, &stick_figure(SIZE, RUN_STEP[3], true, 0.27)),
    )?;

    write(
        &root.join("assets/icons/natupulse-1024.png"),
        &png::encode_rgba(1024, 1024, &app_icon(1024)),
    )?;
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let images: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&s| (s, png::encode_rgba(s, s, &app_icon(s))))
        .collect();
    write(
        &root.join("assets/icons/natupulse.ico"),
        &png::build_ico(&images),
    )?;
    write(
        &root.join("assets/icons/natupulse-256.png"),
        &images.last().unwrap().1,
    )?;
    // EXE セットアップ画面のロゴ（WiX 標準画面は 64×64）。
    let logo = images.iter().find(|(s, _)| *s == 64).expect("64px icon");
    write(&root.join("assets/icons/natupulse-64.png"), &logo.1)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use natupulse_core::animation::Animator;
    use natupulse_core::character::Manifest;
    use std::time::{Duration, Instant};

    #[test]
    fn stick_figure_walks_at_low_load_and_returns_to_walking_after_running() {
        let manifest = Manifest::from_json(include_str!(
            "../../../assets/characters/placeholder/manifest.json"
        ))
        .unwrap();
        manifest.validate("placeholder").unwrap();
        assert_eq!(manifest.jog_frames.len(), JOG_LEVELS);
        let mut animator = Animator::new(1, 1.);
        animator.configure(&manifest);
        let mut now = Instant::now();
        for (load, gait) in [(10, "walk"), (55, "run"), (10, "walk")] {
            animator.preview(load, now);
            now += Duration::from_secs(2);
            animator.advance_to(now);
            for _ in 0..cycle(&WALK_STEP).count() {
                let file = manifest
                    .motion_files()
                    .nth(animator.active_index())
                    .unwrap();
                assert_eq!(file, &format!("frames/{gait}_{:02}.png", animator.frame()));
                now = animator.next_frame_at().unwrap();
                animator.advance_to(now);
            }
        }
    }
}
