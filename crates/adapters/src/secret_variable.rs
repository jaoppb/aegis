//! A secret an environment variable carries, or a file named by a `_FILE` variable: the way a
//! deployment hands one over without putting it in the process environment (systemd
//! `LoadCredential=`, Docker or Kubernetes secrets).

use std::io;
use std::path::Path;

use crate::api::ServeError;

/// A secret variable and its `_FILE` twin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SecretVariable {
    value: &'static str,
    file: &'static str,
}

impl SecretVariable {
    /// The variable that holds the secret and the variable that names the file that holds it.
    pub(crate) const fn new(value: &'static str, file: &'static str) -> Self {
        Self { value, file }
    }

    /// The secret of the process environment.
    ///
    /// # Errors
    ///
    /// Returns a [`ServeError`] when neither variable is set, both are, or the file cannot be read
    /// or is empty. No error carries the secret.
    pub(crate) fn from_env(self) -> Result<String, ServeError> {
        self.resolve(&|name| std::env::var(name).ok(), &std::fs::read_to_string)
    }

    fn resolve(
        self,
        lookup: &impl Fn(&str) -> Option<String>,
        read: &impl Fn(&Path) -> io::Result<String>,
    ) -> Result<String, ServeError> {
        match (lookup(self.value), lookup(self.file)) {
            (Some(_), Some(_)) => Err(self.both()),
            (Some(secret), None) => Ok(secret),
            (None, Some(path)) => self.from_file(Path::new(&path), read),
            (None, None) => Err(ServeError::Missing(self.value)),
        }
    }

    fn both(self) -> ServeError {
        ServeError::Invalid {
            variable: self.file,
            cause: format!("{} is set too: set only one of them", self.value),
        }
    }

    fn from_file(
        self,
        path: &Path,
        read: &impl Fn(&Path) -> io::Result<String>,
    ) -> Result<String, ServeError> {
        let invalid = |cause: String| ServeError::Invalid {
            variable: self.file,
            cause,
        };
        let text = read(path)
            .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
        let line = text.strip_suffix('\n').unwrap_or(&text);
        let secret = line.strip_suffix('\r').unwrap_or(line);
        if secret.is_empty() {
            return Err(invalid(format!("{} is empty", path.display())));
        }
        Ok(secret.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: SecretVariable = SecretVariable::new("AEGIS_X", "AEGIS_X_FILE");

    fn resolved(set: &[(&str, &str)], file: &str) -> Result<String, ServeError> {
        let lookup = |name: &str| {
            set.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        };
        SECRET.resolve(&lookup, &|_| Ok(file.to_owned()))
    }

    #[test]
    fn the_plain_variable_is_the_secret() {
        assert_eq!(resolved(&[("AEGIS_X", "s3")], "").unwrap(), "s3");
    }

    #[test]
    fn the_file_holds_the_secret_without_its_trailing_newline() {
        let set = [("AEGIS_X_FILE", "/run/credentials/x")];
        assert_eq!(resolved(&set, "s3\n").unwrap(), "s3");
        assert_eq!(resolved(&set, "s3\r\n").unwrap(), "s3");
        assert_eq!(resolved(&set, "s3\n\n").unwrap(), "s3\n");
    }

    #[test]
    fn neither_variable_set_is_a_missing_variable() {
        let error = resolved(&[], "").unwrap_err();
        assert!(matches!(error, ServeError::Missing("AEGIS_X")));
    }

    #[test]
    fn both_variables_set_is_refused_and_names_both_without_the_secret() {
        let set = [("AEGIS_X", "plain-secret"), ("AEGIS_X_FILE", "/f")];
        let text = resolved(&set, "file-secret").unwrap_err().to_string();
        assert!(
            text.contains("AEGIS_X_FILE") && text.contains("AEGIS_X "),
            "{text}"
        );
        assert!(!text.contains("secret"), "{text}");
    }

    #[test]
    fn an_empty_file_is_refused() {
        let error = resolved(&[("AEGIS_X_FILE", "/f")], "\n").unwrap_err();
        assert!(error.to_string().contains("is empty"), "{error}");
    }

    #[test]
    fn an_unreadable_file_is_refused_and_names_the_path() {
        let lookup = |name: &str| (name == "AEGIS_X_FILE").then(|| "/missing".to_owned());
        let error = SECRET
            .resolve(&lookup, &|_| Err(io::Error::from(io::ErrorKind::NotFound)))
            .unwrap_err();
        assert!(error.to_string().contains("/missing"), "{error}");
    }
}
