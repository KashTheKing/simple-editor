//! How the process joins the desktop. winit makes a new app the front one, whoever is typing where:
//! right for a double-click in Finder, wrong for an automation run (`winpos::background`), which would
//! take the user's keyboard and act on what they type.

use eframe::EventLoopBuilderHook;
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};

/// `NativeOptions::event_loop_builder`: our own menu bar and answers to macOS (`mac::app`) instead of winit's
/// menu. A background run opens its window without becoming the active app, and has no Dock icon to bounce.
pub fn event_loop() -> Option<EventLoopBuilderHook> {
    super::app::install();
    Some(Box::new(|b| {
        b.with_default_menu(false);
        if crate::winpos::background() {
            b.with_activation_policy(ActivationPolicy::Accessory).with_activate_ignoring_other_apps(false);
        }
    }))
}
