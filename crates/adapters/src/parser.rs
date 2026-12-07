//! The [`StackParser`] over `serde_norway` (compose) and `toml` (policy).

use aegis_application::{ParseError, StackParser};
use aegis_domain::{ComposeSummary, ImagePins, StackPolicy};

use crate::host_values::HostValues;
use crate::{compose, policy};

/// Parses `compose.yaml` and `aegis.toml` files, resolving the `${AEGIS_HOST_*}` a mount source
/// starts with from the values of one host.
#[derive(Debug, Clone)]
pub struct SerdeStackParser {
    values: HostValues,
}

impl SerdeStackParser {
    /// A parser that resolves host variables from `values`.
    #[must_use]
    pub const fn new(values: HostValues) -> Self {
        Self { values }
    }

    /// A parser for validation with no host: every host variable has a stand-in value.
    #[must_use]
    pub fn offline() -> Self {
        Self::new(HostValues::stand_ins())
    }
}

impl StackParser for SerdeStackParser {
    fn parse_compose(&self, text: &str) -> Result<ComposeSummary, ParseError> {
        compose::parse_with(text, &self.values)
    }

    fn parse_policy(&self, text: &str) -> Result<StackPolicy, ParseError> {
        policy::parse(text)
    }

    fn parse_fleet(&self, text: &str) -> Result<ImagePins, ParseError> {
        policy::parse_fleet(text)
    }
}
