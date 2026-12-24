//! The file formats, chosen by the file's extension and, for a name without one of its own, by the
//! content.

use serde_json::{Map, Value};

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
    /// Any other name whose content is a whole file sealed as one value.
    Binary,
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

    /// The format of the file at `file` that holds `text`: a name that is not JSON, YAML or INI
    /// is binary when `text` is a JSON object of exactly `data` and `sops`, else dotenv.
    #[must_use]
    pub fn detect(file: &str, text: &str) -> Self {
        match Self::for_file(file) {
            Self::Dotenv if is_whole_file(text) => Self::Binary,
            named => named,
        }
    }
}

/// Whether `text` is laid out as `sops` writes the binary format.
fn is_whole_file(text: &str) -> bool {
    let object = serde_json::from_str::<Map<String, Value>>(text);
    object.is_ok_and(|object| {
        object.len() == 2 && object.contains_key("data") && object.contains_key("sops")
    })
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
    fn a_name_without_a_format_of_its_own_is_binary_when_its_content_says_so() {
        let whole = r#"{"data": "ENC[x]", "sops": {}}"#;
        let found = ["token", "id.pem", ".env"].map(|name| Format::detect(name, whole));
        assert_eq!(found, [Format::Binary; 3]);
        assert_eq!(Format::detect("a.json", whole), Format::Json);
        let others = [
            "A=1\n",
            r#"{"data": 1}"#,
            r#"{"data": 1, "sops": {}, "x": 2}"#,
        ];
        let found = others.map(|other| Format::detect("token", other));
        assert_eq!(found, [Format::Dotenv; 3]);
    }

    #[test]
    fn every_other_name_is_dotenv() {
        assert_eq!(Format::for_file("a.env"), Format::Dotenv);
        assert_eq!(Format::for_file(".env"), Format::Dotenv);
        assert_eq!(Format::for_file("secrets"), Format::Dotenv);
        assert_eq!(Format::for_file("a.pem"), Format::Dotenv);
    }
}
