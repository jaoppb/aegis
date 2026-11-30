//! The user that owns a file on the host.

use std::fmt;

/// The numeric id of a user on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnerId(u32);

impl OwnerId {
    /// The user with id `value`.
    #[must_use]
    pub const fn new(value: u32) -> Self {
        Self(value)
    }
}

impl OwnerId {
    /// The user the rendered agent runs as: the images set none, so it is root.
    #[must_use]
    pub const fn agent() -> Self {
        Self(0)
    }

    /// Whether this is the user the rendered agent runs as.
    #[must_use]
    pub const fn is_agent(self) -> bool {
        self.0 == Self::agent().0
    }

    /// The `user:group` that hands a file to this user, as `chown` takes it.
    #[must_use]
    pub fn chown_target(self) -> String {
        format!("{0}:{0}", self.0)
    }
}

impl fmt::Display for OwnerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "uid {}", self.0)
    }
}
