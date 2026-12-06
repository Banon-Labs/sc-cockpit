//! Sending a bound key to the game through a `uinput` virtual keyboard
//! (SPEC §7). The caller checks that the game window has focus first.
//!
//! Facts relied on (SOURCES.md, "Linux input and windows"): Wine's Wayland
//! driver turns the evdev code into the Windows scancode; modifier state is
//! only seen as key presses, so modifiers are pressed as keys; a key sent this
//! way was verified to reach Star Citizen. A new virtual device takes a moment
//! to be picked up by the compositor, so the keyboard is made ahead of use.

use std::time::Duration;

use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, EventType, InputEvent, KeyCode};

/// Pause between a modifier going down and the next key, and between taps.
pub const STEP: Duration = Duration::from_millis(25);
pub const TAP_GAP: Duration = Duration::from_millis(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Down(u16),
    Up(u16),
    Wait(Duration),
}

/// Press `codes` (modifiers first, key last) together `presses` times,
/// holding each for `hold`. Released in reverse order.
pub fn plan(codes: &[u16], presses: u32, hold: Duration) -> Vec<Step> {
    let mut out = Vec::new();
    for n in 0..presses.max(1) {
        if n > 0 {
            out.push(Step::Wait(TAP_GAP));
        }
        for (i, c) in codes.iter().enumerate() {
            if i > 0 {
                out.push(Step::Wait(STEP));
            }
            out.push(Step::Down(*c));
        }
        out.push(Step::Wait(hold));
        for c in codes.iter().rev() {
            out.push(Step::Up(*c));
        }
    }
    out
}

pub struct Keyboard {
    dev: VirtualDevice,
}

impl Keyboard {
    /// A virtual keyboard able to press every key the app knows a name for.
    pub fn new() -> std::io::Result<Keyboard> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for (_, _, code) in crate::keycodes::KEYS {
            keys.insert(KeyCode::new(*code));
        }
        let dev = VirtualDevice::builder()?.name("sc-cockpit keyboard").with_keys(&keys)?.build()?;
        Ok(Keyboard { dev })
    }

    pub fn run(&mut self, steps: &[Step]) -> std::io::Result<()> {
        let key = |c: u16, v: i32| InputEvent::new(EventType::KEY.0, c, v);
        let mut down: Vec<u16> = Vec::new();
        let result = (|| {
            for s in steps {
                match *s {
                    Step::Down(c) => {
                        self.dev.emit(&[key(c, 1)])?;
                        down.push(c);
                    }
                    Step::Up(c) => {
                        self.dev.emit(&[key(c, 0)])?;
                        down.retain(|d| *d != c);
                    }
                    Step::Wait(d) => std::thread::sleep(d),
                }
            }
            Ok(())
        })();
        // Never leave a key held, whatever went wrong.
        for c in down.into_iter().rev() {
            let _ = self.dev.emit(&[key(c, 0)]);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combo_and_multi_tap_plans() {
        let h = Duration::from_millis(60);
        assert_eq!(plan(&[38], 1, h), vec![Step::Down(38), Step::Wait(h), Step::Up(38)]);
        // RAlt+R: modifier first, released last.
        assert_eq!(plan(&[100, 19], 1, h), vec![Step::Down(100), Step::Wait(STEP), Step::Down(19), Step::Wait(h), Step::Up(19), Step::Up(100)]);
        let two = plan(&[38], 2, h);
        assert_eq!(two.iter().filter(|s| matches!(s, Step::Down(_))).count(), 2);
        assert_eq!(two[3], Step::Wait(TAP_GAP));
        assert_eq!(plan(&[38], 0, h).len(), 3, "zero presses still means one");
    }
}
