//! Lyricom for Android: the phone editor from `lyricom_ui::mobile` on a NativeActivity, with the
//! Android services behind `lyricom_ui::Platform` (see `platform`).

mod bridge;
mod platform;

use bridge::Bridge;
use lyricom_ui::mobile::Mobile;
use platform::AndroidPlatform;
use std::sync::Arc;
use winit::platform::android::activity::AndroidApp;

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("Lyricom"));
    std::panic::set_hook(Box::new(|p| log::error!("panic: {p}")));
    // std::env::temp_dir() is /data/local/tmp on Android, which apps cannot write; the song WAVs go there
    if let Some(cache) = app.internal_data_path().and_then(|f| f.parent().map(|p| p.join("cache"))) {
        let _ = std::fs::create_dir_all(&cache);
        // SAFETY: set once at startup, before any thread reads the environment
        unsafe { std::env::set_var("TMPDIR", &cache) };
    }
    log::info!("android_main started");
    let options = eframe::NativeOptions { android_app: Some(app.clone()), ..Default::default() };
    let platform = Arc::new(AndroidPlatform::new(Bridge::new(app)));
    let r = eframe::run_native("Lyricom", options, Box::new(move |cc| Ok(Box::new(Mobile::new(&cc.egui_ctx, platform)))));
    log::info!("run_native returned: {r:?}");
}
