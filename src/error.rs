//! What can go wrong talking to Spotify, as Encore tells it apart.

use crate::http;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No Spotify account on this TV.
    SignedOut,
    /// Spotify refused this account's music (403): in Development Mode,
    /// the account isn't under the app's User Management.
    NotListed,
    /// Signing in or refreshing the session failed: sign in again.
    SignIn(String),
    /// The TV isn't one of the signed-in account's devices.
    NotADevice(String),
    /// The request itself.
    Http(http::Error),
    /// An answer Encore couldn't read.
    Decode(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::SignedOut => write!(f, "not signed in to Spotify"),
            Error::NotListed => write!(f, "Spotify answered 403: the account isn't under the app's User Management"),
            Error::SignIn(why) => write!(f, "Spotify sign-in: {why}"),
            Error::NotADevice(name) => write!(f, "“{name}” isn't among this account's devices"),
            Error::Http(err) => write!(f, "Spotify: {err}"),
            Error::Decode(why) => write!(f, "Spotify's answer: {why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<http::Error> for Error {
    fn from(err: http::Error) -> Self {
        match err {
            http::Error::Status(403) => Error::NotListed,
            err => Error::Http(err),
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Error::Decode(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
