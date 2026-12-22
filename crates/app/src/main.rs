//! Juttusihti desktop application.

// Release builds are GUI-subsystem binaries on Windows so no console
// window opens alongside the app; debug builds keep it for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai_run;
mod ai_setup;
mod app;
mod article_category;
mod categorize_ai;
mod category_sidebar;
mod crash_log;
mod db;
mod drag;
mod fact_check;
mod feeds_menu;
mod format;
mod full_article;
mod graph_view;
mod help;
mod icons;
mod labels;
mod map_view;
mod model_lists;
mod organise;
mod organise_compare;
mod organise_simplify;
mod plan;
mod providers;
mod quick;
mod rail;
mod reports;
mod research;
mod review;
mod run_lock;
mod secrets;
mod servers_setup;
mod settings;
mod startup;
#[allow(dead_code)] // Until the page uses it, in the next commit.
mod story_row;
mod style;
mod timeline_grid;
mod timeline_panel;
mod timeline_view;
mod update_check;

use std::path::PathBuf;

fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("JUTTUSIHTI_DATA_DIR") {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("fi", "Juttusihti", "Juttusihti")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("JUTTUSIHTI_LOG")
                .unwrap_or_else(|_| "warn,juttusihti=info".into()),
        )
        .init();

    let dir = data_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        startup::fail(&startup::data_dir_text(&dir, &e));
    }
    crash_log::install(dir.join("crash.log"));
    let db_path = dir.join("juttusihti.db");
    let store = match juttusihti_core::store::Store::open(&db_path) {
        Ok(s) => s,
        Err(e) => startup::fail(&startup::open_text(&db_path, &e)),
    };
    tracing::info!(path = %db_path.display(), "database opened");
    // The database's own path, as runs use it for their locks; it can differ from `db_path` by a link.
    if let Some(path) = store.conn().path() {
        match run_lock::recover(&store, std::path::Path::new(path)) {
            Ok(0) => {}
            Ok(runs) => tracing::info!(runs, "runs cut off by closing the app can be resumed"),
            Err(e) => tracing::warn!(error = %e, "could not look for runs cut off by closing the app"),
        }
    }
    // The renderer is chosen before the window exists. An explicit
    // ICED_BACKEND from the environment wins over the setting.
    if std::env::var_os("ICED_BACKEND").is_none() && settings::read(&store).is_ok_and(|v| v.cpu_renderer) {
        // SAFETY: still single-threaded here; nothing else reads or writes
        // the environment concurrently.
        unsafe { std::env::set_var("ICED_BACKEND", "tiny-skia") };
    }
    {
        let limit = settings::read(&store)
            .map(|v| v.fulltext_cache_mb)
            .unwrap_or(settings::Values::default().fulltext_cache_mb);
        full_article::startup_sweep(&dir, &store, u64::from(limit) * 1_048_576);
    }
    let db = db::Db::new(store);

    iced::application(move || app::App::boot(db.clone(), db_path.clone()), app::App::update, app::App::view)
        .font(icons::FONT_BYTES)
        .title(app::App::title)
        .theme(app::App::theme)
        .subscription(app::App::subscription)
        .window(iced::window::Settings {
            size: iced::Size::new(1280.0, 800.0),
            min_size: Some(iced::Size::new(900.0, 560.0)),
            icon: window_icon(),
            ..Default::default()
        })
        .run()
}

fn window_icon() -> Option<iced::window::Icon> {
    let png = include_bytes!("../../../packaging/icons/juttusihti-64.png");
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    iced::window::icon::from_rgba(img.into_raw(), w, h).ok()
}
