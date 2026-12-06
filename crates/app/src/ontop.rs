//! Keeping the dashboard on top without taking keyboard focus (SPEC §10):
//! one of the two parts that depend on the desktop. The other, whether the
//! game window has focus, is in `focus.rs`. Everything else talks to this
//! interface, never to the desktop's own calls, so another desktop (X11 with
//! `WM_HINTS` input = false, ...) is a second implementation here.
//!
//! The one implementation is layer-shell (`zwlr_layer_shell_v1`, through
//! gtk4-layer-shell): a surface on the top layer with keyboard interactivity
//! "none" gets clicks but never keyboard focus (SOURCES.md, "Linux input and
//! windows": verified on Hyprland 0.56.2). Text fields borrow the keyboard by
//! switching their surface to exclusive mode while the user types (SPEC §6).

use gtk::gdk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use sc_cockpit_core::layout::Anchor;

/// Where a surface goes on its monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    /// The whole monitor.
    Fill,
    /// A corner or an edge strip.
    At(Anchor),
}

pub trait OnTop {
    /// Whether this desktop offers it.
    fn supported(&self) -> bool;
    /// Why the dashboard falls back to an ordinary window when not supported.
    fn missing(&self) -> &'static str;
    /// Make `w` a surface above windows that never takes the keyboard.
    /// `namespace` names it for the desktop (window rules, layer lists).
    fn make(&self, w: &gtk::Window, namespace: &str);
    /// Make `w` a notice surface above everything, the full-screen game
    /// included, that never takes the keyboard (SPEC §8 overlay). The caller
    /// gives it an empty input region so clicks go through.
    fn make_overlay(&self, w: &gtk::Window, namespace: &str);
    /// `None`: the desktop's choice.
    fn set_monitor(&self, w: &gtk::Window, m: Option<&gdk::Monitor>);
    /// Put `w` at `at`, `margin` pixels from the edges it touches.
    fn place(&self, w: &gtk::Window, at: Where, margin: i32);
    /// While the user types into a field of `w`: `true` lends it the keyboard,
    /// `false` takes it back. Does nothing for windows it did not make.
    fn lend_keyboard(&self, w: &gtk::Window, typing: bool);
}

/// Layer-shell, as on Hyprland, KDE Plasma and wlroots compositors.
pub struct LayerShellOnTop;

impl OnTop for LayerShellOnTop {
    fn supported(&self) -> bool {
        gtk4_layer_shell::is_supported()
    }

    fn missing(&self) -> &'static str {
        "this desktop has no layer-shell support: running as an ordinary window, which takes focus when clicked"
    }

    fn make(&self, w: &gtk::Window, namespace: &str) {
        w.init_layer_shell();
        w.set_namespace(Some(namespace));
        w.set_layer(Layer::Top);
        w.set_keyboard_mode(KeyboardMode::None);
    }

    fn make_overlay(&self, w: &gtk::Window, namespace: &str) {
        w.init_layer_shell();
        w.set_namespace(Some(namespace));
        w.set_layer(Layer::Overlay);
        w.set_keyboard_mode(KeyboardMode::None);
    }

    fn set_monitor(&self, w: &gtk::Window, m: Option<&gdk::Monitor>) {
        w.set_monitor(m);
    }

    fn place(&self, w: &gtk::Window, at: Where, margin: i32) {
        let (top, bottom, left, right) = match at {
            Where::Fill => (true, true, true, true),
            Where::At(a) => {
                let e = a.edges();
                (e.top, e.bottom, e.left, e.right)
            }
        };
        for (edge, on) in [(Edge::Top, top), (Edge::Bottom, bottom), (Edge::Left, left), (Edge::Right, right)] {
            w.set_anchor(edge, on);
            w.set_margin(edge, margin);
        }
    }

    fn lend_keyboard(&self, w: &gtk::Window, typing: bool) {
        if w.is_layer_window() {
            w.set_keyboard_mode(if typing { KeyboardMode::Exclusive } else { KeyboardMode::None });
        }
    }
}

/// This desktop's implementation.
pub fn desktop() -> &'static dyn OnTop {
    &LayerShellOnTop
}

#[cfg(test)]
mod tests {
    /// The interface only holds if nothing else calls layer-shell directly.
    #[test]
    fn only_this_module_talks_to_layer_shell() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let mut checked = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "rs") || p.file_name().is_some_and(|n| n == "ontop.rs") {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            for needle in ["gtk4_layer_shell", "LayerShell", "KeyboardMode", "init_layer_shell"] {
                assert!(!src.contains(needle), "{} uses {needle}; go through ontop::desktop()", p.display());
            }
            checked += 1;
        }
        assert!(checked > 10, "found only {checked} source files in {dir}");
    }
}
