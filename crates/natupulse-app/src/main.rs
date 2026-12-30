//! natuPulse — Windows 11 向けの軽量なタスクトレイ常駐型パフォーマンスモニター。

#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod characters;
mod chart;
mod dialogs;
mod games;
mod history;
mod icons;
mod licenses;
mod logger;
mod menu;
mod paths;
mod pause;
mod popup;
mod settings_window;
mod single_instance;
mod stride;
mod taskbar;
mod theme;
mod tray;
mod ui;
mod updater;
mod util;
#[cfg(test)]
mod visual_tests;
mod winui;
mod worker;

fn main() {
    // アンインストーラーから呼ばれる後始末。ウィンドウは作らず、すぐ終了する。
    if std::env::args().any(|a| a == "--uninstall-cleanup") {
        autostart::remove_if_own();
        return;
    }
    let autostarted = std::env::args().any(|a| a == "--autostart");
    let open_settings = std::env::args().any(|a| a == "--settings");
    logger::init(paths::get().logs_dir.clone());
    std::panic::set_hook(Box::new(|info| {
        logger::write("PANIC", &info.to_string());
    }));

    #[cfg(debug_assertions)]
    debug_crash::install();

    let Some(_guard) = single_instance::acquire() else {
        // 既に起動している場合はそちらのポップアップを開いて終了する。
        single_instance::notify_existing(open_settings);
        return;
    };

    log_info!("natuPulse {} starting", natupulse_core::APP_VERSION);
    if let Err(e) = app::run(autostarted, open_settings) {
        log_error!("fatal: {e}");
    }
}

/// デバッグビルド専用：アクセス違反の発生箇所をログへ残す（リリースビルドには含めない）。
#[cfg(debug_assertions)]
mod debug_crash {
    use windows::Win32::Foundation::EXCEPTION_ACCESS_VIOLATION;
    use windows::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_POINTERS,
    };

    unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: OS から渡される例外情報。
        let rec = unsafe { &*(*info).ExceptionRecord };
        if rec.ExceptionCode == EXCEPTION_ACCESS_VIOLATION {
            let bt = std::backtrace::Backtrace::force_capture();
            crate::logger::write(
                "CRASH",
                &format!("access violation at {:?}\n{bt}", rec.ExceptionAddress),
            );
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }

    pub fn install() {
        // SAFETY: プロセス終了まで有効な関数を登録する。
        unsafe {
            AddVectoredExceptionHandler(1, Some(handler));
        }
    }
}
