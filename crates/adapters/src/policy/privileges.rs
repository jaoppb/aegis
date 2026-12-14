//! The `[privileges.<service>]` tables of `aegis.toml`: the devices and capabilities a stack
//! declares for its services (#178).

use std::collections::BTreeMap;

use aegis_application::ParseError;
use aegis_domain::{
    Capabilities, Capability, Device, Devices, Grant, KeyPath, Line, Place, ServiceGrant,
    ServiceGrants, ServiceName, ValueError,
};
use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, ValueDeserializer};

use super::{line_at, shaped};

/// What one `[privileges.<service>]` table holds.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGrant {
    devices: Option<Vec<Spanned<String>>>,
    cap_add: Option<Vec<Spanned<String>>>,
}

/// Take the `privileges` table out of the document and read it on its own, so the top-level
/// struct stays small; its errors are blamed on the keys under `privileges`.
pub(super) fn take(text: &str, top: &mut DeTable<'_>) -> Result<ServiceGrants, ParseError> {
    let Some((_, value)) = top.remove_entry("privileges") else {
        return Ok(ServiceGrants::default());
    };
    let base = KeyPath::root().key("privileges");
    let raw: BTreeMap<String, Spanned<RawGrant>> =
        serde_path_to_error::deserialize(ValueDeserializer::from(value))
            .map_err(|error| shaped(text, &error, base))?;
    raw.into_iter()
        .map(|(service, grant)| declaration(text, &service, grant))
        .collect()
}

/// A string of the file, where it is written and what it is blamed on.
struct Entry {
    text: String,
    path: KeyPath,
    line: Option<Line>,
}

impl Entry {
    fn read<Item>(
        self,
        read: impl Fn(String) -> Result<Item, ValueError>,
    ) -> Result<Item, ParseError> {
        read(self.text).map_err(|error| ParseError::InvalidValue {
            path: self.path,
            reason: error.to_string(),
            line: self.line,
        })
    }
}

/// The text of the file and the table being read.
struct Table<'text> {
    text: &'text str,
    path: KeyPath,
}

fn declaration(
    text: &str,
    service: &str,
    raw: Spanned<RawGrant>,
) -> Result<ServiceGrant, ParseError> {
    let table = Table {
        text,
        path: KeyPath::root().key("privileges").key(service),
    };
    let place = Place::new(line_at(text, raw.span().start));
    let written = place.line();
    let named = Entry {
        text: service.to_owned(),
        path: table.path.clone(),
        line: written,
    };
    let name = named.read(ServiceName::new)?;
    let raw = raw.into_inner();
    let devices = table.entries("devices", raw.devices);
    let devices = devices.into_iter().map(|entry| entry.read(Device::new));
    let added = table.entries("cap_add", raw.cap_add);
    let added = added
        .into_iter()
        .map(|entry| entry.read(|name| Capability::new(&name)));
    let grant = Grant::new(
        devices.collect::<Result<Devices, _>>()?,
        added.collect::<Result<Capabilities, _>>()?,
    );
    Ok(ServiceGrant::new(name, grant, place))
}

impl Table<'_> {
    /// The entries of the list `key`, each with its own line.
    fn entries(&self, key: &str, raw: Option<Vec<Spanned<String>>>) -> Vec<Entry> {
        let path = self.path.key(key);
        let listed = raw.unwrap_or_default().into_iter().enumerate();
        let sited = listed.map(|(position, entry)| Entry {
            path: path.index(position),
            line: line_at(self.text, entry.span().start),
            text: entry.into_inner(),
        });
        sited.collect()
    }
}
