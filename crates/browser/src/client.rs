use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use cef::*;
use oxbow_shields::Shields;

use crate::{
    requests::{ShieldsFilter, page_url},
    ui,
};

/// Counts open tabs, so the app can quit after the last one.
#[derive(Default)]
pub struct Windows(AtomicUsize);

wrap_client! {
    pub struct OxbowClient {
        shields: Arc<Shields>,
        windows: Arc<Windows>,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(LifeSpan::new(self.windows.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(HideAds::new(self.shields.clone()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(self.shields.clone()))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(ShieldsMenu::new(self.shields.clone()))
        }
    }
}

wrap_life_span_handler! {
    struct LifeSpan {
        windows: Arc<Windows>,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            self.windows.0.fetch_add(1, Ordering::Relaxed);
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            if self.windows.0.fetch_sub(1, Ordering::Relaxed) == 1 {
                quit_message_loop();
            }
        }
    }
}

wrap_request_handler! {
    struct Requests {
        shields: Arc<Shields>,
    }

    impl RequestHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            initiator: Option<&CefString>,
            _disable_default: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            Some(ShieldsFilter::new(self.shields.clone(), ui::may_call(initiator)))
        }
    }
}

wrap_load_handler! {
    struct HideAds {
        shields: Arc<Shields>,
    }

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition: TransitionType,
        ) {
            let Some(frame) = frame.filter(|f| f.is_main() == 1) else {
                return;
            };
            let url = CefString::from(&frame.url()).to_string();
            let Some(css) = self.shields.hiding_css(&url) else {
                return;
            };
            // Constructed style sheets aren't subject to the page's CSP.
            let css = serde_json::Value::from(css);
            let js = format!(
                "(()=>{{const s=new CSSStyleSheet();s.replaceSync({css});\
                 document.adoptedStyleSheets=[...document.adoptedStyleSheets,s]}})()"
            );
            frame.execute_java_script(Some(&CefString::from(js.as_str())), None, 0);
        }
    }
}

const TOGGLE_SHIELDS: i32 = sys::cef_menu_id_t::MENU_ID_USER_FIRST as i32;

wrap_context_menu_handler! {
    struct ShieldsMenu {
        shields: Arc<Shields>,
    }

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            let url = page_url(browser);
            if let Some(model) = model.filter(|_| url.starts_with("http")) {
                let label = if self.shields.enabled_for(&url) {
                    "Turn Shields off for this site"
                } else {
                    "Turn Shields on for this site"
                };
                model.add_separator();
                model.add_item(TOGGLE_SHIELDS, Some(&CefString::from(label)));
            }
        }

        fn on_context_menu_command(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            command_id: i32,
            _flags: EventFlags,
        ) -> i32 {
            if command_id != TOGGLE_SHIELDS {
                return 0;
            }
            let mut browser = browser;
            let url = page_url(browser.as_deref_mut());
            let on = self.shields.enabled_for(&url);
            if let Err(e) = self.shields.set_enabled_for(&url, !on) {
                eprintln!("oxbow: Shields choice not saved: {e}");
            }
            if let Some(browser) = browser {
                browser.reload();
            }
            1
        }
    }
}
