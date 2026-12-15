use std::error::Error;
use std::fmt;

#[derive(Debug)]
pub enum CoreError {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    InvalidSetting(String),
    InvalidPath(String),
    InvalidConsole(String),
    Probe(String),
    Lock,
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::InvalidSetting(msg)
            | Self::InvalidPath(msg)
            | Self::InvalidConsole(msg)
            | Self::Probe(msg) => write!(f, "{msg}"),
            Self::Lock => write!(f, "Desktop core database is busy."),
        }
    }
}

impl Error for CoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Sqlite(err) => Some(err),
            Self::InvalidSetting(_)
            | Self::InvalidPath(_)
            | Self::InvalidConsole(_)
            | Self::Probe(_)
            | Self::Lock => None,
        }
    }
}

impl From<std::io::Error> for CoreError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<rusqlite::Error> for CoreError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}

impl From<CoreError> for String {
    fn from(value: CoreError) -> Self {
        value.to_string()
    }
}
