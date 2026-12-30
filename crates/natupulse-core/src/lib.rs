//! natuPulse の OS 非依存ロジック。
//!
//! Win32 API に依存しない処理（設定、アニメーション速度計算、キャラクターマニフェスト、
//! 権利管理レジストリ、多言語文字列、更新メタデータ）をまとめ、単体テストを容易にする。

pub mod animation;
pub mod character;
pub mod i18n;
pub mod metrics;
pub mod rights;
pub mod settings;
pub mod update;
pub mod version;

/// アプリケーション表示名。
pub const APP_NAME: &str = "natuPulse";

/// ビルド時のパッケージバージョン。
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
