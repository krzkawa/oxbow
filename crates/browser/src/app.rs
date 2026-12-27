use std::sync::Arc;

use cef::*;
use oxbow_shields::Shields;

use crate::{
    client::{OxbowClient, Windows},
    requests::ProfileHandler,
    ui,
};

const HOME: &str = "chrome://newtab/";
const ACCENT: u32 = 0xff14_4a54;

wrap_app! {
    pub struct OxbowApp {
        shields: Arc<Shields>,
        ui_dir: String,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let is_browser = process_type.is_none_or(|t| t.to_string().is_empty());
            let Some(command_line) = command_line.filter(|_| is_browser) else {
                return;
            };
            let switch = CefString::from("load-extension");
            let asked = CefString::from(&command_line.switch_value(Some(&switch))).to_string();
            let all = [self.ui_dir.as_str(), &asked].join(",");
            command_line.append_switch_with_value(
                Some(&switch),
                Some(&CefString::from(all.trim_end_matches(','))),
            );
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            let client = OxbowClient::new(self.shields.clone(), Arc::new(Windows::default()));
            Some(ProcessHandler::new(self.shields.clone(), client))
        }
    }
}

wrap_browser_process_handler! {
    struct ProcessHandler {
        shields: Arc<Shields>,
        client: Client,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            if let Some(context) = request_context_get_global_context() {
                ui::register(&context, &self.shields);
                // Only once, so a theme chosen in settings stays.
                if self.shields.is_first_run() {
                    context.set_chrome_color_scheme(ColorVariant::TONAL_SPOT, ACCENT);
                }
            }
            let url = command_line_get_global()
                .map(|c| CefString::from(&c.switch_value(Some(&CefString::from("url")))).to_string())
                .filter(|u| !u.is_empty())
                .unwrap_or_else(|| HOME.to_owned());
            open_window(&self.client, &url);
        }

        fn on_already_running_app_relaunch(
            &self,
            _command_line: Option<&mut CommandLine>,
            _directory: Option<&CefString>,
        ) -> i32 {
            open_window(&self.client, HOME);
            1
        }

        // Tabs and windows opened from Chromium's own UI, incognito included.
        fn default_client(&self) -> Option<Client> {
            Some(self.client.clone())
        }

        fn default_request_context_handler(&self) -> Option<RequestContextHandler> {
            Some(ProfileHandler::new(self.shields.clone()))
        }
    }
}

/// Opens a full Chromium window: tab strip, address bar, extensions menu.
fn open_window(client: &Client, url: &str) {
    let info = WindowInfo {
        runtime_style: RuntimeStyle::CHROME,
        ..Default::default()
    };
    #[cfg(target_os = "windows")]
    let info = info.set_as_popup(Default::default(), "Oxbow");

    browser_host_create_browser(
        Some(&info),
        Some(&mut client.clone()),
        Some(&CefString::from(url)),
        Some(&BrowserSettings::default()),
        None,
        None,
    );
}
