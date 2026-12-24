//! The age-only subset of the SOPS file format, in pure Rust: no IO, no environment, no clock.
//!
//! [`decrypt`] turns the text of an encrypted dotenv, INI, YAML, JSON or binary file into its
//! plaintext with the caller's age identities, and [`encrypt_dotenv`] and [`encrypt_binary`] do the
//! reverse for one recipient. The MAC of a file is always verified. It exists for Aegis and is not a supported API.

mod engine;

pub use engine::{
    Error, Format, NewIdentity, Plaintext, decrypt, encrypt_binary, encrypt_dotenv,
    generate_identity,
};
