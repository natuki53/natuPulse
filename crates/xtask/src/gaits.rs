//! 歩行・小走り 5 段階・走行を各 16 枚持つ透過 PNG 連番の取り込みと動きの確認。
//!
//! 作画用の原画や参考 GIF はパックに入れない。引数なしなら既存のフレームを
//! 読むだけで、古いドット絵や別の作画で上書きしない。

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::time::Instant;

use ::png::{BitDepth, BlendOp, ColorType, Decoder, Encoder};
use natupulse_core::animation::{Animator, SpeedProfile, JOG_LEVELS};
use natupulse_core::character::{is_valid_id, Manifest, Scaling, Tint};

const SIDE: usize = 256;
const WALK_COUNT: usize = 16;
const RUN_COUNT: usize = 16;
const MOTION_COUNT: usize = RUN_COUNT + WALK_COUNT + JOG_LEVELS * RUN_COUNT;
const WALK_PREVIEW_MS: u16 = 1008;
const RUN_PREVIEW_MS: u16 = 640;

struct Drawing {
    name: String,
    png: Vec<u8>,
    pixels: Vec<u8>,
}

fn decode(data: &[u8], side: usize) -> Result<Vec<u8>, String> {
    let mut reader = Decoder::new(Cursor::new(data))
        .read_info()
        .map_err(|e| e.to_string())?;
    let info = reader.info();
    if info.width != side as u32
        || info.height != side as u32
        || info.color_type != ColorType::Rgba
        || info.bit_depth != BitDepth::Eight
        || info.animation_control.is_some()
    {
        return Err(format!("expected a single {side}x{side} RGBA8 PNG"));
    }
    let mut pixels = vec![0; side * side * 4];
    reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
    reader.finish().map_err(|e| e.to_string())?;
    let mut visible = false;
    for (i, pixel) in pixels.chunks_exact(4).enumerate() {
        let (x, y) = (i % side, i / side);
        if pixel[3] != 0 && (x == 0 || y == 0 || x + 1 == side || y + 1 == side) {
            return Err("drawing touches the edge of the canvas".into());
        }
        visible |= pixel[3] >= 128;
    }
    if !visible {
        return Err("empty drawing".into());
    }
    Ok(pixels)
}

fn read_drawings(dir: &Path, manifest: &Manifest) -> Result<Vec<Drawing>, String> {
    // 取り込み対象は決められた PNG だけ。中間の段階や位相の入れ違いも拒否する。
    let walk_paths = (0..WALK_COUNT)
        .map(|i| format!("frames/walk_{i:02}.png"))
        .collect::<Vec<_>>();
    let run_paths = (0..RUN_COUNT)
        .map(|i| format!("frames/run_{i:02}.png"))
        .collect::<Vec<_>>();
    let jog_paths = (1..=JOG_LEVELS)
        .map(|level| {
            (0..RUN_COUNT)
                .map(|i| format!("frames/jog_{level}_{i:02}.png"))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    if manifest.rights_id != manifest.id
        || manifest.walk_frames != walk_paths
        || manifest.frames != run_paths
        || manifest.jog_frames != jog_paths
        || manifest.idle_frame.as_deref() != Some("frames/idle.png")
        || manifest.scaling != Scaling::Smooth
        || manifest.tint != Tint::None
        || manifest.profile() != SpeedProfile::Stride
        || manifest.frame_rate_scale != 2.5
    {
        return Err(format!(
            "{}: unexpected stride manifest or playback settings",
            manifest.id
        ));
    }
    // 本体の active_index と同じ順で読み、最後に待機と単体プレビューを置く。
    let mut drawings: Vec<Drawing> = Vec::new();
    for name in manifest
        .motion_files()
        .cloned()
        .chain(["frames/idle.png".into(), "preview.png".into()])
    {
        let path = dir.join(&name);
        let png = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let side = if name == "preview.png" {
            SIDE * 2
        } else {
            SIDE
        };
        let pixels = decode(&png, side).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(other) = drawings.iter().find(|d| d.pixels == pixels) {
            return Err(format!("{name} duplicates {}", other.name));
        }
        drawings.push(Drawing { name, png, pixels });
    }
    Ok(drawings)
}

/// 一定間隔で再生するコマと、その区間全体の長さ（ミリ秒）。
type Phase<'a> = (&'a [Drawing], u16);

/// 疑似負荷の目標だけを切り替え、速度・姿勢・次のコマの時刻は本体に決めさせる。
fn cycle_phases<'a>(
    manifest: &Manifest,
    drawings: &'a [Drawing],
) -> Result<Vec<Phase<'a>>, String> {
    let mut animator = Animator::new(RUN_COUNT, manifest.frame_rate_scale);
    animator.configure(manifest);
    let mut now = Instant::now();
    let idle = (&drawings[MOTION_COUNT..=MOTION_COUNT], 400);
    animator.preview(0, now);
    let mut phases = vec![idle];
    // 一周歩いてから加速し、減速後は足が揃う位相でループ先の待機に戻す。
    for (load, cycles) in [(10, 1), (100, 3), (10, 3)] {
        animator.preview(load, now);
        for _ in 0..cycles * RUN_COUNT {
            let deadline = animator
                .next_frame_at()
                .ok_or("unexpected idle in movement cycle")?;
            let delay = u16::try_from(deadline.saturating_duration_since(now).as_millis())
                .ok()
                .filter(|ms| *ms > 0)
                .ok_or("invalid frame duration")?;
            let index = animator.active_index();
            phases.push((&drawings[index..=index], delay));
            now = deadline;
            animator.advance_to(now);
        }
    }
    animator.preview(0, now);
    phases.push(idle);
    Ok(phases)
}

/// 実際のフレームを順に再生する。各コマの透過部分も置換し、髪や足の残像を防ぐ。
fn animation(phases: &[Phase<'_>]) -> Result<Vec<u8>, ::png::EncodingError> {
    let count = phases.iter().map(|(frames, _)| frames.len() as u32).sum();
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, SIDE as u32, SIDE as u32);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(count, 0)?;
    encoder.set_blend_op(BlendOp::Source)?;
    let mut writer = encoder.write_header()?;
    for &(frames, duration_ms) in phases {
        writer.set_frame_delay(duration_ms, 1000 * frames.len() as u16)?;
        for frame in frames {
            writer.write_image_data(&frame.pixels)?;
        }
    }
    writer.finish()?;
    Ok(bytes)
}

/// 左に待機、右に上段が歩行・下段が走行。縮小前に背景へ合成して半透明の縁も確認する。
fn sheet(drawings: &[Drawing]) -> Vec<u8> {
    const PAD: usize = 12;
    const CELL: usize = SIDE / 2;
    const BAND: usize = 2 * CELL + 3 * PAD;
    const WIDTH: usize = PAD + SIDE + PAD + (CELL + PAD) * WALK_COUNT;
    let mut out = Vec::with_capacity(WIDTH * BAND * 2 * 4);
    for (band, bg) in [[35u8, 34, 43], [246, 244, 244]].into_iter().enumerate() {
        out.extend([bg[0], bg[1], bg[2], 255].repeat(WIDTH * BAND));
        let rows = drawings[RUN_COUNT..RUN_COUNT + WALK_COUNT]
            .iter()
            .chain(&drawings[..RUN_COUNT])
            .chain([&drawings[MOTION_COUNT]]);
        for (i, frame) in rows.enumerate() {
            let (x, y, scale) = if i == WALK_COUNT + RUN_COUNT {
                (PAD, PAD + PAD / 2, 1)
            } else {
                (
                    SIDE + 2 * PAD + (i % WALK_COUNT) * (CELL + PAD),
                    PAD + (i / WALK_COUNT) * (CELL + PAD),
                    2,
                )
            };
            for row in 0..SIDE / scale {
                for col in 0..SIDE / scale {
                    let mut rgb = [0u32; 3];
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let src = ((row * scale + dy) * SIDE + col * scale + dx) * 4;
                            let px = &frame.pixels[src..src + 4];
                            let a = u32::from(px[3]);
                            for c in 0..3 {
                                rgb[c] += u32::from(px[c]) * a + u32::from(bg[c]) * (255 - a);
                            }
                        }
                    }
                    let div = (scale * scale * 255) as u32;
                    let dest = ((band * BAND + y + row) * WIDTH + x + col) * 4;
                    out[dest..dest + 3].copy_from_slice(&rgb.map(|v| ((v + div / 2) / div) as u8));
                }
            }
        }
    }
    crate::png::encode_rgba(WIDTH as u32, (BAND * 2) as u32, &out)
}

pub fn generate(root: &Path, id: &str, source: Option<&Path>) -> Result<(), String> {
    if !is_valid_id(id) {
        return Err("invalid character ID".into());
    }
    let pack = root.join("assets/characters").join(id);
    let manifest = Manifest::from_json(
        &fs::read_to_string(pack.join("manifest.json")).map_err(|e| e.to_string())?,
    )?;
    manifest.validate(id).map_err(|e| e.join(", "))?;
    // 不足ファイルや破損があるときは、既存のパックを書き換える前に止める。
    let drawings = read_drawings(source.unwrap_or(&pack), &manifest)?;
    let (walk_ms, run_ms) = if id == "mamehinata" {
        (1200, 560)
    } else {
        (WALK_PREVIEW_MS, RUN_PREVIEW_MS)
    };
    let walk = (&drawings[RUN_COUNT..RUN_COUNT + WALK_COUNT], walk_ms);
    let run = (&drawings[..RUN_COUNT], run_ms);
    let walk_apng = animation(&[walk]).map_err(|e| e.to_string())?;
    let run_apng = animation(&[run]).map_err(|e| e.to_string())?;
    let cycle = cycle_phases(&manifest, &drawings)?;
    let cycle_apng = animation(&cycle).map_err(|e| e.to_string())?;
    let cycle_ms: u32 = cycle.iter().map(|(_, ms)| u32::from(*ms)).sum();
    let write = |path: &Path, data: &[u8]| {
        fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
    };
    if source.is_some() {
        fs::create_dir_all(pack.join("frames")).map_err(|e| e.to_string())?;
        for drawing in &drawings {
            write(&pack.join(&drawing.name), &drawing.png)?;
        }
    }
    let target = root.join("target");
    fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    write(&target.join(format!("{id}-walk.apng")), &walk_apng)?;
    write(&target.join(format!("{id}-run.apng")), &run_apng)?;
    write(&target.join(format!("{id}-cycle.apng")), &cycle_apng)?;
    write(&target.join(format!("{id}-sheet.png")), &sheet(&drawings))?;
    println!(
        "{id}: walk {WALK_COUNT} frames / {walk_ms} ms, run {RUN_COUNT} frames / {run_ms} ms, jog {JOG_LEVELS} x {RUN_COUNT} frames, cycle {cycle_ms} ms. Wrote target/{id}-cycle.apng, walk/run previews and sheet"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 公開リポジトリだけでも、16 コマ形式の順序と APNG の再生を検査する。
    fn stride_manifest() -> Manifest {
        let mut m = Manifest::from_json(include_str!(
            "../../../assets/characters/placeholder/manifest.json"
        ))
        .unwrap();
        let paths = |gait: &str| {
            (0..RUN_COUNT)
                .map(|i| format!("frames/{gait}_{i:02}.png"))
                .collect()
        };
        m.frames = paths("run");
        m.walk_frames = paths("walk");
        m.jog_frames = (1..=JOG_LEVELS)
            .map(|n| paths(&format!("jog_{n}")))
            .collect();
        m.tint = Tint::None;
        m.frame_rate_scale = 2.5;
        m
    }

    #[test]
    #[ignore = "ローカルの制作パックで待機と歩き始めの重なりを検査する"]
    fn idle_and_first_step_share_the_same_silhouette() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/milfy/frames");
        let read = |name| decode(&fs::read(dir.join(name)).unwrap(), SIDE).unwrap();
        let idle = read("idle.png");
        let first = read("walk_00.png");
        // 半透明の髪も含めたシルエットの重なり。正面の待機絵では約48%、横向きは約80%。
        let (mut overlap, mut union) = (0u64, 0u64);
        for (&a, &b) in idle.iter().zip(&first).skip(3).step_by(4) {
            overlap += u64::from(a.min(b));
            union += u64::from(a.max(b));
        }
        assert!(
            overlap * 10 >= union * 7,
            "idle/walk overlap {overlap}/{union}"
        );
    }

    #[test]
    fn previews_replay_the_actual_frames_in_order_without_trails() {
        let manifest = stride_manifest();
        let drawings: Vec<_> = manifest
            .motion_files()
            .chain(&manifest.idle_frame)
            .enumerate()
            .map(|(i, name)| {
                // コマごとに違う位置に印を置き、前のコマの残像も検出する。
                let mut pixels = vec![0; SIDE * SIDE * 4];
                pixels[4 * (SIDE + i + 1) + 3] = 255;
                Drawing {
                    name: name.clone(),
                    png: Vec::new(),
                    pixels,
                }
            })
            .collect();
        check_replay(&manifest, &drawings);
    }

    #[test]
    #[ignore = "ローカルの制作パックでプレビューを検査する"]
    fn local_drawings_replay_in_order() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/milfy");
        let manifest =
            Manifest::from_json(&fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
        let drawings = read_drawings(&dir, &manifest).unwrap();
        check_replay(&manifest, &drawings);
    }

    fn check_replay(manifest: &Manifest, drawings: &[Drawing]) {
        check_preview(&[(
            &drawings[RUN_COUNT..RUN_COUNT + WALK_COUNT],
            WALK_PREVIEW_MS,
        )]);
        check_preview(&[(&drawings[..RUN_COUNT], RUN_PREVIEW_MS)]);
        let cycle = cycle_phases(manifest, drawings).unwrap();
        check_preview(&cycle);
        let duration: u32 = cycle.iter().map(|(_, ms)| u32::from(*ms)).sum();
        assert!((4000..=6000).contains(&duration));
        assert_eq!(cycle[0].0[0].name, "frames/idle.png");
        assert_eq!(cycle.last().unwrap().0[0].name, "frames/idle.png");
        let mut sequence = Vec::new();
        for (i, (frames, _)) in cycle[1..cycle.len() - 1].iter().enumerate() {
            let (step, frame) = frames[0].name.rsplit_once('_').unwrap();
            assert_eq!(frame, format!("{:02}.png", i % RUN_COUNT));
            sequence.push(step);
        }
        sequence.dedup();
        assert_eq!(
            sequence,
            [
                "frames/walk",
                "frames/jog_1",
                "frames/jog_2",
                "frames/jog_3",
                "frames/jog_4",
                "frames/jog_5",
                "frames/run",
                "frames/jog_5",
                "frames/jog_4",
                "frames/jog_3",
                "frames/jog_2",
                "frames/jog_1",
                "frames/walk",
            ]
        );
    }

    #[test]
    fn rejects_misordered_jog_frames_before_import() {
        let mut manifest = stride_manifest();
        manifest.jog_frames[2].swap(12, 13);
        assert!(matches!(read_drawings(Path::new("."), &manifest),
            Err(e) if e.contains("unexpected stride manifest")));
    }

    #[test]
    #[ignore = "ローカルの制作パックで歩幅とシルエットを検査する"]
    fn authored_gaits_keep_the_same_stride_and_avoid_sudden_silhouette_changes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters");
        for id in ["chocolat", "kipfel", "mamehinata", "rurune"] {
            let dir = root.join(id);
            let manifest =
                Manifest::from_json(&fs::read_to_string(dir.join("manifest.json")).unwrap())
                    .unwrap();
            let drawings = read_drawings(&dir, &manifest).unwrap();
            let banks: Vec<_> = drawings[..MOTION_COUNT].chunks_exact(RUN_COUNT).collect();
            let mut order = banks[1..].to_vec();
            order.push(banks[0]);
            // 全位相のアルファ差で同じ足運びを比較。途中に歩行→走行の直切替が戻るのを検出する。
            let distance = |a: &[Drawing], b: &[Drawing]| -> u64 {
                a.iter()
                    .zip(b)
                    .map(|(x, y)| {
                        x.pixels
                            .iter()
                            .zip(&y.pixels)
                            .skip(3)
                            .step_by(4)
                            .map(|(p, q)| u64::from(p.abs_diff(*q)))
                            .sum::<u64>()
                    })
                    .sum()
            };
            let full_change = distance(banks[1], banks[0]);
            for (stage, pair) in order.windows(2).enumerate() {
                let change = distance(pair[0], pair[1]);
                assert!(
                    change > 0 && change * 2 < full_change,
                    "{id} stage {stage}: {change} / {full_change}"
                );
            }
            let cycle = cycle_phases(&manifest, &drawings).unwrap();
            for (i, (pose, _)) in cycle[1..cycle.len() - 1].iter().enumerate() {
                assert!(
                    pose[0]
                        .name
                        .ends_with(&format!("_{:02}.png", i % RUN_COUNT)),
                    "{id} {}",
                    pose[0].name
                );
            }
        }
    }

    fn check_preview(phases: &[Phase<'_>]) {
        let data = animation(phases).unwrap();
        let mut reader = Decoder::new(Cursor::new(data)).read_info().unwrap();
        let ac = reader.info().animation_control.unwrap();
        let count = phases.iter().map(|(frames, _)| frames.len() as u32).sum();
        assert_eq!((ac.num_frames, ac.num_plays), (count, 0));
        let mut pixels = vec![0; SIDE * SIDE * 4];
        for &(frames, duration_ms) in phases {
            for frame in frames {
                reader.next_frame(&mut pixels).unwrap();
                let fc = reader.info().frame_control.unwrap();
                assert_eq!(fc.blend_op, BlendOp::Source);
                assert_eq!(
                    u32::from(fc.delay_num) * 1000 * frames.len() as u32,
                    u32::from(fc.delay_den) * u32::from(duration_ms)
                );
                assert!(pixels == frame.pixels, "{}", frame.name);
            }
        }
    }

    #[test]
    fn rejects_empty_or_clipped_drawings() {
        let mut rgba = vec![0; 16 * 16 * 4];
        let encode = |p: &[u8]| crate::png::encode_rgba(16, 16, p);
        assert!(decode(&encode(&rgba), 16).is_err());
        rgba[4 * (8 * 16 + 8) + 3] = 255;
        assert!(decode(&encode(&rgba), 16).is_ok());
        rgba[3] = 200;
        assert!(decode(&encode(&rgba), 16).is_err());
    }
}
