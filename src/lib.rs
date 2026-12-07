//! Encore's parts that aren't its screen: Soloist's WebSocket API, the
//! manager that downloads and runs Soloist, the bridge's sound into TV OS's
//! audio stream, and the setup page for the phone.

pub mod audio;
pub mod catalog;
pub mod manager;
pub mod oauth;
pub mod setup;
pub mod soloist;
pub mod spotify;
pub mod ws;
