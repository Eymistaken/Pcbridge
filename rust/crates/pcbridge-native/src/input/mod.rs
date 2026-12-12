//! Keyboard, pointer and relative-pointer behavior above the devices.
//!
//! What is here never touches a device: combos and their 30 ms pause, held
//! keys and buttons with the 120 s auto-release, fail-closed recovery, smooth
//! paths and the 60 ms click hold. `platform::linux::input` supplies the
//! uinput devices that write the events.

mod keyboard;
mod keys;
mod pointer;
mod relative;
pub(crate) mod requests;

pub use keyboard::*;
pub use keys::{Key, supported_key_names, supported_keys};
pub use pointer::*;
pub use relative::*;
