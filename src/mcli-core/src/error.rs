use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// A required environment variable is missing or unusable.
    Environment,
    /// A path is relative, too long or of the wrong kind.
    Path,
    /// Ownership or mode bits make a path unsafe to use.
    Permission,
    Io,
    /// The agent is not running or does not answer.
    Unavailable,
}

#[derive(Debug)]
pub struct McliError {
    pub code: ErrorCode,
    pub message: String,
    /// What the user can do about it.
    pub hint: Option<String>,
}

impl McliError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl fmt::Display for McliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, "\nhint: {hint}")?;
        }
        Ok(())
    }
}

impl std::error::Error for McliError {}
