//! The four file formats, chosen by the file's extension.

/// A file whose extension says how its SOPS metadata is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A JSON file.
    Json,
    /// A YAML file.
    Yaml,
    /// An INI file.
    Ini,
    /// Any other name: a dotenv file.
    Dotenv,
}

impl Format {
    /// The format of the file at `file`; every name that is not JSON, YAML or INI is dotenv.
    #[must_use]
    pub fn for_file(file: &str) -> Self {
        let extension = file.rsplit_once('.').map(|(_, extension)| extension);
        match extension {
            Some("json") => Self::Json,
            Some("yaml" | "yml") => Self::Yaml,
            Some("ini") => Self::Ini,
            _ => Self::Dotenv,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Format;

    #[test]
    fn structured_extensions_have_their_format() {
        assert_eq!(Format::for_file("a.json"), Format::Json);
        assert_eq!(Format::for_file("a.yaml"), Format::Yaml);
        assert_eq!(Format::for_file("dir/a.yml"), Format::Yaml);
        assert_eq!(Format::for_file("a.ini"), Format::Ini);
    }

    #[test]
    fn every_other_name_is_dotenv() {
        assert_eq!(Format::for_file("a.env"), Format::Dotenv);
        assert_eq!(Format::for_file(".env"), Format::Dotenv);
        assert_eq!(Format::for_file("secrets"), Format::Dotenv);
        assert_eq!(Format::for_file("a.pem"), Format::Dotenv);
    }
}
