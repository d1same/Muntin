use std::fmt;

#[derive(Debug)]
pub enum MuntinError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Win32(windows::core::Error),
    Validation(String),
    Security(String),
    #[cfg(feature = "standalone-updater")]
    Update(String),
}

impl fmt::Display for MuntinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Json(e) => write!(f, "JSON error: {e}"),
            Self::Win32(e) => write!(f, "Win32 error: {e}"),
            Self::Validation(msg) => write!(f, "Validation error: {msg}"),
            Self::Security(msg) => write!(f, "Security check failed: {msg}"),
            #[cfg(feature = "standalone-updater")]
            Self::Update(msg) => write!(f, "Update error: {msg}"),
        }
    }
}

impl std::error::Error for MuntinError {}

impl From<std::io::Error> for MuntinError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for MuntinError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<windows::core::Error> for MuntinError {
    fn from(value: windows::core::Error) -> Self {
        Self::Win32(value)
    }
}

pub type Result<T> = std::result::Result<T, MuntinError>;
