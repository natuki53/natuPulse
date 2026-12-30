//! キャラクターフレームの読み込みと HICON の生成。
//!
//! * PNG は WIC で 1 度だけデコードし、表示サイズへ縮小・配色処理してから HICON にする。
//! * HICON はキャラクター・サイズ・配色が変わるまで再利用する（毎フレームのデコードやディスク I/O はしない）。
//! * 中間の GDI ビットマップは HICON 作成直後に解放し、HICON は Drop で DestroyIcon する。

use natupulse_core::character::{Scaling, Tint};
use windows::core::HSTRING;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapInterpolationModeNearestNeighbor, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

use crate::characters::CharacterPack;

const MAX_FRAME_SIDE: u32 = 512;

/// 所有権付き HICON。
pub struct OwnedIcon(pub HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: CreateIconIndirect で作ったアイコンを一度だけ破棄する。
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

pub struct FrameSet {
    /// 走行・歩行・小走りの順で並べたアイコン配列。
    pub frames: Vec<OwnedIcon>,
    pub idle: OwnedIcon,
}

/// BGRA（ストレートアルファ、上から下）から HICON を作る。
fn icon_from_bgra(size: u32, bgra: &[u8]) -> Result<OwnedIcon, String> {
    assert_eq!(bgra.len(), (size * size * 4) as usize);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: 生成したビットマップは関数内で必ず DeleteObject する。
    unsafe {
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| e.to_string())?;
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(color.0));
            return Err("CreateDIBSection returned no bits".into());
        }
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, (size * size * 4) as usize);
        let mask_row = size.div_ceil(16) * 2;
        let zeros = vec![0u8; (mask_row * size) as usize];
        let mask: HBITMAP = CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            Some(zeros.as_ptr() as *const _),
        );
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(HGDIOBJ(mask.0));
        let _ = DeleteObject(HGDIOBJ(color.0));
        icon.map(OwnedIcon).map_err(|e| e.to_string())
    }
}

struct Decoder {
    factory: IWICImagingFactory,
}

impl Decoder {
    fn new() -> Result<Self, String> {
        // SAFETY: COM はメインスレッドで初期化済み。
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| e.to_string())?;
        Ok(Self { factory })
    }

    /// PNG を乗算済み BGRA の画像として開く。
    fn open(&self, path: &std::path::Path) -> Result<IWICBitmapSource, String> {
        let err = |e: windows::core::Error| format!("{}: {e}", path.display());
        // SAFETY: WIC オブジェクトは COM 参照カウントで管理される。
        unsafe {
            let decoder = self
                .factory
                .CreateDecoderFromFilename(
                    &HSTRING::from(path.as_os_str()),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )
                .map_err(err)?;
            let frame = decoder.GetFrame(0).map_err(err)?;
            let converter = self.factory.CreateFormatConverter().map_err(err)?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .map_err(err)?;
            Ok(converter.into())
        }
    }

    fn resize(
        &self,
        mut source: IWICBitmapSource,
        crop: Option<WICRect>,
        size: u32,
        scaling: Scaling,
    ) -> windows::core::Result<Vec<u8>> {
        // SAFETY: 切り出し範囲は画像内。WIC は元画像への参照を保持する。
        unsafe {
            if let Some(rect) = crop {
                let clipper = self.factory.CreateBitmapClipper()?;
                clipper.Initialize(&source, &rect)?;
                source = clipper.into();
            }
            let (mut w, mut h) = (0u32, 0u32);
            source.GetSize(&mut w, &mut h)?;
            let source: IWICBitmapSource = if w == size && h == size {
                source
            } else {
                let scaler = self.factory.CreateBitmapScaler()?;
                let mode = match scaling {
                    Scaling::Pixel => WICBitmapInterpolationModeNearestNeighbor,
                    Scaling::Smooth => WICBitmapInterpolationModeHighQualityCubic,
                };
                scaler.Initialize(&source, size, size, mode)?;
                scaler.into()
            };
            let mut buf = vec![0u8; (size * size * 4) as usize];
            source.CopyPixels(std::ptr::null(), size * 4, &mut buf)?;
            Ok(buf)
        }
    }
}

/// 待機・走行の全コマに共通する透明な余白だけを除く。右端・下端は範囲外。
struct Bounds {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Bounds {
    fn new() -> Self {
        Self {
            left: i32::MAX,
            top: i32::MAX,
            right: 0,
            bottom: 0,
        }
    }

    fn include(&mut self, pixels: &[u8], side: i32) {
        // 既に外接矩形の中にある画素は、後続のコマで調べ直す必要がない。
        const EMPTY_ROW: [u8; MAX_FRAME_SIDE as usize * 4] = [0; MAX_FRAME_SIDE as usize * 4];
        for (y, row) in pixels.chunks_exact(side as usize * 4).enumerate() {
            let y = y as i32;
            let outside = y < self.top || y >= self.bottom;
            let limit = if outside { side } else { self.left } as usize * 4;
            if row[..limit] != EMPTY_ROW[..limit] {
                if let Some(x) = row[..limit].chunks_exact(4).position(|px| px[3] != 0) {
                    self.left = self.left.min(x as i32);
                    self.top = self.top.min(y);
                    self.bottom = self.bottom.max(y + 1);
                }
            } else if outside {
                continue;
            }
            let tail = &row[self.right as usize * 4..];
            if tail != &EMPTY_ROW[..tail.len()] {
                if let Some(x) = tail.chunks_exact(4).rposition(|px| px[3] != 0) {
                    self.right += x as i32 + 1;
                }
            }
        }
    }

    fn square(&self, side: i32) -> Option<WICRect> {
        let span = (self.right - self.left).max(self.bottom - self.top);
        if span <= 0 || span >= side {
            return None;
        }
        let center = |lo: i32, hi: i32| ((lo + hi - span) / 2).clamp(0, side - span);
        Some(WICRect {
            X: center(self.left, self.right),
            Y: center(self.top, self.bottom),
            Width: span,
            Height: span,
        })
    }
}

/// 乗算済み BGRA をアイコン用のストレートアルファに変換し、必要なら単色化する。
fn finish_pixels(buf: &mut [u8], tint: Option<[u8; 3]>) {
    for px in buf.chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            px[..3].copy_from_slice(&[0, 0, 0]);
            continue;
        }
        match tint {
            Some([r, g, b]) => {
                px[0] = b;
                px[1] = g;
                px[2] = r;
            }
            None => {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                }
            }
        }
    }
}

/// 切り替え時だけ元画像と切り出し範囲を共有する。常駐中は縮小済みの画像だけを残す。
pub struct DecodedFrames {
    decoder: Decoder,
    sources: Vec<IWICBitmapSource>,
    crop: Option<WICRect>,
    scaling: Scaling,
    tint: Tint,
    generate_jog: Option<usize>,
}

impl DecodedFrames {
    pub fn open(pack: &CharacterPack) -> Result<Self, String> {
        let decoder = Decoder::new()?;
        let m = &pack.manifest;
        let mut sources = Vec::new();
        let mut side = 0;
        let mut bounds = Bounds::new();
        let mut scratch = Vec::new();
        let idle = m.idle_frame.as_ref().unwrap_or(&m.frames[0]);
        for rel in m.motion_files().chain([idle]) {
            let source = decoder.open(&pack.path(rel))?;
            let err = |e: windows::core::Error| format!("{rel}: {e}");
            // SAFETY: パックの画像サイズを検証してから全画素を読み取る。
            unsafe {
                let (mut w, mut h) = (0, 0);
                source.GetSize(&mut w, &mut h).map_err(err)?;
                if w != h || !(16..=MAX_FRAME_SIDE).contains(&w) || (side != 0 && side != w) {
                    return Err(format!(
                        "{rel}: inconsistent or unsupported frame size {w}x{h}"
                    ));
                }
                side = w;
                let bitmap = decoder
                    .factory
                    .CreateBitmapFromSource(&source, WICBitmapCacheOnLoad)
                    .map_err(err)?;
                scratch.resize((w * h * 4) as usize, 0);
                bitmap
                    .CopyPixels(std::ptr::null(), w * 4, &mut scratch)
                    .map_err(err)?;
                bounds.include(&scratch, side as i32);
                sources.push(bitmap.into());
            }
        }
        Ok(Self {
            decoder,
            sources,
            crop: bounds.square(side as i32),
            scaling: m.scaling,
            tint: m.tint,
            generate_jog: (m.staged() && m.jog_frames.is_empty()).then_some(m.frames.len()),
        })
    }

    fn scaled(&self, size: u32) -> Result<Vec<Vec<u8>>, String> {
        let mut bank = Vec::with_capacity(self.sources.len());
        for source in &self.sources {
            let px = self
                .decoder
                .resize(source.clone(), self.crop, size, self.scaling)
                .map_err(|e| e.to_string())?;
            bank.push(px);
        }
        if let Some(count) = self.generate_jog {
            crate::stride::prepare(&mut bank, size as usize, count);
        }
        Ok(bank)
    }

    pub fn icons(&self, size: u32, foreground: [u8; 3]) -> Result<FrameSet, String> {
        let tint = (self.tint == Tint::Auto).then_some(foreground);
        let mut frames = Vec::new();
        for mut px in self.scaled(size)? {
            finish_pixels(&mut px, tint);
            frames.push(icon_from_bgra(size, &px)?);
        }
        let idle = frames.pop().expect("idle frame was appended last");
        Ok(FrameSet { frames, idle })
    }

    /// WinUI と拡大表示用の乗算済み BGRA。末尾は待機コマ。
    pub fn pixels(&self, size: u32, foreground: [u8; 3]) -> Result<Vec<u8>, String> {
        let bank = self.scaled(size)?;
        let mut output = Vec::with_capacity(bank.len() * (size * size * 4) as usize);
        let colors: Option<[[u8; 4]; 256]> = (self.tint == Tint::Auto).then(|| {
            let [r, g, b] = foreground;
            std::array::from_fn(|a| {
                let [b, g, r] = [b, g, r].map(|v| ((usize::from(v) * a + 127) / 255) as u8);
                [b, g, r, a as u8]
            })
        });
        for mut px in bank {
            if let Some(colors) = &colors {
                for pixel in px.chunks_exact_mut(4) {
                    pixel.copy_from_slice(&colors[pixel[3] as usize]);
                }
            }
            output.extend_from_slice(&px);
        }
        Ok(output)
    }
}

pub fn load_frames(
    pack: &CharacterPack,
    size: u32,
    foreground: [u8; 3],
) -> Result<FrameSet, String> {
    DecodedFrames::open(pack)?.icons(size, foreground)
}

/// WinUI の WriteableBitmap 用。再生する全コマを一度だけ変換し、最後に待機コマを置く。
pub fn preview_pixels(
    pack: &CharacterPack,
    size: u32,
    foreground: [u8; 3],
) -> Result<Vec<u8>, String> {
    DecodedFrames::open(pack)?.pixels(size, foreground)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_is_shared_across_poses_and_includes_faint_pixels() {
        let mut bounds = Bounds::new();
        for (x, y) in [(2, 13), (56, 56), (40, 12)] {
            let mut pixels = vec![0; 64 * 64 * 4];
            pixels[4 * (y * 64 + x) + 3] = 1;
            bounds.include(&pixels, 64);
        }
        let crop = bounds.square(64).unwrap();
        assert_eq!((crop.X, crop.Y, crop.Width, crop.Height), (2, 7, 55, 55));
    }

    #[test]
    fn crop_expands_on_both_sides_of_an_existing_row() {
        let mut bounds = Bounds::new();
        let mut pixels = vec![0; 32 * 32 * 4];
        pixels[4 * (10 * 32 + 16) + 3] = 255;
        bounds.include(&pixels, 32);
        pixels[0] = 255; // 透明な画素に RGB が残っていても含めない。
        pixels[4 * (10 * 32 + 3) + 3] = 1;
        pixels[4 * (10 * 32 + 29) + 3] = 1;
        pixels[4 * (14 * 32 + 16) + 3] = 1;
        bounds.include(&pixels, 32);
        assert_eq!(
            (bounds.left, bounds.top, bounds.right, bounds.bottom),
            (3, 10, 30, 15)
        );
    }

    #[test]
    fn crop_stays_inside_edges_and_skips_full_or_empty_frames() {
        let mut bounds = Bounds::new();
        assert_eq!(bounds.square(16), None);
        let mut pixels = vec![0; 16 * 16 * 4];
        for y in 2..12 {
            pixels[4 * (y * 16 + 15) + 3] = 255;
        }
        bounds.include(&pixels, 16);
        let crop = bounds.square(16).unwrap();
        assert_eq!((crop.X, crop.Y, crop.Width, crop.Height), (6, 2, 10, 10));
        pixels[3] = 255;
        bounds.include(&pixels, 16);
        assert_eq!(bounds.square(16), None);
    }

    #[test]
    fn tint_replaces_color_and_keeps_alpha() {
        let mut px = vec![10, 20, 30, 128, 0, 0, 0, 0];
        finish_pixels(&mut px, Some([1, 2, 3]));
        assert_eq!(px, vec![3, 2, 1, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn unpremultiply() {
        let mut px = vec![64, 64, 64, 128];
        finish_pixels(&mut px, None);
        assert_eq!(&px[..3], &[128, 128, 128]);
    }
}
