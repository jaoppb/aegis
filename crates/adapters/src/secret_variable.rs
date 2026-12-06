//! A secret an environment variable carries, or a file named by a `_FILE` variable: the way a
//! deployment hands one over without putting it in the process environment (systemd
//! `LoadCredential=`, Docker or Kubernetes secrets).

use crate::api::ServeError;

/// A secret variable and its `_FILE` twin.
#[derive(Debug, Clone, Copy)]
pub struct SecretVariable {
    value: &'static str,
    file: &'static str,
}

/// Where a secret is.
#[derive(Debug, PartialEq, Eq)]
enum Source {
    Plain(String),
    File(String),
}

impl SecretVariable {
    /// The variable that holds the secret and the variable that names the file that holds it.
    #[must_use]
    pub const fn new(value: &'static str, file: &'static str) -> Self {
        Self { value, file }
    }

    /// The secret of the process environment.
    ///
    /// # Errors
    ///
    /// Returns a [`ServeError`] when neither variable is set, both are, or the file cannot be read
    /// or is empty. No error carries the secret.
    pub fn in_environment(self) -> Result<String, ServeError> {
        let plain = std::env::var(self.value).ok();
        let file = std::env::var(self.file).ok();
        match self.source(plain, file)? {
            Source::Plain(secret) => Ok(secret),
            Source::File(path) => self.in_file(&path),
        }
    }

    fn source(self, plain: Option<String>, file: Option<String>) -> Result<Source, ServeError> {
        match (plain, file) {
            (Some(_), Some(_)) => Err(self.both()),
            (Some(secret), None) => Ok(Source::Plain(secret)),
            (None, Some(path)) => Ok(Source::File(path)),
            (None, None) => Err(ServeError::Missing(self.value)),
        }
    }

    fn in_file(self, path: &str) -> Result<String, ServeError> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| self.invalid(format!("cannot read {path}: {error}")))?;
        self.trimmed(&text, path)
    }

    fn trimmed(self, text: &str, path: &str) -> Result<String, ServeError> {
        let line = text.strip_suffix('\n').unwrap_or(text);
        let secret = line.strip_suffix('\r').unwrap_or(line);
        (!secret.is_empty())
            .then(|| secret.to_owned())
            .ok_or_else(|| self.invalid(format!("{path} is empty")))
    }

    fn both(self) -> ServeError {
        self.invalid(format!("{} is set too: set only one of them", self.value))
    }

    const fn invalid(self, cause: String) -> ServeError {
        ServeError::Invalid {
            variable: self.file,
            cause,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: SecretVariable = SecretVariable::new("AEGIS_X", "AEGIS_X_FILE");

    #[test]
    fn the_plain_variable_is_the_secret() {
        let source = SECRET.source(Some(String::from("s3")), None).unwrap();
        assert_eq!(source, Source::Plain("s3".to_owned()));
    }

    #[test]
    fn the_file_variable_names_the_file_of_the_secret() {
        let source = SECRET
            .source(None, Some(String::from("/run/credentials/x")))
            .unwrap();
        assert_eq!(source, Source::File("/run/credentials/x".to_owned()));
    }

    #[test]
    fn neither_variable_set_is_a_missing_variable() {
        let error = SECRET.source(None, None).unwrap_err();
        assert!(matches!(error, ServeError::Missing("AEGIS_X")));
    }

    #[test]
    fn both_variables_set_is_refused_and_names_both_without_the_secret() {
        let error = SECRET
            .source(Some(String::from("plain-secret")), Some(String::from("/f")))
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("AEGIS_X_FILE"), "{message}");
        assert!(message.contains("AEGIS_X is set too"), "{message}");
        assert!(!message.contains("plain-secret"), "{message}");
    }

    #[test]
    fn a_file_secret_loses_one_trailing_newline_and_nothing_else() {
        assert_eq!(SECRET.trimmed("s3\n", "f").unwrap(), "s3");
        assert_eq!(SECRET.trimmed("s3\r\n", "f").unwrap(), "s3");
        assert_eq!(SECRET.trimmed("s3\n\n", "f").unwrap(), "s3\n");
        assert_eq!(SECRET.trimmed(" s3 ", "f").unwrap(), " s3 ");
    }

    #[test]
    fn an_empty_file_is_refused() {
        let error = SECRET.trimmed("\n", "/f").unwrap_err();
        assert!(error.to_string().contains("/f is empty"), "{error}");
    }

    #[test]
    fn an_unreadable_file_is_refused_and_names_the_path() {
        let error = SECRET.in_file("/nonexistent/aegis-secret").unwrap_err();
        assert!(
            error.to_string().contains("/nonexistent/aegis-secret"),
            "{error}"
        );
    }

    #[test]
    fn a_file_on_disk_gives_its_secret() {
        let path = std::env::temp_dir().join(format!("aegis-secret-{}", std::process::id()));
        std::fs::write(&path, "tskey-client-abc\n").unwrap();
        let secret = SECRET.in_file(path.to_str().unwrap());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(secret.unwrap(), "tskey-client-abc");
    }
}
