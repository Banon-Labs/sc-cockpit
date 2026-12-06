//! Sends a button's key to the game on its own thread (SPEC §7): checks that
//! the game window has focus right before pressing, and refuses otherwise.
//! The virtual keyboard is made when the controls are unlocked, so the
//! compositor has picked it up before the first press.

use std::sync::mpsc;
use std::time::Duration;

use sc_cockpit_core::keysend::{self, Keyboard};

use crate::focus::{self, Focus};

enum Job {
    Warm,
    Press { what: String, codes: Vec<u16>, presses: u32, hold: Duration },
}

pub struct Sender {
    tx: mpsc::Sender<Job>,
}

impl Sender {
    /// `results` gets one line per press: what was sent, or why not.
    pub fn start() -> (Sender, async_channel::Receiver<String>) {
        let (tx, rx) = mpsc::channel::<Job>();
        let (res_tx, res_rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            let mut kb: Option<Keyboard> = None;
            let make = |kb: &mut Option<Keyboard>| -> Result<(), String> {
                if kb.is_none() {
                    *kb = Some(Keyboard::new().map_err(|e| format!("cannot make the virtual keyboard (/dev/uinput): {e}"))?);
                }
                Ok(())
            };
            for job in rx {
                match job {
                    Job::Warm => {
                        let had = kb.is_some();
                        match make(&mut kb) {
                            Err(e) => {
                                let _ = res_tx.send_blocking(e);
                            }
                            Ok(()) if !had => {
                                let _ = res_tx.send_blocking("virtual keyboard ready".into());
                            }
                            Ok(()) => {}
                        }
                    }
                    Job::Press { what, codes, presses, hold } => {
                        let fresh = kb.is_none();
                        let line = match make(&mut kb) {
                            Err(e) => e,
                            Ok(()) => {
                                if fresh {
                                    // Give the compositor time to pick up the new device.
                                    std::thread::sleep(Duration::from_millis(400));
                                }
                                match focus::game() {
                                    Focus::Game => match kb.as_mut().expect("made").run(&keysend::plan(&codes, presses, hold)) {
                                        Ok(()) => format!("sent {what}"),
                                        Err(e) => format!("sending {what} failed: {e}"),
                                    },
                                    Focus::NotGame => format!("not sent ({what}): the game window does not have keyboard focus"),
                                    Focus::Unknown => format!("not sent ({what}): this desktop cannot tell the app whether the game has focus"),
                                }
                            }
                        };
                        let _ = res_tx.send_blocking(line);
                    }
                }
            }
        });
        (Sender { tx }, res_rx)
    }

    pub fn warm(&self) {
        let _ = self.tx.send(Job::Warm);
    }

    pub fn press(&self, what: String, codes: Vec<u16>, presses: u32, hold: f32) {
        let _ = self.tx.send(Job::Press { what, codes, presses, hold: Duration::from_secs_f32(hold.clamp(0.02, 3.0)) });
    }
}
