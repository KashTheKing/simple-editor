//! The mouse and the keys asked of the system itself, for the moments winit sends no event for them.

use objc2_core_graphics::{CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID};

/// The pointer in screen points, y down from the primary screen's top left (any thread).
pub fn cursor() -> Option<(f64, f64)> {
    let p = CGEvent::location(Some(&*CGEvent::new(None)?));
    Some((p.x, p.y))
}

/// The modifier keys held right now, whichever app they are typed into. Command counts as the app's Ctrl.
pub fn modifiers() -> eframe::egui::Modifiers {
    from_flags(CGEventSource::flags_state(CGEventSourceStateID::CombinedSessionState))
}

fn from_flags(f: CGEventFlags) -> eframe::egui::Modifiers {
    let ctrl = f.intersects(CGEventFlags::MaskCommand | CGEventFlags::MaskControl);
    eframe::egui::Modifiers {
        alt: f.contains(CGEventFlags::MaskAlternate),
        shift: f.contains(CGEventFlags::MaskShift),
        mac_cmd: f.contains(CGEventFlags::MaskCommand),
        ctrl,
        command: ctrl,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::app::DropMode;

    /// A Finder drop reads the keys from the system: ⌘ (or ⌃) splices, ⌥ overwrites, ⇧ goes on top.
    #[test]
    fn drop_modes_from_the_systems_modifier_flags() {
        for (f, want) in [
            (CGEventFlags::MaskCommand, DropMode::Splice),
            (CGEventFlags::MaskControl, DropMode::Splice),
            (CGEventFlags::MaskAlternate, DropMode::Overwrite),
            (CGEventFlags::MaskShift, DropMode::OnTop),
            (CGEventFlags::MaskAlphaShift, DropMode::Place),
        ] {
            assert_eq!(DropMode::from_modifiers(from_flags(f)), want, "{f:?}");
        }
        let _ = modifiers(); // reads without a permission
    }
}
