#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod app;
mod backend;
mod config;

use app::{DahowBrowserApp, DahowSubprocessApp, HostState};
use backend::BackendProcess;
use cef::{args::Args, CefString, LogSeverity, Settings};
use config::AppConfig;
use std::{fs, process, ptr};

fn main() {
    // Required by CEF 138+ before invoking any other CEF entry point.
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);

    let args = Args::new();

    // Multi-process early exit: CEF spawns renderer/GPU/utility subprocesses using this same
    // executable. Subprocesses MUST exit here and NEVER spawn the Python backend.
    let mut subprocess_app = DahowSubprocessApp::new();
    let exit_code = cef::execute_process(
        Some(args.as_main_args()),
        Some(&mut subprocess_app),
        ptr::null_mut(),
    );
    if exit_code >= 0 {
        process::exit(exit_code);
    }

    // Browser process only from this point onward.
    let config = AppConfig::from_env();

    let mut backend = match BackendProcess::start_or_attach(&config) {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("[dahow-cef] Backend startup failed: {err}");
            process::exit(1);
        }
    };

    if let Err(err) = fs::create_dir_all(&config.cef_cache_dir) {
        eprintln!(
            "[dahow-cef] Warning: could not create CEF cache dir {}: {err}",
            config.cef_cache_dir.display()
        );
    }

    let cache_dir_str = config.cef_cache_dir.to_string_lossy().into_owned();
    let settings = Settings {
        no_sandbox: 1,
        root_cache_path: CefString::from(cache_dir_str.as_str()),
        locale: CefString::from("zh-TW"),
        accept_language_list: CefString::from("zh-TW,zh;q=0.9,en;q=0.8"),
        log_severity: LogSeverity::WARNING,
        remote_debugging_port: config.remote_debugging_port,
        ..Default::default()
    };

    let host_state = HostState::new(
        backend.target_url().to_string(),
        config.window_title.clone(),
        config.window_width,
        config.window_height,
    );
    let mut browser_app = DahowBrowserApp::new(host_state);

    let initialized = cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut browser_app),
        ptr::null_mut(),
    );
    if initialized == 0 {
        eprintln!("[dahow-cef] cef::initialize failed.");
        backend.shutdown();
        process::exit(1);
    }

    cef::run_message_loop();
    cef::shutdown();
    backend.shutdown();
}
