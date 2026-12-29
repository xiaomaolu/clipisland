#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod embedded_fonts;
mod i18n;
mod kubai_icons;
mod ui_model;

#[cfg(windows)]
mod platform_win;

use clipisland_core::config::AppConfig;

fn main() {
    #[cfg(windows)]
    platform_win::updater::handle_post_update_startup();

    let mut config = AppConfig::default();
    if std::env::args().any(|a| a == "--portable") {
        config.portable_mode = true;
    }
    let data_dir = config.resolve_data_dir();
    let config_path = data_dir.join("config.json");
    let portable = config.portable_mode;

    // Single-instance guard, acquired before loading/initialising the shared data directory.
    // A second launch for the same data directory asks the running instance to open its
    // settings window and then exits instead of starting a duplicate tray/engine.
    #[cfg(windows)]
    let _single_instance = match platform_win::single_instance::acquire_for_data_dir(&data_dir) {
        Some(guard) => guard,
        None => return,
    };

    let mut config = AppConfig::load_or_default(&config_path);
    // A first portable launch has no config file yet.
    config.portable_mode |= portable;

    #[cfg(windows)]
    {
        if let Err(err) = platform_win::island_window::run_windows_app(config) {
            eprintln!("布吉岛 startup error: {err}");
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        use clipisland_core::model::ListQuery;
        use clipisland_core::privacy::PlainKeyProtector;
        use clipisland_core::ClipIslandEngine;

        let mut engine = ClipIslandEngine::open(config, &PlainKeyProtector)
            .expect("failed to initialize clipisland-core");
        let page = engine
            .list(&ListQuery::default())
            .expect("failed to query storage");
        println!(
            "布吉岛 core initialized (non-Windows host). Stored items: {}",
            page.total
        );
        println!("Build on Windows x64 (`cargo build --release`) to launch the native Win32/Direct2D Dynamic Island UI.");
    }
}
