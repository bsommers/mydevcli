//! Types shared by every `mcli` component. No async runtime, no network.

mod decision;
mod env;
mod error;
mod home;

pub use decision::{Decision, Mode};
pub use env::{Clock, Env, SystemClock, SystemEnv};
pub use error::{ErrorCode, McliError};
pub use home::McliHome;
