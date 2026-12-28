use std::sync::Arc;

use cef::*;
use oxbow_shields::{Decision, RequestInfo, Shields};

use crate::{toolbar, ui};

wrap_request_context_handler! {
    pub struct ProfileHandler {
        shields: Arc<Shields>,
    }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, context: Option<&mut RequestContext>) {
            if let Some(context) = context {
                ui::register(context, &self.shields);
            }
        }

        // Reached when no tab owns the request, as with service workers.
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

wrap_resource_request_handler! {
    pub struct ShieldsFilter {
        shields: Arc<Shields>,
        may_call_api: bool,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CONTINUE;
            };
            let url = CefString::from(&request.url()).to_string();
            if ui::is_api(&url) {
                return if self.may_call_api {
                    ReturnValue::CONTINUE
                } else {
                    ReturnValue::CANCEL
                };
            }
            let method = CefString::from(&request.method()).to_string();
            let mut page = page_url(browser);
            if page.is_empty() {
                page = CefString::from(&request.first_party_for_cookies()).to_string();
            }
            let decision = self.shields.decide(RequestInfo {
                url: &url,
                page_url: &page,
                kind: kind(request.resource_type()),
                method: &method,
            });
            match decision {
                Decision::Allow => {}
                Decision::Block => {
                    toolbar::changed();
                    return ReturnValue::CANCEL;
                }
                Decision::Rewrite(to) => request.set_url(Some(&CefString::from(to.as_str()))),
            }
            // Global Privacy Control: asks sites not to sell or share data.
            if url.starts_with("http") {
                request.set_header_by_name(
                    Some(&CefString::from("Sec-GPC")),
                    Some(&CefString::from("1")),
                    1,
                );
            }
            ReturnValue::CONTINUE
        }
    }
}

pub fn page_url(browser: Option<&mut Browser>) -> String {
    browser
        .and_then(|b| b.main_frame())
        .map(|f| CefString::from(&f.url()).to_string())
        .unwrap_or_default()
}

fn kind(kind: ResourceType) -> &'static str {
    use sys::cef_resource_type_t::*;
    match kind.into() {
        RT_MAIN_FRAME => "document",
        RT_SUB_FRAME => "subdocument",
        RT_STYLESHEET => "stylesheet",
        RT_SCRIPT | RT_WORKER | RT_SHARED_WORKER | RT_SERVICE_WORKER => "script",
        RT_IMAGE | RT_FAVICON => "image",
        RT_FONT_RESOURCE => "font",
        RT_OBJECT | RT_PLUGIN_RESOURCE => "object",
        RT_MEDIA => "media",
        RT_XHR => "xmlhttprequest",
        RT_PING => "ping",
        RT_CSP_REPORT => "csp_report",
        _ => "other",
    }
}
