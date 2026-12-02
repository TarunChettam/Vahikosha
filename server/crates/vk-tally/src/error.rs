use thiserror::Error;

pub type Result<T> = std::result::Result<T, TallyError>;

/// What went wrong talking to Tally, in terms a person can act on.
#[derive(Debug, Error)]
pub enum TallyError {
    #[error("Tally is not running, or its connection port is not switched on (looked at {0})")]
    NotRunning(String),
    #[error("Tally took too long to answer")]
    Timeout,
    #[error("company \"{0}\" is not open in Tally")]
    CompanyNotLoaded(String),
    #[error("Tally reported an error: {0}")]
    Tally(String),
    #[error("Tally's reply could not be read: {0}")]
    BadReply(String),
    #[error("network error talking to Tally: {0}")]
    Network(String),
}

impl TallyError {
    /// Stable code for the API and the screens.
    pub fn code(&self) -> &'static str {
        match self {
            TallyError::NotRunning(_) => "tally_not_running",
            TallyError::Timeout => "tally_timeout",
            TallyError::CompanyNotLoaded(_) => "tally_company_not_loaded",
            TallyError::Tally(_) => "tally_error",
            TallyError::BadReply(_) => "tally_bad_reply",
            TallyError::Network(_) => "tally_network",
        }
    }
}
