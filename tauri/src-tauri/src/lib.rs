pub mod analytics;
pub mod backend;
mod commands;
pub mod config;
pub mod job_object;
pub mod server;
pub mod shioaji;
pub mod storage;
pub mod stream_hub;
pub mod sync_engine;

use backend::BackendState;
use tauri::{Manager, RunEvent};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let backend_state = BackendState::new();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(backend_state)
        .setup(|app| {
            let state = app.state::<BackendState>().inner().clone();
            state.start_async();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_backend_config,
            commands::restart_backend,
            commands::save_csv_file,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Dahow Tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            app_handle.state::<BackendState>().shutdown();
        }
    });
}
