//! Comparing what a host reported with what a commit declares, and showing compose text.

mod difference;
mod redaction;

pub use difference::classify;
pub use redaction::redacted;
