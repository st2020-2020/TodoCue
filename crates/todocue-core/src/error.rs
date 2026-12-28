//! The errors every interface shares. Codes and messages are part of the API (`docs/api.md`).

use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    DeadlineConfirmationRequired,
    Validation,
    NotFound,
    VersionConflict,
    InvalidState,
    IdempotencyMismatch,
    Unauthorized,
    Unavailable,
    Internal,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::DeadlineConfirmationRequired => "DEADLINE_CONFIRMATION_REQUIRED",
            Code::Validation => "VALIDATION_ERROR",
            Code::NotFound => "NOT_FOUND",
            Code::VersionConflict => "VERSION_CONFLICT",
            Code::InvalidState => "INVALID_STATE",
            Code::IdempotencyMismatch => "IDEMPOTENCY_MISMATCH",
            Code::Unauthorized => "UNAUTHORIZED",
            Code::Unavailable => "UNAVAILABLE",
            Code::Internal => "INTERNAL",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        use Code::*;
        let all = [
            DeadlineConfirmationRequired, Validation, NotFound, VersionConflict, InvalidState, IdempotencyMismatch,
            Unauthorized, Unavailable, Internal,
        ];
        all.into_iter().find(|code| code.as_str() == name)
    }
    pub fn http_status(self) -> u16 {
        match self {
            Code::Validation => 400,
            Code::Unauthorized => 401,
            Code::NotFound => 404,
            Code::DeadlineConfirmationRequired | Code::VersionConflict | Code::InvalidState => 409,
            Code::IdempotencyMismatch => 422,
            Code::Internal => 500,
            Code::Unavailable => 503,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Error {
    pub code: Code,
    pub message: String,
    pub details: Option<Value>,
    /// An unexpected failure: its text goes to the log, not to clients.
    pub unexpected: bool,
    /// `SQLITE_BUSY` and the like, when that is what went wrong.
    pub sqlite: Option<&'static str>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), details: None, unexpected: false, sqlite: None }
    }
    pub fn with(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(Code::Validation, message)
    }
    pub fn invalid_state(message: impl Into<String>) -> Self {
        Self::new(Code::InvalidState, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(Code::Internal, message)
    }
    fn unexpected(message: impl Into<String>) -> Self {
        Self { unexpected: true, ..Self::internal(message) }
    }
    pub fn not_found(what: &str, id: &str) -> Self {
        Self::new(Code::NotFound, format!("{what} {id} not found")).with(json!({ "id": id }))
    }
    pub fn conflict(id: &str, expected: i64, actual: i64) -> Self {
        Self::new(
            Code::VersionConflict,
            format!("version conflict for {id}: expected {expected}, current {actual}"),
        )
        .with(json!({ "id": id, "expectedVersion": expected, "currentVersion": actual }))
    }
    pub fn body(&self) -> Value {
        let mut error = json!({ "code": self.code.as_str(), "message": self.message });
        if let Some(details) = &self.details {
            error["details"] = details.clone();
        }
        json!({ "error": error })
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}
impl std::error::Error for Error {}
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        let sqlite = error.sqlite_error_code().map(sqlite_name);
        Self { sqlite, ..Self::unexpected(error.to_string()) }
    }
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::unexpected(error.to_string())
    }
}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::unexpected(error.to_string())
    }
}

fn sqlite_name(code: rusqlite::ErrorCode) -> &'static str {
    use rusqlite::ErrorCode::*;
    match code {
        DatabaseBusy => "SQLITE_BUSY",
        DatabaseLocked => "SQLITE_LOCKED",
        DatabaseCorrupt => "SQLITE_CORRUPT",
        NotADatabase => "SQLITE_NOTADB",
        DiskFull => "SQLITE_FULL",
        CannotOpen => "SQLITE_CANTOPEN",
        ReadOnly => "SQLITE_READONLY",
        PermissionDenied => "SQLITE_PERM",
        SystemIoFailure => "SQLITE_IOERR",
        ConstraintViolation => "SQLITE_CONSTRAINT",
        OutOfMemory => "SQLITE_NOMEM",
        _ => "SQLITE_ERROR",
    }
}
