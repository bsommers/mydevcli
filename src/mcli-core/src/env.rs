//! Seams for the process environment and the wall clock, so tests can fake both.

use std::ffi::OsString;
use std::time::SystemTime;

/// Read access to environment variables. Values are raw: paths need not be UTF-8.
pub trait Env {
    fn var(&self, key: &str) -> Option<OsString>;
}

pub trait Clock {
    fn now(&self) -> SystemTime;
}

pub struct SystemEnv;

impl Env for SystemEnv {
    fn var(&self, key: &str) -> Option<OsString> {
        std::env::var_os(key)
    }
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}
