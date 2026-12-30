//! まめひなたの透過 PNG 連番の取り込み・背景透過切り抜き・動きの確認。
//!
//! * `cargo xtask gen-mamehinata` — 既存パックを検証し、`target/mamehinata-{walk,run}.apng` と
//!   `target/mamehinata-sheet.png` を出力する（パック内の画像は書き換えない）。
//! * `cargo xtask gen-mamehinata --from <dir>` — 切り出し済みの 256px フレーム群と 512px `preview.png` を検証して取り込む。
//! * `cargo xtask gen-mamehinata --raw <raw-dir>` — リポジトリ外の原画（`idle_raw.png`, `walk_sheet_raw.png`,
//!   `run_sheet_raw.png`）から背景フラッドフィル透過・白フリンジ除去・位置とスケール揃えを行い、パックと確認用画像を生成する。

use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::path::Path;

use ::png::{BitDepth, BlendOp, ColorType, Decoder, Encoder};
use natupulse_core::character::{Manifest, Scaling, Tint};

const SIDE: usize = 256;
const PREVIEW_SIDE: usize = 512;
const WALK_PREVIEW_MS: u16 = 1200;
const RUN_PREVIEW_MS: u16 = 560;

struct Drawing {
    name: String,
    png: Vec<u8>,
    pixels: Vec<u8>,
}

struct RawImage {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
    bg: [f32; 3],
}

fn decode_strict(data: &[u8], side: usize) -> Result<Vec<u8>, String> {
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

fn decode_any_png(path: &Path) -> Result<RawImage, String> {
    let data = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut decoder = Decoder::new(Cursor::new(&data));
    decoder.set_transformations(::png::Transformations::EXPAND | ::png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let buf_len = reader
        .output_buffer_size()
        .ok_or_else(|| format!("{}: output buffer size overflow", path.display()))?;
    let mut buf = vec![0; buf_len];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let w = info.width as usize;
    let h = info.height as usize;
    let bytes = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        ColorType::Rgba => bytes.to_vec(),
        ColorType::Rgb => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in bytes.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in bytes.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        ColorType::Grayscale => {
            let mut out = Vec::with_capacity(w * h * 4);
            for &g in bytes {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => {
            return Err(format!(
                "{}: unsupported color type {other:?}",
                path.display()
            ))
        }
    };
    Ok(RawImage {
        w,
        h,
        rgba,
        bg: [255.0, 255.0, 255.0],
    })
}

fn color_dist(px: &[u8], bg: [f32; 3]) -> f32 {
    let dr = px[0] as f32 - bg[0];
    let dg = px[1] as f32 - bg[1];
    let db = px[2] as f32 - bg[2];
    (dr * dr + dg * dg + db * db).sqrt()
}

/// 四隅近傍の平均色からスタジオ背景色（通常は白）を推定し、
/// 外周フラッドフィル＋閉領域背景ホール検出＋境界アンチエイリアスの白フリンジ除去を行う。
fn remove_white_background(img: &mut RawImage) {
    let (w, h) = (img.w, img.h);
    if w < 8 || h < 8 {
        return;
    }

    // 四隅 4×4 ピクセルの平均を背景基準色とする
    let mut sum = [0.0f32; 3];
    let mut cnt = 0.0f32;
    for &(ox, oy) in &[(0, 0), (w - 4, 0), (0, h - 4), (w - 4, h - 4)] {
        for dy in 0..4 {
            for dx in 0..4 {
                let i = ((oy + dy) * w + (ox + dx)) * 4;
                if img.rgba[i + 3] > 200 {
                    sum[0] += img.rgba[i] as f32;
                    sum[1] += img.rgba[i + 1] as f32;
                    sum[2] += img.rgba[i + 2] as f32;
                    cnt += 1.0;
                }
            }
        }
    }
    let bg = if cnt > 0.0 {
        [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt]
    } else {
        [255.0, 255.0, 255.0]
    };
    img.bg = bg;

    let bg_thresh = 34.0f32;
    let mut is_bg = vec![false; w * h];
    let mut queue = VecDeque::new();

    // 外周からフラッドフィル
    for x in 0..w {
        for y in [0, h - 1] {
            let idx = y * w + x;
            if img.rgba[idx * 4 + 3] < 16
                || color_dist(&img.rgba[idx * 4..idx * 4 + 4], bg) < bg_thresh
            {
                is_bg[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    for y in 0..h {
        for x in [0, w - 1] {
            let idx = y * w + x;
            if !is_bg[idx]
                && (img.rgba[idx * 4 + 3] < 16
                    || color_dist(&img.rgba[idx * 4..idx * 4 + 4], bg) < bg_thresh)
            {
                is_bg[idx] = true;
                queue.push_back((x, y));
            }
        }
    }

    while let Some((x, y)) = queue.pop_front() {
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w && ny < h {
                let nidx = ny * w + nx;
                if !is_bg[nidx] {
                    let p = &img.rgba[nidx * 4..nidx * 4 + 4];
                    if p[3] < 16 || color_dist(p, bg) < bg_thresh {
                        is_bg[nidx] = true;
                        queue.push_back((nx, ny));
                    }
                }
            }
        }
    }

    // 脚の交差や曲げた腕としっぽの間など、濃い輪郭線に囲まれた内部の白背景ホールも抜く。
    // ただし瞳ハイライト・白いヘアピン・白い内耳毛・襟元の紐を守るため、
    // 「純白コアを含む」かつ「境界の 2px 近傍の 78% 以上が暗い輪郭線」で判定し、
    // さらに極小の瞳ハイライト等は面積閾値で除外する。
    let mut visited = is_bg.clone();
    for sy in 2..h - 2 {
        for sx in 2..w - 2 {
            let sidx = sy * w + sx;
            if visited[sidx] {
                continue;
            }
            let sp = &img.rgba[sidx * 4..sidx * 4 + 4];
            if color_dist(sp, bg) >= 26.0 {
                continue;
            }
            let mut comp = Vec::new();
            let mut q = VecDeque::new();
            visited[sidx] = true;
            q.push_back((sx, sy));
            let mut border_total = 0usize;
            let mut border_dark_outline = 0usize;
            let mut min_bg_dist = f32::MAX;

            while let Some((cx, cy)) = q.pop_front() {
                let cidx = cy * w + cx;
                comp.push(cidx);
                min_bg_dist = min_bg_dist.min(color_dist(&img.rgba[cidx * 4..cidx * 4 + 4], bg));
                for (nx, ny) in [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ] {
                    if nx >= w || ny >= h {
                        continue;
                    }
                    let nidx = ny * w + nx;
                    let np = &img.rgba[nidx * 4..nidx * 4 + 4];
                    if color_dist(np, bg) < 28.0 {
                        if !visited[nidx] {
                            visited[nidx] = true;
                            q.push_back((nx, ny));
                        }
                    } else {
                        border_total += 1;
                        // JPEG のジャギー・アンチエイリアス中間画素を跨いで 2px 先の濃い輪郭線芯を検査する
                        let mut min_lum = 255.0f32;
                        for oy in -2isize..=2 {
                            for ox in -2isize..=2 {
                                let px_x = nx as isize + ox;
                                let px_y = ny as isize + oy;
                                if px_x >= 0 && px_x < w as isize && px_y >= 0 && px_y < h as isize
                                {
                                    let pi = (px_y as usize * w + px_x as usize) * 4;
                                    let lum = 0.299 * img.rgba[pi] as f32
                                        + 0.587 * img.rgba[pi + 1] as f32
                                        + 0.114 * img.rgba[pi + 2] as f32;
                                    min_lum = min_lum.min(lum);
                                }
                            }
                        }
                        if min_lum < 138.0 {
                            border_dark_outline += 1;
                        }
                    }
                }
            }

            // 瞳のダイヤ型白ハイライトや白いヘアピン、襟の白紐は小面積（原画解像度で ~140px 以下）または
            // 周囲に明るい色を含む。腕としっぽの間などの背景隙間は純白コアを持ち、より広い面積になる。
            let is_enclosed_bg = min_bg_dist < 4.5
                && comp.len() >= 190
                && border_total > 0
                && (border_dark_outline as f32 / border_total as f32) >= 0.80;

            if is_enclosed_bg {
                for idx in comp {
                    is_bg[idx] = true;
                }
            }
        }
    }

    // 背景ピクセルを完全透過にする
    for (idx, &bg_px) in is_bg.iter().enumerate() {
        if bg_px {
            img.rgba[idx * 4..idx * 4 + 4].copy_from_slice(&[0, 0, 0, 0]);
        }
    }

    // 背景に隣接する 1〜2px のアンチエイリアス境界ピクセルから白背景成分を逆算除去（デフリンジ）
    let mut edge_band = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if is_bg[idx] {
                continue;
            }
            let touches_bg = [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
                (x.wrapping_sub(1), y.wrapping_sub(1)),
                (x + 1, y.wrapping_sub(1)),
                (x.wrapping_sub(1), y + 1),
                (x + 1, y + 1),
            ]
            .into_iter()
            .any(|(nx, ny)| nx < w && ny < h && is_bg[ny * w + nx]);
            if touches_bg {
                edge_band[idx] = 1;
            }
        }
    }

    for (idx, &band) in edge_band.iter().enumerate() {
        if band == 0 {
            continue;
        }
        let px = &mut img.rgba[idx * 4..idx * 4 + 4];
        // 背景色からの最大チャンネル差で本来の線画不透明度を推定（外郭線は暗色なので差 175 以上で完全不透明）
        let diff = (bg[0] - px[0] as f32)
            .max(bg[1] - px[1] as f32)
            .max(bg[2] - px[2] as f32)
            .max(0.0);
        let alpha = (diff / 175.0).clamp(0.0, 1.0);
        if alpha < 0.04 {
            px.copy_from_slice(&[0, 0, 0, 0]);
        } else if alpha < 0.99 {
            for c in 0..3 {
                let unmixed = ((px[c] as f32 - bg[c] * (1.0 - alpha)) / alpha).clamp(0.0, 255.0);
                px[c] = unmixed.round() as u8;
            }
            px[3] = ((px[3] as f32 / 255.0) * alpha * 255.0).round() as u8;
        }
    }

    // 孤立した微小ゴミ（面積 24 ピクセル未満の浮遊ノイズ）を除去
    let mut seen = vec![false; w * h];
    for sy in 0..h {
        for sx in 0..w {
            let sidx = sy * w + sx;
            if seen[sidx] || img.rgba[sidx * 4 + 3] == 0 {
                continue;
            }
            let mut comp = Vec::new();
            let mut q = VecDeque::new();
            seen[sidx] = true;
            q.push_back((sx, sy));
            while let Some((cx, cy)) = q.pop_front() {
                comp.push(cy * w + cx);
                for (nx, ny) in [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ] {
                    if nx < w && ny < h {
                        let nidx = ny * w + nx;
                        if !seen[nidx] && img.rgba[nidx * 4 + 3] > 0 {
                            seen[nidx] = true;
                            q.push_back((nx, ny));
                        }
                    }
                }
            }
            if comp.len() < 24 {
                for idx in comp {
                    img.rgba[idx * 4..idx * 4 + 4].copy_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
    }
}

/// セル内の体幹背面（後ろ腕〜しっぽ〜ポニーテールの隙間）および下半身（脚・ストラップ間の隙間）に残った
/// 閉領域の白背景ポケットを安全に抜く。顔・瞳ハイライト・白ヘアピン・内耳毛・襟紐の領域は保護する。
fn punch_cell_enclosed_holes(img: &mut RawImage, cell: [usize; 4], bb: &BBox, bg: [f32; 3]) {
    let w = img.w;
    let bw = bb.width().max(1) as f32;
    let bh = bb.height().max(1) as f32;
    let mut visited = vec![false; (cell[2] - cell[0]) * (cell[3] - cell[1])];
    let cw = cell[2] - cell[0];

    let mut newly_bg = Vec::new();

    for sy in (cell[1] + 2)..cell[3].saturating_sub(2) {
        for sx in (cell[0] + 2)..cell[2].saturating_sub(2) {
            let lidx = (sy - cell[1]) * cw + (sx - cell[0]);
            if visited[lidx] {
                continue;
            }
            let gidx = sy * w + sx;
            let sp = &img.rgba[gidx * 4..gidx * 4 + 4];
            let sp_warmth = sp[0] as i32 - sp[2] as i32;
            if sp[3] == 0 || color_dist(sp, bg) >= 16.0 || sp_warmth.abs() > 9 {
                continue;
            }

            let mut comp = Vec::new();
            let mut q = VecDeque::new();
            visited[lidx] = true;
            q.push_back((sx, sy));
            let mut min_bg_dist = f32::MAX;
            let mut sum_x = 0.0f64;
            let mut sum_y = 0.0f64;
            let mut border_total = 0usize;
            let mut border_dark = 0usize;
            let mut border_warm_fur = 0usize;

            while let Some((cx, cy)) = q.pop_front() {
                let c_gidx = cy * w + cx;
                comp.push((cx, cy, c_gidx));
                sum_x += cx as f64;
                sum_y += cy as f64;
                min_bg_dist =
                    min_bg_dist.min(color_dist(&img.rgba[c_gidx * 4..c_gidx * 4 + 4], bg));

                for (nx, ny) in [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ] {
                    if nx < cell[0] || nx >= cell[2] || ny < cell[1] || ny >= cell[3] {
                        continue;
                    }
                    let n_lidx = (ny - cell[1]) * cw + (nx - cell[0]);
                    let n_gidx = ny * w + nx;
                    let np = &img.rgba[n_gidx * 4..n_gidx * 4 + 4];
                    let np_warmth = np[0] as i32 - np[2] as i32;
                    if np[3] > 0 && color_dist(np, bg) < 17.0 && np_warmth.abs() <= 9 {
                        if !visited[n_lidx] {
                            visited[n_lidx] = true;
                            q.push_back((nx, ny));
                        }
                    } else if np[3] == 0 {
                        border_total += 1;
                        border_dark += 1;
                    } else {
                        border_total += 1;
                        let mut min_lum = 255.0f32;
                        let mut max_warmth = 0i32;
                        for oy in -2isize..=2 {
                            for ox in -2isize..=2 {
                                let px_x = (nx as isize + ox)
                                    .clamp(cell[0] as isize, cell[2] as isize - 1)
                                    as usize;
                                let px_y = (ny as isize + oy)
                                    .clamp(cell[1] as isize, cell[3] as isize - 1)
                                    as usize;
                                let pi = (px_y * w + px_x) * 4;
                                if img.rgba[pi + 3] > 0 {
                                    let lum = 0.299 * img.rgba[pi] as f32
                                        + 0.587 * img.rgba[pi + 1] as f32
                                        + 0.114 * img.rgba[pi + 2] as f32;
                                    min_lum = min_lum.min(lum);
                                    max_warmth = max_warmth
                                        .max(img.rgba[pi] as i32 - img.rgba[pi + 2] as i32);
                                }
                            }
                        }
                        if min_lum < 175.0 {
                            border_dark += 1;
                        } else if max_warmth >= 12 {
                            border_warm_fur += 1;
                        }
                    }
                }
            }

            if comp.len() < 12 || min_bg_dist >= 6.5 || border_total == 0 {
                continue;
            }
            let mean_x = (sum_x / comp.len() as f64) as f32;
            let mean_y = (sum_y / comp.len() as f64) as f32;
            let rel_y = (mean_y - bb.y0 as f32) / bh;
            // 背面隙間ゾーン（後ろ腕・バッグ・しっぽ間：暗い輪郭線＋しっぽ上縁のクリーム毛で囲まれる）
            // 白い袖のハイライトはクールグレーの袖影（max_warmth < 12 かつ min_lum >= 175）に接するため除外される！
            let in_back_gap_zone = mean_x < bb.core_cx - 0.08 * bw && rel_y > 0.34 && rel_y < 0.72;
            let in_lower_gap_zone = rel_y >= 0.60;

            let dark_ratio = border_dark as f32 / border_total as f32;
            let back_enclosed_ratio = (border_dark + border_warm_fur) as f32 / border_total as f32;

            let should_punch =
                (in_back_gap_zone && dark_ratio >= 0.35 && back_enclosed_ratio >= 0.80)
                    || (in_lower_gap_zone && dark_ratio >= 0.76);

            if should_punch {
                for &(cx, cy, gidx) in &comp {
                    img.rgba[gidx * 4..gidx * 4 + 4].copy_from_slice(&[0, 0, 0, 0]);
                    newly_bg.push((cx, cy));
                }
            }
        }
    }

    // 新たに抜いた穴の周囲 1px も白フリンジを逆算除去する
    for (bx, by) in newly_bg {
        for (nx, ny) in [
            (bx.wrapping_sub(1), by),
            (bx + 1, by),
            (bx, by.wrapping_sub(1)),
            (bx, by + 1),
            (bx.wrapping_sub(1), by.wrapping_sub(1)),
            (bx + 1, by.wrapping_sub(1)),
            (bx.wrapping_sub(1), by + 1),
            (bx + 1, by + 1),
        ] {
            if nx >= cell[0] && nx < cell[2] && ny >= cell[1] && ny < cell[3] {
                let idx = ny * w + nx;
                let px = &mut img.rgba[idx * 4..idx * 4 + 4];
                if px[3] == 0 {
                    continue;
                }
                let diff = (bg[0] - px[0] as f32)
                    .max(bg[1] - px[1] as f32)
                    .max(bg[2] - px[2] as f32)
                    .max(0.0);
                let alpha = (diff / 165.0).clamp(0.0, 1.0);
                if alpha < 0.06 {
                    px.copy_from_slice(&[0, 0, 0, 0]);
                } else if alpha < 0.99 {
                    for c in 0..3 {
                        let unmixed =
                            ((px[c] as f32 - bg[c] * (1.0 - alpha)) / alpha).clamp(0.0, 255.0);
                        px[c] = unmixed.round() as u8;
                    }
                    px[3] = ((px[3] as f32 / 255.0) * alpha * 255.0).round() as u8;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct BBox {
    x0: usize,
    y0: usize,
    x1: usize, // exclusive
    y1: usize, // exclusive
    core_cx: f32,
    head_span: f32,
}

impl BBox {
    fn width(&self) -> usize {
        self.x1.saturating_sub(self.x0)
    }
    fn height(&self) -> usize {
        self.y1.saturating_sub(self.y0)
    }
}

/// 指定セル範囲 `[cx0..cx1, cy0..cy1]` 内の不透明領域の外接矩形と、
/// 上半身〜頭部（上側 60%）の水平重心 `core_cx`（しっぽや振り足の左右差に振られない体幹中心）を求める。
fn measure_cell(
    img: &RawImage,
    cx0: usize,
    cy0: usize,
    cx1: usize,
    cy1: usize,
) -> Result<BBox, String> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for y in cy0..cy1 {
        for x in cx0..cx1 {
            let a = img.rgba[(y * img.w + x) * 4 + 3];
            if a >= 20 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x0 >= x1 || y0 >= y1 {
        return Err(format!("empty sprite cell ({cx0}..{cx1}, {cy0}..{cy1})"));
    }

    // 上側 58%（頭部・胴体中心、後ろへ伸びるしっぽや前後の足先の影響を抑える）の水平重心を計算
    let core_y_end = y0 + ((y1 - y0) * 58 / 100).max(1);
    let mut wx_sum = 0.0f64;
    let mut w_sum = 0.0f64;
    for y in y0..core_y_end {
        for x in x0..x1 {
            let a = img.rgba[(y * img.w + x) * 4 + 3] as f64;
            if a >= 64.0 {
                wx_sum += (x as f64 + 0.5) * a;
                w_sum += a;
            }
        }
    }
    let core_cx = if w_sum > 0.0 {
        (wx_sum / w_sum) as f32
    } else {
        0.5 * (x0 + x1) as f32
    };

    // 頭部（バイザー〜頬帯：上端から 16%..40%）の平均横幅を測り、シート間の頭身誤差を補正できるようにする
    let hy0 = y0 + (y1 - y0) * 16 / 100;
    let hy1 = (y0 + (y1 - y0) * 40 / 100).max(hy0 + 1);
    let mut span_sum = 0.0f32;
    let mut span_rows = 0.0f32;
    for y in hy0..hy1 {
        let mut lx = usize::MAX;
        let mut rx = 0usize;
        for x in x0..x1 {
            if img.rgba[(y * img.w + x) * 4 + 3] >= 64 {
                lx = lx.min(x);
                rx = rx.max(x + 1);
            }
        }
        if rx > lx {
            span_sum += (rx - lx) as f32;
            span_rows += 1.0;
        }
    }
    let head_span = if span_rows > 0.0 {
        span_sum / span_rows
    } else {
        (x1 - x0) as f32 * 0.6
    };

    Ok(BBox {
        x0,
        y0,
        x1,
        y1,
        core_cx,
        head_span,
    })
}

/// 理想分割位置 `target` の前後 `±search` ピクセルで最も不透明ピクセルが少ない谷の位置を探す。
fn find_valley_x(img: &RawImage, y0: usize, y1: usize, target: usize, search: usize) -> usize {
    let lo = target.saturating_sub(search).max(1);
    let hi = (target + search).min(img.w.saturating_sub(2));
    (lo..=hi)
        .min_by_key(|&x| {
            let count: usize = (y0..y1)
                .filter(|&y| img.rgba[(y * img.w + x) * 4 + 3] >= 16)
                .count();
            (count, x.abs_diff(target))
        })
        .unwrap_or(target)
}

fn find_valley_y(img: &RawImage, target: usize, search: usize) -> usize {
    let lo = target.saturating_sub(search).max(1);
    let hi = (target + search).min(img.h.saturating_sub(2));
    (lo..=hi)
        .min_by_key(|&y| {
            let count: usize = (0..img.w)
                .filter(|&x| img.rgba[(y * img.w + x) * 4 + 3] >= 16)
                .count();
            (count, y.abs_diff(target))
        })
        .unwrap_or(target)
}

/// 4 列 × 2 段のスプライトシートを谷位置で安全に 8 コマへ切り分ける。
fn split_grid_4x2(img: &RawImage) -> Result<Vec<([usize; 4], BBox)>, String> {
    let mid_y = find_valley_y(img, img.h / 2, img.h / 10);
    let row_ranges = [(0, mid_y), (mid_y, img.h)];
    let mut cells = Vec::with_capacity(8);
    for (ry0, ry1) in row_ranges {
        let sx = img.w / 14;
        let c1 = find_valley_x(img, ry0, ry1, img.w / 4, sx);
        let c2 = find_valley_x(img, ry0, ry1, img.w / 2, sx);
        let c3 = find_valley_x(img, ry0, ry1, img.w * 3 / 4, sx);
        for (rx0, rx1) in [(0, c1), (c1, c2), (c2, c3), (c3, img.w)] {
            let bbox = measure_cell(img, rx0, ry0, rx1, ry1)?;
            cells.push(([rx0, ry0, rx1, ry1], bbox));
        }
    }
    Ok(cells)
}

/// 乗算済みアルファの面積平均＋双線形フィルタで、指定キャンバス上へ滑らかに縮小配置する。
/// 外周 4 ピクセルの安全マージンを強制し、`decode_strict` の端接触エラーを確実に防ぐ。
fn place_scaled(
    img: &RawImage,
    cell: [usize; 4],
    src_anchor: (f32, f32),
    scale: f32,
    dst_side: usize,
    dst_anchor: (f32, f32),
) -> Vec<u8> {
    let (src_anchor_x, src_bottom_y) = src_anchor;
    let (dst_anchor_x, dst_bottom_y) = dst_anchor;
    let mut out = vec![0u8; dst_side * dst_side * 4];
    let inv_scale = 1.0 / scale;
    // 縮小率に応じたスーパーサンプリング数（4×4 または 3×3）
    let ss = if inv_scale >= 2.2 { 4usize } else { 3usize };
    let ss_f = ss as f32;
    let margin = 4usize;

    for dy in margin..dst_side - margin {
        for dx in margin..dst_side - margin {
            let mut acc = [0.0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let sub_dx = dx as f32 + (sx as f32 + 0.5) / ss_f;
                    let sub_dy = dy as f32 + (sy as f32 + 0.5) / ss_f;
                    let src_x = src_anchor_x + (sub_dx - dst_anchor_x) * inv_scale - 0.5;
                    let src_y = src_bottom_y + (sub_dy - dst_bottom_y) * inv_scale - 0.5;

                    let ix = src_x.floor() as isize;
                    let iy = src_y.floor() as isize;
                    let fx = src_x - ix as f32;
                    let fy = src_y - iy as f32;

                    for (oy, wy) in [(0isize, 1.0 - fy), (1isize, fy)] {
                        let py = iy + oy;
                        if py < cell[1] as isize || py >= cell[3] as isize {
                            continue;
                        }
                        for (ox, wx) in [(0isize, 1.0 - fx), (1isize, fx)] {
                            let px = ix + ox;
                            if px < cell[0] as isize || px >= cell[2] as isize {
                                continue;
                            }
                            let w = wx * wy;
                            let si = (py as usize * img.w + px as usize) * 4;
                            let a = (img.rgba[si + 3] as f32 / 255.0) * w;
                            acc[0] += (img.rgba[si] as f32 / 255.0) * a;
                            acc[1] += (img.rgba[si + 1] as f32 / 255.0) * a;
                            acc[2] += (img.rgba[si + 2] as f32 / 255.0) * a;
                            acc[3] += a;
                        }
                    }
                }
            }
            let total = (ss * ss) as f32;
            let a = (acc[3] / total).clamp(0.0, 1.0);
            if a >= 1.0 / 255.0 {
                let di = (dy * dst_side + dx) * 4;
                for c in 0..3 {
                    let v = (acc[c] / total / a).clamp(0.0, 1.0);
                    out[di + c] = (v * 255.0).round() as u8;
                }
                out[di + 3] = (a * 255.0).round() as u8;
            }
        }
    }
    out
}

fn encode_png_rgba(side: usize, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    {
        let mut enc = Encoder::new(&mut bytes, side as u32, side as u32);
        enc.set_color(ColorType::Rgba);
        enc.set_depth(BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

/// 原画ディレクトリ（`idle_raw.png`, `walk_sheet_raw.png`, `run_sheet_raw.png`）から
/// パック用の全透過 PNG を生成し、`raw_dir/extracted/` に書き出したうえで `--from` 検証を通して取り込む。
fn import_from_raw(root: &Path, raw_dir: &Path) -> Result<(), String> {
    let mut idle_img = decode_any_png(&raw_dir.join("idle_raw.png"))?;
    let mut walk_img = decode_any_png(&raw_dir.join("walk_sheet_raw.png"))?;
    let mut run_img = decode_any_png(&raw_dir.join("run_sheet_raw.png"))?;

    remove_white_background(&mut idle_img);
    remove_white_background(&mut walk_img);
    remove_white_background(&mut run_img);

    let extracted = raw_dir.join("extracted");
    fs::create_dir_all(extracted.join("frames")).map_err(|e| e.to_string())?;

    // 1. 待機フレーム（256×256）と単体プレビュー（512×512）
    let idle_cell = [0, 0, idle_img.w, idle_img.h];
    let idle_bb = measure_cell(&idle_img, 0, 0, idle_img.w, idle_img.h)?;
    let idle_bg = idle_img.bg;
    punch_cell_enclosed_holes(&mut idle_img, idle_cell, &idle_bb, idle_bg);
    let target_h = 216.0f32; // 256px 内に上下とも十分な余白を持たせた標準身長
    let idle_scale = (target_h / idle_bb.height() as f32).min(220.0 / idle_bb.width() as f32);
    let idle_cx = 0.5 * (idle_bb.x0 + idle_bb.x1) as f32;
    let idle_rgba = place_scaled(
        &idle_img,
        idle_cell,
        (idle_cx, idle_bb.y1 as f32),
        idle_scale,
        SIDE,
        (128.0, 240.0),
    );
    fs::write(
        extracted.join("frames/idle.png"),
        encode_png_rgba(SIDE, &idle_rgba)?,
    )
    .map_err(|e| e.to_string())?;

    let preview_rgba = place_scaled(
        &idle_img,
        idle_cell,
        (idle_cx, idle_bb.y1 as f32),
        idle_scale * 2.0,
        PREVIEW_SIDE,
        (256.0, 480.0),
    );
    fs::write(
        extracted.join("preview.png"),
        encode_png_rgba(PREVIEW_SIDE, &preview_rgba)?,
    )
    .map_err(|e| e.to_string())?;

    // 2. 歩行 8 コマ：頭部横幅も加味してシート混在時のサイズ差を吸収し、足裏を y=240 付近に揃える
    let walk_cells = split_grid_4x2(&walk_img)?;
    let walk_bg = walk_img.bg;
    for (cell, bb) in &walk_cells {
        punch_cell_enclosed_holes(&mut walk_img, *cell, bb, walk_bg);
    }
    let mut walk_heights: Vec<usize> = walk_cells.iter().map(|(_, b)| b.height()).collect();
    walk_heights.sort_unstable();
    let walk_med_h = walk_heights[walk_heights.len() / 2] as f32;
    let mut walk_heads: Vec<f32> = walk_cells.iter().map(|(_, b)| b.head_span).collect();
    walk_heads.sort_by(|a, b| a.total_cmp(b));
    let walk_med_head = walk_heads[walk_heads.len() / 2];
    let walk_max_w = walk_cells.iter().map(|(_, b)| b.width()).max().unwrap_or(1) as f32;
    let walk_base_scale = (target_h / walk_med_h).min(224.0 / walk_max_w);

    for (i, (cell, bb)) in walk_cells.iter().enumerate() {
        let head_corr = (walk_med_head / bb.head_span).clamp(0.93, 1.07);
        let frame_scale = (walk_base_scale * head_corr).min(228.0 / bb.width() as f32);
        let bob = match i % 4 {
            0 => 0.0,
            1 => 2.0,
            2 => -1.5,
            _ => -1.0,
        };
        let rgba = place_scaled(
            &walk_img,
            *cell,
            (bb.core_cx, bb.y1 as f32),
            frame_scale,
            SIDE,
            (134.0, 240.0 + bob),
        );
        fs::write(
            extracted.join(format!("frames/walk_{i:02}.png")),
            encode_png_rgba(SIDE, &rgba)?,
        )
        .map_err(|e| e.to_string())?;
    }

    // 3. 走行 8 コマ：空中跳躍フレーム（frame 3, 7）では足元を浮かせてダイナミックなジャンプ感を表現する
    let run_cells = split_grid_4x2(&run_img)?;
    let run_bg = run_img.bg;
    for (cell, bb) in &run_cells {
        punch_cell_enclosed_holes(&mut run_img, *cell, bb, run_bg);
    }
    let mut run_heights: Vec<usize> = run_cells.iter().map(|(_, b)| b.height()).collect();
    run_heights.sort_unstable();
    let run_med_h = run_heights[run_heights.len() / 2] as f32;
    let run_max_w = run_cells.iter().map(|(_, b)| b.width()).max().unwrap_or(1) as f32;
    let run_scale = ((target_h - 4.0) / run_med_h).min(226.0 / run_max_w);

    for (i, (cell, bb)) in run_cells.iter().enumerate() {
        let jump_offset = match i % 4 {
            0 => 0.0,   // 着地
            1 => 3.5,   // 沈み込みドライブ
            2 => -3.0,  // 蹴り出し
            _ => -10.0, // 空中ジャンプ！
        };
        let rgba = place_scaled(
            &run_img,
            *cell,
            (bb.core_cx, bb.y1 as f32),
            run_scale,
            SIDE,
            (136.0, 240.0 + jump_offset),
        );
        fs::write(
            extracted.join(format!("frames/run_{i:02}.png")),
            encode_png_rgba(SIDE, &rgba)?,
        )
        .map_err(|e| e.to_string())?;
    }

    generate(root, Some(&extracted))
}

fn read_drawings(dir: &Path, manifest: &Manifest) -> Result<Vec<Drawing>, String> {
    let walk_count = manifest.walk_frames.len();
    let run_count = manifest.frames.len();
    if manifest.id != "mamehinata"
        || manifest.rights_id != "mamehinata"
        || walk_count < 2
        || run_count < 2
        || manifest.idle_frame.as_deref() != Some("frames/idle.png")
        || manifest.scaling != Scaling::Smooth
        || manifest.tint != Tint::None
    {
        return Err("unexpected Mamehinata manifest or playback settings".into());
    }
    let paths: Vec<String> = manifest
        .walk_frames
        .iter()
        .chain(manifest.frames.iter())
        .cloned()
        .collect();
    let mut drawings: Vec<Drawing> = Vec::new();
    for name in paths
        .into_iter()
        .chain(["frames/idle.png".into(), "preview.png".into()])
    {
        let path = dir.join(&name);
        let png = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let side = if name == "preview.png" {
            PREVIEW_SIDE
        } else {
            SIDE
        };
        let pixels = decode_strict(&png, side).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(other) = drawings.iter().find(|d| d.pixels == pixels) {
            return Err(format!("{name} duplicates {}", other.name));
        }
        drawings.push(Drawing { name, png, pixels });
    }
    Ok(drawings)
}

fn animation(frames: &[Drawing], loop_ms: u16) -> Result<Vec<u8>, ::png::EncodingError> {
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, SIDE as u32, SIDE as u32);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(frames.len() as u32, 0)?;
    encoder.set_frame_delay(loop_ms, 1000 * frames.len() as u16)?;
    encoder.set_blend_op(BlendOp::Source)?;
    let mut writer = encoder.write_header()?;
    for frame in frames {
        writer.write_image_data(&frame.pixels)?;
    }
    writer.finish()?;
    Ok(bytes)
}

/// 左に待機（256px）、右の上段に歩行・下段に走行（128px）をダーク背景・ライト背景の 2 バンドで並べる。
fn sheet(drawings: &[Drawing], walk_count: usize, run_count: usize) -> Vec<u8> {
    const PAD: usize = 12;
    const CELL: usize = SIDE / 2;
    const BAND: usize = 2 * CELL + 3 * PAD;
    let cols = walk_count.max(run_count);
    let width = PAD + SIDE + PAD + (CELL + PAD) * cols;
    let mut out = Vec::with_capacity(width * BAND * 2 * 4);

    for (band, bg) in [[30u8, 34, 43], [244, 245, 247]].into_iter().enumerate() {
        out.extend([bg[0], bg[1], bg[2], 255].repeat(width * BAND));
        let idle = &drawings[walk_count + run_count];
        let mut items: Vec<(&Drawing, usize, usize, usize)> = vec![(idle, PAD, PAD + PAD / 2, 1)];
        for (i, d) in drawings[..walk_count].iter().enumerate() {
            items.push((d, SIDE + 2 * PAD + i * (CELL + PAD), PAD, 2));
        }
        for (i, d) in drawings[walk_count..walk_count + run_count]
            .iter()
            .enumerate()
        {
            items.push((d, SIDE + 2 * PAD + i * (CELL + PAD), 2 * PAD + CELL, 2));
        }

        for (frame, x, y, scale) in items {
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
                    let dest = ((band * BAND + y + row) * width + x + col) * 4;
                    out[dest..dest + 3].copy_from_slice(&rgb.map(|v| ((v + div / 2) / div) as u8));
                }
            }
        }
    }
    crate::png::encode_rgba(width as u32, (BAND * 2) as u32, &out)
}

pub fn generate(root: &Path, source: Option<&Path>) -> Result<(), String> {
    let pack = root.join("assets/characters/mamehinata");
    let manifest = Manifest::from_json(
        &fs::read_to_string(pack.join("manifest.json")).map_err(|e| e.to_string())?,
    )?;
    manifest.validate("mamehinata").map_err(|e| e.join(", "))?;
    // 関節で描いた小走りを古い歩行・走行だけのセットで消さない。
    if !manifest.jog_frames.is_empty() {
        return crate::gaits::generate(root, "mamehinata", source);
    }
    let walk_count = manifest.walk_frames.len();
    let run_count = manifest.frames.len();
    let drawings = read_drawings(source.unwrap_or(&pack), &manifest)?;
    let walk_apng =
        animation(&drawings[..walk_count], WALK_PREVIEW_MS).map_err(|e| e.to_string())?;
    let run_apng = animation(
        &drawings[walk_count..walk_count + run_count],
        RUN_PREVIEW_MS,
    )
    .map_err(|e| e.to_string())?;
    let write = |path: &Path, data: &[u8]| {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
    };
    if source.is_some() {
        let frames_dir = pack.join("frames");
        if frames_dir.exists() {
            fs::remove_dir_all(&frames_dir).map_err(|e| e.to_string())?;
        }
        for drawing in &drawings {
            write(&pack.join(&drawing.name), &drawing.png)?;
        }
    }
    let target = root.join("target");
    fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    write(&target.join("mamehinata-walk.apng"), &walk_apng)?;
    write(&target.join("mamehinata-run.apng"), &run_apng)?;
    write(
        &target.join("mamehinata-sheet.png"),
        &sheet(&drawings, walk_count, run_count),
    )?;
    println!(
        "Mamehinata: walk {walk_count} frames / {WALK_PREVIEW_MS} ms, run {run_count} frames / {RUN_PREVIEW_MS} ms. Wrote target/mamehinata-walk.apng, target/mamehinata-run.apng and target/mamehinata-sheet.png"
    );
    Ok(())
}

pub fn run_cli(root: &Path, args: &[String]) -> Result<(), String> {
    match args {
        [] => generate(root, None),
        [flag, input] if flag == "--from" => generate(root, Some(Path::new(input))),
        [flag, input] if flag == "--raw" => import_from_raw(root, Path::new(input)),
        _ => Err("usage: cargo xtask gen-mamehinata [--from <dir> | --raw <raw-dir>]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "ローカルの制作パックで歩行・走行プレビューを検査する"]
    fn walk_and_run_previews_replay_actual_frames_without_trails() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/mamehinata");
        let manifest =
            Manifest::from_json(&fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
        let drawings = read_drawings(&dir, &manifest).unwrap();
        let walk_count = manifest.walk_frames.len();
        let run_count = manifest.frames.len();

        for (slice, ms) in [
            (&drawings[..walk_count], WALK_PREVIEW_MS),
            (
                &drawings[walk_count..walk_count + run_count],
                RUN_PREVIEW_MS,
            ),
        ] {
            let data = animation(slice, ms).unwrap();
            let mut reader = Decoder::new(Cursor::new(data)).read_info().unwrap();
            let ac = reader.info().animation_control.unwrap();
            assert_eq!((ac.num_frames, ac.num_plays), (slice.len() as u32, 0));
            let mut pixels = vec![0; SIDE * SIDE * 4];
            for frame in slice {
                reader.next_frame(&mut pixels).unwrap();
                let fc = reader.info().frame_control.unwrap();
                assert_eq!(fc.blend_op, BlendOp::Source);
                assert!(pixels == frame.pixels, "{}", frame.name);
            }
        }
    }
}
