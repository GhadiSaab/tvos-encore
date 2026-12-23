//! Matte after 0.3.1: its APIs are named `dev.mattetv.*`.

use matte_sdk_mattetv as sdk;

// Matte's file as it is: `platform::app` goes unused here, and its
// handler's type is spelled out.
#[allow(dead_code, clippy::type_complexity)]
#[path = "platform.rs"]
mod platform;
#[path = "system.rs"]
mod system;

pub use system::connect;
