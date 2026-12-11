//! SendIt core: the LAN room server shared by the desktop app and the headless CLI.
pub mod room;
pub mod util;
pub mod zip;

pub use room::{Hooks, Info, NotifyMode, PickKind, Room, RoomEvent, RoomOptions, HOST_ID};
