//! Serves `chrome-extension://` files and the browser's own `oxbow://` pages.

use std::future::{Future, ready};
use std::pin::Pin;

use http::{HeaderValue, StatusCode, header};
use servo::protocol_handler::{
    DoneChannel, FetchContext, NetworkError, ProtocolHandler, Request, ResourceFetchTiming, Response,
    ResponseBody,
};
use net_traits::request::{Destination, Origin};
use url::Url;

use crate::ext;

type Answer<'a> = Pin<Box<dyn Future<Output = Response> + Send + 'a>>;

fn respond(request: &Request, mime: &str, body: Vec<u8>) -> Response {
    let mut response = Response::new(request.current_url(), ResourceFetchTiming::new(request.timing_type()));
    response.status = StatusCode::OK.into();
    response.headers.insert(header::CONTENT_TYPE, HeaderValue::from_str(mime).unwrap());
    *response.body.lock() = ResponseBody::Done(body);
    response
}

fn refuse(why: String) -> Response {
    Response::network_error(NetworkError::ResourceLoadError(why))
}

pub struct ExtensionProtocol;

impl ExtensionProtocol {
    fn answer(request: &Request) -> Response {
        let url = request.current_url();
        let Some(extension) = url.host_str().and_then(ext::find) else {
            return refuse("No such extension".into());
        };
        // Web pages may only reach files the extension opened up to them.
        let page = match &request.origin {
            Origin::Origin(origin) => {
                let own = origin.scheme() == Some("chrome-extension")
                    && origin.host().is_some_and(|h| h.to_string() == extension.id);
                (!own).then(|| Url::parse(&format!("{}/", origin.ascii_serialization())).ok())
            },
            _ => Some(None),
        };
        if let Some(page) = page
            && request.destination != Destination::Document
            && !extension.web_accessible(url.path(), page.as_ref())
        {
            return refuse(format!("{url} is not web accessible"));
        }

        let generated = url.path() == "/_generated_background_page.html";
        let (mime, body) = if generated {
            ("text/html; charset=utf-8", extension.background_html().into_bytes())
        } else {
            let path = percent_decode(url.path());
            let Some(path) = extension.path(&path) else { return refuse(format!("{url} not found")) };
            let Ok(body) = std::fs::read(&path) else { return refuse(format!("{url} not found")) };
            let mime = ext::mime(&path);
            if mime.starts_with("text/css") {
                (mime, extension.localize_text(&String::from_utf8_lossy(&body)).into_bytes())
            } else {
                (mime, body)
            }
        };
        let mut response = respond(request, mime, body);
        response.headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        if mime.starts_with("text/html") && !generated {
            let policy = &extension.manifest["content_security_policy"];
            let policy = policy.as_str().or(policy["extension_pages"].as_str())
                .unwrap_or("script-src 'self' 'wasm-unsafe-eval'; object-src 'self'");
            if let Ok(value) = HeaderValue::from_str(policy) {
                response.headers.insert(header::CONTENT_SECURITY_POLICY, value);
            }
        }
        response
    }
}

fn percent_decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| path.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl ProtocolHandler for ExtensionProtocol {
    fn load<'a>(&'a self, request: &'a mut Request, _: &mut DoneChannel, _: &FetchContext) -> Answer<'a> {
        Box::pin(ready(Self::answer(request)))
    }
    fn is_fetchable(&self) -> bool {
        true
    }
    fn is_secure(&self) -> bool {
        true
    }
}

pub struct OxbowProtocol;

impl ProtocolHandler for OxbowProtocol {
    fn load<'a>(&'a self, request: &'a mut Request, _: &mut DoneChannel, _: &FetchContext) -> Answer<'a> {
        let url = request.current_url();
        let html = match url.host_str() {
            Some("toolbar") => include_str!("../ui/toolbar.html"),
            Some("newtab") => include_str!("../ui/newtab.html"),
            Some("extensions") => include_str!("../ui/extensions.html"),
            Some("menu") => include_str!("../ui/menu.html"),
            _ => return Box::pin(ready(refuse("No such page".into()))),
        };
        // Only the browser itself may open these, never a frame or a fetch from a page.
        if request.destination != Destination::Document {
            return Box::pin(ready(refuse("Browser pages cannot be embedded".into())));
        }
        Box::pin(ready(respond(request, "text/html; charset=utf-8", html.into())))
    }
    fn is_secure(&self) -> bool {
        true
    }
}
