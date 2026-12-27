//! Chromium requires the process's `NSApplication` to report whether it is
//! inside `sendEvent:`, so the app must create its own subclass first.

use std::cell::Cell;

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::{
    DefinedClass, MainThreadMarker, define_class, extern_methods, msg_send, rc::Retained,
    runtime::Bool,
};
use objc2_app_kit::{NSApplication, NSEvent};

#[derive(Default)]
pub struct Ivars {
    in_send_event: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSApplication))]
    #[name = "OxbowApplication"]
    #[ivars = Ivars]
    pub struct OxbowApplication;

    impl OxbowApplication {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let outer = self.ivars().in_send_event.replace(true);
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            self.ivars().in_send_event.set(outer);
        }
    }

    unsafe impl CrAppProtocol for OxbowApplication {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn _is_handling_send_event(&self) -> Bool {
            Bool::new(self.ivars().in_send_event.get())
        }
    }

    unsafe impl CrAppControlProtocol for OxbowApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn _set_handling_send_event(&self, value: Bool) {
            self.ivars().in_send_event.set(value.as_bool());
        }
    }

    unsafe impl CefAppProtocol for OxbowApplication {}
);

impl OxbowApplication {
    extern_methods!(
        #[unsafe(method(sharedApplication))]
        fn shared() -> Retained<Self>;
    );
}

pub fn create_application() {
    MainThreadMarker::new().expect("started on the main thread");
    let _ = OxbowApplication::shared();
}
