use cef::{sys::cef_event_flags_t, *};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const VK_F5: i32 = 0x74;
const VK_F12: i32 = 0x7B;
const VK_I: i32 = 0x49;

const DEVTOOLS_TITLE: &str = "Dahow — DevTools";
const DEVTOOLS_WIDTH: i32 = 1120;
const DEVTOOLS_HEIGHT: i32 = 760;

#[derive(Clone)]
pub struct HostState {
    pub target_url: String,
    pub window_title: String,
    pub window_width: i32,
    pub window_height: i32,
    quit_requested: Arc<AtomicBool>,
}

impl HostState {
    pub fn new(target_url: String, window_title: String, window_width: i32, window_height: i32) -> Self {
        Self {
            target_url,
            window_title,
            window_width,
            window_height,
            quit_requested: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn request_quit(&self) {
        if !self.quit_requested.swap(true, Ordering::SeqCst) {
            cef::quit_message_loop();
        }
    }
}

wrap_app! {
    pub struct DahowSubprocessApp;

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            configure_command_line(command_line);
        }
    }
}

wrap_app! {
    pub struct DahowBrowserApp {
        state: HostState,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            configure_command_line(command_line);
        }

        fn browser_process_handler(&self) -> Option<cef::BrowserProcessHandler> {
            Some(DahowBrowserProcessHandler::new(self.state.clone()))
        }
    }
}

fn configure_command_line(command_line: Option<&mut CommandLine>) {
    if let Some(cmd) = command_line {
        cmd.append_switch_with_value(Some(&CefString::from("lang")), Some(&CefString::from("zh-TW")));
    }
}

wrap_browser_process_handler! {
    struct DahowBrowserProcessHandler {
        state: HostState,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            let mut client = DahowClient::new(self.state.clone());
            let url = CefString::from(self.state.target_url.as_str());
            let browser_settings = BrowserSettings::default();
            let mut view_delegate = DahowBrowserViewDelegate::new();

            let Some(browser_view) = cef::browser_view_create(
                Some(&mut client),
                Some(&url),
                Some(&browser_settings),
                None,
                None,
                Some(&mut view_delegate),
            ) else {
                eprintln!("[dahow-cef] Failed to create CEF BrowserView.");
                self.state.request_quit();
                return;
            };

            let mut window_delegate = DahowWindowDelegate::new(browser_view, self.state.clone());
            if cef::window_create_top_level(Some(&mut window_delegate)).is_none() {
                eprintln!("[dahow-cef] Failed to create top-level CEF Window.");
                self.state.request_quit();
            }
        }
    }
}

wrap_client! {
    struct DahowClient {
        state: HostState,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DahowLifeSpanHandler::new(self.state.clone()))
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(DahowKeyboardHandler::new())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(DahowDownloadHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct DahowLifeSpanHandler {
        state: HostState,
    }

    impl LifeSpanHandler {
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let is_popup = browser.is_some_and(|b| b.is_popup() != 0);
            if !is_popup {
                self.state.request_quit();
            }
        }
    }
}

wrap_keyboard_handler! {
    struct DahowKeyboardHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut cef::sys::MSG>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(event) = event else {
                return 0;
            };
            if event.type_ != KeyEventType::RAWKEYDOWN && event.type_ != KeyEventType::KEYDOWN {
                return 0;
            }

            let ctrl_down =
                (event.modifiers & (cef_event_flags_t::CEF_EVENTFLAG_CONTROL_DOWN.0 as u32)) != 0;
            let shift_down =
                (event.modifiers & (cef_event_flags_t::CEF_EVENTFLAG_SHIFT_DOWN.0 as u32)) != 0;

            let toggle_devtools = event.windows_key_code == VK_F12
                || (event.windows_key_code == VK_I && ctrl_down && shift_down);

            if toggle_devtools {
                if let Some(browser) = browser.as_deref() {
                    if let Some(host) = browser.host() {
                        toggle_browser_dev_tools(&host);
                        return 1;
                    }
                }
            }

            if event.windows_key_code == VK_F5 {
                if let Some(browser) = browser.as_deref() {
                    if ctrl_down {
                        browser.reload_ignore_cache();
                    } else {
                        browser.reload();
                    }
                    return 1;
                }
            }

            0
        }
    }
}

fn toggle_browser_dev_tools(host: &BrowserHost) {
    if host.has_dev_tools() != 0 {
        host.close_dev_tools();
        return;
    }

    let window_info = WindowInfo::default().set_as_popup(Default::default(), DEVTOOLS_TITLE);
    let settings = BrowserSettings::default();
    let inspect_point = Point { x: 0, y: 0 };
    host.show_dev_tools(
        Some(&window_info),
        None,
        Some(&settings),
        Some(&inspect_point),
    );
}

wrap_download_handler! {
    struct DahowDownloadHandler;

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> i32 {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                // `show_dialog = 1` opens the native Windows Save As dialog for CSV/JSON exports.
                callback.cont(suggested_name, 1);
                return 1;
            }
            0
        }
    }
}

wrap_browser_view_delegate! {
    struct DahowBrowserViewDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: i32,
        ) -> i32 {
            let Some(popup_view) = popup_browser_view else {
                return 0;
            };
            let title = if is_devtools != 0 {
                DEVTOOLS_TITLE.to_string()
            } else {
                "Dahow".to_string()
            };
            let mut delegate = PopupWindowDelegate::new(popup_view.clone(), title);
            if cef::window_create_top_level(Some(&mut delegate)).is_some() {
                1
            } else {
                0
            }
        }
    }
}

wrap_window_delegate! {
    struct DahowWindowDelegate {
        browser_view: BrowserView,
        state: HostState,
    }

    impl ViewDelegate {}

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else {
                return;
            };

            let mut view = View::from(&self.browser_view);
            window.add_child_view(Some(&mut view));
            window.set_title(Some(&CefString::from(self.state.window_title.as_str())));
            window.center_window(Some(&Size {
                width: self.state.window_width,
                height: self.state.window_height,
            }));
            window.show();
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            self.state.request_quit();
        }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            Rect {
                x: 80,
                y: 60,
                width: self.state.window_width,
                height: self.state.window_height,
            }
        }

        fn with_standard_window_buttons(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            if let Some(browser) = self.browser_view.browser() {
                if let Some(host) = browser.host() {
                    return host.try_close_browser();
                }
            }
            1
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_window_delegate! {
    struct PopupWindowDelegate {
        browser_view: BrowserView,
        title: String,
    }

    impl ViewDelegate {}

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else {
                return;
            };

            let mut view = View::from(&self.browser_view);
            window.add_child_view(Some(&mut view));
            window.set_title(Some(&CefString::from(self.title.as_str())));
            window.center_window(Some(&Size {
                width: DEVTOOLS_WIDTH,
                height: DEVTOOLS_HEIGHT,
            }));
            window.show();
        }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            Rect {
                x: 120,
                y: 90,
                width: DEVTOOLS_WIDTH,
                height: DEVTOOLS_HEIGHT,
            }
        }

        fn with_standard_window_buttons(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}
