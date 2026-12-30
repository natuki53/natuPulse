//! タスクバー上だけ、通知アイコンの中央に大きなキャラクターを表示する。
//! Explorer 内のクリック・ドラッグ・ツールチップには触れない。位置が不明なら標準表示に戻す。

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use natupulse_core::settings::MIN_TASKBAR_SIZE;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext, GetWindowDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icons::OwnedIcon;
use crate::tray::Tray;
use crate::util::SendHwnd;

const CLASS: PCWSTR = w!("natuPulse.TaskbarAvatar");
const PRESENT: u32 = WM_APP + 1;
const STOP: u32 = WM_APP + 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Position {
    x: i32,
    y: i32,
    side: i32,
}

fn contains(outer: RECT, inner: RECT) -> bool {
    inner.left >= outer.left
        && inner.right <= outer.right
        && inner.top >= outer.top
        && inner.bottom <= outer.bottom
}

#[derive(Clone, Copy)]
pub struct IconSize {
    pub small: u32,
    pub percent: u16,
}

/// 100% は旧 80% と同じ大きさ。拡大時は端と隣のアイコンに余白を残す。
fn fit(slot: RECT, bar: RECT, area: RECT, screen: RECT, size: IconSize) -> Option<Position> {
    let small = size.small as i32;
    let width = slot.right - slot.left;
    let height = slot.bottom - slot.top;
    if size.percent == MIN_TASKBAR_SIZE
        || small <= 0
        || width < small
        || width > 3 * small
        || height < width
        || height > 5 * small
        || !contains(screen, bar)
        || !contains(bar, slot)
        || slot.bottom <= area.top
        || slot.top >= area.bottom
        || slot.right > area.right
        || slot.left < area.left + width / 2
    {
        // 隠されたアイコンで返ることがある先頭の展開ボタンや、
        // オーバーフロー内・自動非表示の途中・画面外の矩形は採用しない。
        return None;
    }
    let cx = (slot.left + slot.right) / 2;
    let cy = (slot.top + slot.bottom) / 2;
    let gap = ((small + 8) / 16).max(1);
    let room = height
        .min(2 * width - small)
        .min(2 * (cx - area.left))
        .min(2 * (area.right - cx))
        - 2 * gap;
    let requested = (small * 6 * i32::from(size.percent) + 250) / 500;
    // 最小値から 1 目盛り動かしたとき、丸めで標準アイコンと同じ大きさにならないようにする。
    let side = requested.max(small + 1).min(room);
    if side <= small {
        return None;
    }
    Some(Position {
        x: cx - side / 2,
        y: cy - side / 2,
        side,
    })
}

fn position(tray: &Tray, size: IconSize) -> Option<(HWND, Position)> {
    let slot = tray.rect()?;
    // 子ウィンドウは親と一緒に隠れる。シェルが入力を一時的に受け取っても表示を維持する。
    // SAFETY: 位置と表示状態を参照するだけ。Explorer のウィンドウは変更しない。
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        let area = FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), None).ok()?;
        if !IsWindowVisible(taskbar).as_bool() || !IsWindowVisible(area).as_bool() {
            return None;
        }
        let mut bar = RECT::default();
        let mut notify = RECT::default();
        GetWindowRect(taskbar, &mut bar).ok()?;
        GetWindowRect(area, &mut notify).ok()?;
        let monitor = MonitorFromWindow(taskbar, MONITOR_DEFAULTTONULL);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut mi).as_bool() {
            return None;
        }
        fit(slot, bar, notify, mi.rcMonitor, size)
            .map(|pos| (taskbar, client_position(taskbar, pos)))
    }
}

/// 2 点をまとめて変換し、右から左に配置するタスクバーでも矩形の左上を使う。
fn client_position(taskbar: HWND, pos: Position) -> Position {
    let mut corners = [
        POINT { x: pos.x, y: pos.y },
        POINT {
            x: pos.x + pos.side,
            y: pos.y + pos.side,
        },
    ];
    // SAFETY: 画面座標の矩形をタスクバーのクライアント座標に変換する。
    unsafe {
        MapWindowPoints(None, Some(taskbar), &mut corners);
    }
    Position {
        x: corners[0].x,
        y: corners[0].y,
        side: pos.side,
    }
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => LRESULT(0),
        WM_DESTROY => {
            // SAFETY: このウィンドウだけを処理する専用スレッドのループを終了する。
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: 他のメッセージは Windows の既定処理に任せる。
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Frame {
    position: Position,
    index: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameUpdate {
    index: Option<usize>,
    move_to: Option<Position>,
}

impl FrameUpdate {
    /// コマは最新のものを使い、位置は最後の移動指示をコマ送りで上書きしない。
    fn merge(self, next: Self) -> Self {
        Self {
            index: next.index,
            move_to: next.move_to.or(self.move_to),
        }
    }
}

/// スレッド間に渡すのは描画指示と通知先だけ。作成待ちのタイムアウト時もウィンドウを残さない。
struct Presenter {
    hwnd: SendHwnd,
    frames: mpsc::Sender<FrameUpdate>,
}

impl Drop for Presenter {
    fn drop(&mut self) {
        // SAFETY: タスクバーの終了で既に破棄されている場合を除き、作成元に破棄を依頼する。
        unsafe {
            let hwnd = self.hwnd.get();
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                let _ = PostMessageW(Some(hwnd), STOP, WPARAM(0), LPARAM(0));
            }
        }
    }
}

struct Layer {
    presenter: Presenter,
    taskbar: HWND,
    frame: Frame,
    mask: OwnedIcon,
}

impl Layer {
    fn new(taskbar: HWND, frame: Frame, pixels: Arc<[u8]>, small: i32) -> Option<Self> {
        let (ready, receive) = mpsc::channel();
        let parent = SendHwnd::new(taskbar);
        // タスクバーとの親子関係で入力キューを共有し得る。描画スレッドにメイン画面や
        // メニューを所属させず、PNG 読み込み・通知アイコン操作・同期応答待ちを行わない。
        std::thread::Builder::new()
            .name("natupulse-avatar".into())
            .spawn(move || {
                let Some(mut surface) = Surface::new(parent.get(), frame.position, pixels) else {
                    return;
                };
                let initial = FrameUpdate {
                    index: frame.index,
                    move_to: (!at_target(parent.get(), surface.hwnd, frame.position))
                        .then_some(frame.position),
                };
                if !surface.draw(initial) || !surface.show() {
                    return;
                }
                let (frames, pending) = mpsc::channel();
                let presenter = Presenter {
                    hwnd: SendHwnd::new(surface.hwnd),
                    frames,
                };
                if ready.send(presenter).is_ok() {
                    surface.run(pending);
                }
            })
            .ok()?;
        let presenter = receive.recv_timeout(Duration::from_millis(500)).ok()?;
        // SAFETY: 白の AND、黒の XOR の単色アイコンは下地をそのまま残す。
        let mask = unsafe {
            let bytes = ((small + 15) / 16 * 2 * small) as usize;
            OwnedIcon(
                CreateIcon(
                    Some(GetModuleHandleW(None).ok()?.into()),
                    small,
                    small,
                    1,
                    1,
                    vec![0xff; bytes].as_ptr(),
                    vec![0; bytes].as_ptr(),
                )
                .ok()?,
            )
        };
        Some(Self {
            presenter,
            taskbar,
            frame,
            mask,
        })
    }

    fn visible(&self) -> bool {
        let hwnd = self.presenter.hwnd.get();
        let mut cloaked = 0u32;
        // SAFETY: 親と表示状態の照会だけ。再起動で旧 HWND が無効になれば通常表示に戻す。
        unsafe {
            GetAncestor(hwnd, GA_PARENT) == self.taskbar
                && IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && !IsIconic(self.taskbar).as_bool()
                && DwmGetWindowAttribute(
                    self.taskbar,
                    DWMWA_CLOAKED,
                    std::ptr::from_mut(&mut cloaked).cast(),
                    size_of::<u32>() as u32,
                )
                .is_ok()
                && cloaked == 0
        }
    }

    /// 実際の位置は配置の同期時だけ確認する。移動指示が処理待ちでも新しい目標を優先する。
    fn sync(&mut self, frame: Frame) -> bool {
        let moved = self.frame.position != frame.position
            || !at_target(self.taskbar, self.presenter.hwnd.get(), frame.position);
        self.present(FrameUpdate {
            index: frame.index,
            move_to: moved.then_some(frame.position),
        })
    }

    fn present(&mut self, update: FrameUpdate) -> bool {
        if self.frame.index == update.index && update.move_to.is_none() {
            return true;
        }
        if self.presenter.frames.send(update).is_err() {
            return false;
        }
        self.frame.index = update.index;
        if let Some(pos) = update.move_to {
            self.frame.position = pos;
        }
        let hwnd = self.presenter.hwnd.get();
        // SAFETY: 通知にポインターを含めない。描画対象は自プロセスのチャネルからだけ取得する。
        unsafe { PostMessageW(Some(hwnd), PRESENT, WPARAM(0), LPARAM(0)) }.is_ok()
    }
}

fn at_target(taskbar: HWND, hwnd: HWND, pos: Position) -> bool {
    let mut rect = RECT::default();
    // SAFETY: 自分のレイヤーの実際の位置を取得する。
    unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && rect.right - rect.left == pos.side
        && rect.bottom - rect.top == pos.side
        && client_position(
            taskbar,
            Position {
                x: rect.left,
                y: rect.top,
                side: pos.side,
            },
        ) == pos
}

/// GDI 資源はこのウィンドウを作成したスレッド内でのみ扱う。
struct Surface {
    hwnd: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    pixels: Arc<[u8]>,
    side: i32,
}

impl Surface {
    fn new(taskbar: HWND, pos: Position, pixels: Arc<[u8]>) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: pos.side,
                biHeight: -pos.side,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: 自プロセスの入力透過ウィンドウをタスクバー内に作成する。
        // シェルの表示順が変わっても親とともに移動する。Explorer の属性は変更しない。
        unsafe {
            // DPI モードが異なるプロセス同士で親子関係を作らない。
            if !AreDpiAwarenessContextsEqual(
                GetWindowDpiAwarenessContext(taskbar),
                GetThreadDpiAwarenessContext(),
            )
            .as_bool()
            {
                return None;
            }
            let module = GetModuleHandleW(None).ok()?.into();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                hInstance: module,
                lpfnWndProc: Some(proc),
                lpszClassName: CLASS,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
                CLASS,
                None,
                WS_CHILD | WS_DISABLED,
                pos.x,
                pos.y,
                pos.side,
                pos.side,
                Some(taskbar),
                None,
                Some(module),
                None,
            )
            .ok()?;
            if GetAncestor(hwnd, GA_PARENT) != taskbar {
                let _ = DestroyWindow(hwnd);
                return None;
            }
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .unwrap_or_default();
            if dc.is_invalid() || bitmap.is_invalid() || bits.is_null() {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(dc);
                let _ = DestroyWindow(hwnd);
                return None;
            }
            let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
            Some(Self {
                hwnd,
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                pixels,
                side: pos.side,
            })
        }
    }

    fn show(&self) -> bool {
        // SAFETY: 自ウィンドウだけを表示し、親の Z 順やフォーカスに触れない。
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE,
            )
            .is_ok()
        }
    }

    fn run(&mut self, pending: mpsc::Receiver<FrameUpdate>) {
        // SAFETY: 専用スレッドのメッセージループ。待機は GetMessageW のみ。
        unsafe {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.hwnd == self.hwnd && msg.message == STOP {
                    break;
                }
                if msg.hwnd == self.hwnd && msg.message == PRESENT {
                    // 遅れたコマは飛ばして最新位置・最新コマを一度だけ転送する。
                    if let Some(update) = pending.try_iter().reduce(FrameUpdate::merge) {
                        if !self.draw(update) {
                            break;
                        }
                    }
                } else {
                    let _ = DispatchMessageW(&msg);
                }
            }
        }
    }

    fn draw(&mut self, update: FrameUpdate) -> bool {
        let length = (self.side * self.side * 4) as usize;
        let Some(idle) = self
            .pixels
            .len()
            .checked_div(length)
            .and_then(|count| count.checked_sub(1))
        else {
            return false;
        };
        let index = update.index.unwrap_or(idle).min(idle);
        let size = SIZE {
            cx: self.side,
            cy: self.side,
        };

        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: 同一サイズの DIB と乗算済み BGRA。1 コマ分だけを既存の DC に転送。
        unsafe {
            // 子ウィンドウは親のクライアント座標で動かし、コマ送りでは位置を変えない。
            if let Some(pos) = update.move_to {
                if self.side != pos.side
                    || SetWindowPos(
                        self.hwnd,
                        None,
                        pos.x,
                        pos.y,
                        pos.side,
                        pos.side,
                        SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                    )
                    .is_err()
                {
                    return false;
                }
            }
            let src = &self.pixels[index * length..(index + 1) * length];
            std::ptr::copy_nonoverlapping(src.as_ptr(), self.bits, length);
            if UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                Some(&size),
                Some(self.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_err()
            {
                return false;
            }
        }
        true
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: 作成元スレッドでビットマップの選択を解除してから破棄する。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

#[derive(Default)]
pub struct TaskbarAvatar {
    layer: Option<Layer>,
    retry_after: Option<Instant>,
    images: Option<(i32, Arc<[u8]>)>,
}

impl TaskbarAvatar {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    // 描画スレッドと同じバッファを共有し、ウィンドウ作成の再試行で PNG を読み直さない。
    fn pixels(
        &mut self,
        side: i32,
        render: impl FnOnce(u32) -> Option<Vec<u8>>,
    ) -> Option<Arc<[u8]>> {
        if let Some((cached, pixels)) = &self.images {
            if *cached == side {
                return Some(Arc::clone(pixels));
            }
        }
        let pixels: Arc<[u8]> = render(side as u32)?.into();
        self.images = Some((side, Arc::clone(&pixels)));
        Some(pixels)
    }

    fn show_regular(&mut self, tray: &mut Tray, regular: HICON) -> bool {
        let restored = tray.set_icon(regular);
        // 通常アイコンのコマ送りでも拡大表示の再試行時刻を維持する。
        self.layer.take();
        restored
    }

    /// レイヤーが表示中の間だけ、通知アイコン本体の画像を透明にする。
    pub fn sync(
        &mut self,
        tray: &mut Tray,
        render: Option<impl FnOnce(u32) -> Option<Vec<u8>>>,
        reload: bool,
        size: IconSize,
        frame: Option<usize>,
        regular: HICON,
    ) -> bool {
        if reload || render.is_none() || size.percent == MIN_TASKBAR_SIZE {
            self.images = None;
        } else if self.retry_after.is_some_and(|when| Instant::now() < when) {
            return tray.is_added();
        }
        self.retry_after = None;
        let target = render.and_then(|render| position(tray, size).map(|pos| (render, pos)));
        if let Some((render, (taskbar, pos))) = target {
            let next = Frame {
                position: pos,
                index: frame,
            };
            if let Some(layer) = self
                .layer
                .as_mut()
                .filter(|l| !reload && l.taskbar == taskbar && l.frame.position.side == pos.side)
            {
                if layer.visible() && layer.sync(next) {
                    return true;
                }
            }
            // 非表示・破棄済みなら、同じ更新内で新しいレイヤーを準備してから切り替える。
            if let Some(layer) = self
                .pixels(pos.side, render)
                .filter(|_| position(tray, size) == Some((taskbar, pos)))
                .and_then(|pixels| Layer::new(taskbar, next, pixels, size.small as i32))
            {
                // PNG の読み込み中に Explorer が配置を変更することがある。
                if position(tray, size) == Some((taskbar, pos))
                    && layer.visible()
                    && at_target(taskbar, layer.presenter.hwnd.get(), pos)
                    && (self.layer.is_some() || tray.set_icon(layer.mask.0))
                {
                    self.layer = Some(layer);
                    return true;
                }
            }
            // 描画ウィンドウを作れない間はウィンドウの作成頻度を抑える。
            self.retry_after = Some(Instant::now() + Duration::from_secs(2));
        }
        if self.layer.is_some() || reload {
            self.show_regular(tray, regular)
        } else {
            tray.is_added()
        }
    }

    pub fn animate(&mut self, tray: &mut Tray, frame: Option<usize>, regular: HICON) -> bool {
        if let Some(layer) = &mut self.layer {
            if layer.present(FrameUpdate {
                index: frame,
                move_to: None,
            }) {
                return true;
            }
        }
        self.show_regular(tray, regular)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rect;

    fn standard(small: i32) -> IconSize {
        IconSize {
            small: small as u32,
            percent: 100,
        }
    }

    #[test]
    fn coalesced_frames_keep_the_last_move_even_when_animation_goes_idle() {
        let a = Position {
            x: 4,
            y: 8,
            side: 32,
        };
        let b = Position { x: 12, ..a };
        let update = |index, move_to| FrameUpdate { index, move_to };
        let pending = [
            update(Some(0), Some(a)),
            update(Some(1), None),
            update(Some(2), Some(b)),
            update(Some(3), None),
            update(None, None),
        ];
        assert_eq!(
            pending.into_iter().reduce(FrameUpdate::merge),
            Some(update(None, Some(b)))
        );
        assert_eq!(
            update(Some(1), None).merge(update(Some(2), None)),
            update(Some(2), None)
        );
    }

    #[test]
    fn layer_retry_reuses_images_only_for_the_same_character_and_size() {
        let mut avatar = TaskbarAvatar::default();
        let first = avatar.pixels(29, |_| Some(vec![1])).unwrap();
        let retry = avatar.pixels(29, |_| panic!("二重読み込み")).unwrap();
        assert!(Arc::ptr_eq(&first, &retry));
        assert_eq!(&*avatar.pixels(43, |_| Some(vec![2])).unwrap(), &[2]);
        let mut tray = Tray::new(HWND::default(), 1, WM_APP);
        avatar.sync(
            &mut tray,
            Some(|_| None),
            true,
            standard(24),
            None,
            HICON::default(),
        );
        assert!(avatar.images.is_none());
    }

    #[test]
    fn native_animation_keeps_the_retry_deadline() {
        let retry = Instant::now() + Duration::from_secs(2);
        let mut avatar = TaskbarAvatar {
            retry_after: Some(retry),
            ..Default::default()
        };
        let mut tray = Tray::new(HWND::default(), 1, WM_APP);
        avatar.animate(&mut tray, Some(0), HICON::default());
        assert_eq!(avatar.retry_after, Some(retry));
        avatar.clear();
        assert_eq!(avatar.retry_after, None);
    }

    #[test]
    #[ignore = "Windows デスクトップで画面外のテスト用ウィンドウを使用"]
    fn tray_layer_tracks_its_parent() {
        fn wait_for(condition: impl Fn() -> bool) {
            let end = Instant::now() + Duration::from_secs(2);
            while !condition() {
                assert!(Instant::now() < end, "描画スレッドの応答待ちがタイムアウト");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        // SAFETY: テスト専用の画面外のウィンドウだけを表示・移動・破棄する。
        unsafe {
            let parent = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                None,
                WS_POPUP,
                -20000,
                -20000,
                72,
                72,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(parent, SW_SHOWNOACTIVATE);
            let mut frame = Frame {
                position: Position {
                    x: 4,
                    y: 4,
                    side: 32,
                },
                index: None,
            };
            let mut layer =
                Layer::new(parent, frame, vec![255; 32 * 32 * 4 * 2].into(), 24).unwrap();
            let hwnd = layer.presenter.hwnd.get();
            assert_ne!(
                GetWindowThreadProcessId(hwnd, None),
                GetWindowThreadProcessId(parent, None)
            );
            assert_ne!(GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_DISABLED.0, 0);
            let extended = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            assert!(extended.contains(WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY));
            for i in 0..8 {
                SetWindowPos(
                    parent,
                    Some(if i % 2 == 0 {
                        HWND_TOPMOST
                    } else {
                        HWND_NOTOPMOST
                    }),
                    -20100 + i as i32 * 3,
                    -20100 + i as i32 * 5,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE,
                )
                .unwrap();
                // コマ送りや位置の再通知がなくても、親の移動と表示順の変更についていく。
                assert!(at_target(parent, hwnd, frame.position));
                frame.position.x += 1;
                frame.index = Some(i % 2);
                assert!(layer.sync(frame));
                wait_for(|| at_target(parent, hwnd, frame.position));
                assert_eq!(GetAncestor(hwnd, GA_PARENT), parent);
                assert_eq!(GetWindow(parent, GW_CHILD).unwrap(), hwnd);
                assert!(layer.visible());
            }
            // 外部要因で子だけがずれても、同じコマ・同じ目標位置での同期で補正する。
            SetWindowPos(
                hwnd,
                None,
                1,
                1,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
            )
            .unwrap();
            wait_for(|| !at_target(parent, hwnd, frame.position));
            assert!(layer.sync(frame));
            wait_for(|| at_target(parent, hwnd, frame.position));
            drop(layer);
            wait_for(|| !IsWindow(Some(hwnd)).as_bool());
            DestroyWindow(parent).unwrap();
        }
    }

    #[test]
    fn manual_size_is_clamped_to_taskbar_and_adjacent_icons() {
        let bar = rect(0, 2088, 3840, 72);
        let area = rect(3378, 2088, 462, 72);
        let slot = rect(3425, 2088, 48, 72);
        let place = |percent| {
            fit(
                slot,
                bar,
                area,
                rect(0, 0, 3840, 2160),
                IconSize { small: 24, percent },
            )
        };
        assert_eq!(place(80), None);
        assert_eq!(place(85).unwrap().side, 25);
        assert_eq!(
            place(100),
            Some(Position {
                x: 3435,
                y: 2110,
                side: 29
            })
        );
        assert_eq!(place(125).unwrap().side, 36);
        assert_eq!(place(150).unwrap().side, 43);
        assert_eq!(
            place(235),
            Some(Position {
                x: 3415,
                y: 2090,
                side: 68
            })
        );
        for p in (85..=235).step_by(5) {
            let pos = place(p).unwrap();
            assert!(pos.y > bar.top && pos.y + pos.side < bar.bottom);
            assert!(pos.x > 3413 && pos.x + pos.side < 3485);
        }
    }

    #[test]
    fn fits_taskbar_and_both_neighboring_glyphs() {
        for small in [16, 20, 24, 32, 48, 64] {
            let bar = rect(0, 1080 - 3 * small, 1920, 3 * small);
            let area = rect(1000, bar.top, 920, 3 * small);
            let slot = rect(1000 + 2 * small, bar.top, 2 * small, 3 * small);
            let pos = fit(slot, bar, area, rect(0, 0, 1920, 1080), standard(small)).unwrap();
            assert!(pos.y > bar.top && pos.y + pos.side < bar.bottom);
            assert!(pos.x > slot.left && pos.x + pos.side < slot.right);
            assert_eq!(pos.side, (small * 3 * 80 + 100) / 200);
            if small == 24 {
                assert_eq!(pos.side, 29);
            }
        }
    }

    #[test]
    fn overflow_chevron_and_offscreen_slots_keep_the_native_icon() {
        let screen = rect(0, 0, 3840, 2160);
        let bar = rect(0, 2088, 3840, 72);
        let area = rect(3378, 2088, 462, 72);
        assert!(fit(rect(3377, 2088, 48, 72), bar, area, screen, standard(24)).is_none());
        assert!(fit(rect(3380, 2000, 60, 60), bar, area, screen, standard(24)).is_none());
        assert!(fit(
            rect(3425, 2158, 48, 72),
            rect(0, 2158, 3840, 72),
            area,
            screen,
            standard(24)
        )
        .is_none());
    }
}
