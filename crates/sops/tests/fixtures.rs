//! Decrypts files written by real `sops`, compared with what `sops decrypt` printed for them.

use aegis_sops::{Error, Format, decrypt, encrypt_binary, encrypt_dotenv, generate_identity};
use serde_norway::Value;

#[cfg(test)]
macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../../../tests/fixtures/sops/", $name))
    };
}

#[cfg(test)]
fn key(text: &str) -> age::x25519::Identity {
    let line = text
        .lines()
        .find(|line| line.starts_with("AGE-SECRET-KEY-"));
    line.unwrap().parse().unwrap()
}

#[cfg(test)]
fn first() -> age::x25519::Identity {
    key(fixture!("first.key"))
}

#[cfg(test)]
fn second() -> age::x25519::Identity {
    key(fixture!("second.key"))
}

#[cfg(test)]
fn as_identity(key: &age::x25519::Identity) -> &dyn age::Identity {
    key
}

#[cfg(test)]
fn open(text: &str, format: Format, keys: &[&age::x25519::Identity]) -> Result<String, Error> {
    let identities: Vec<&dyn age::Identity> = keys.iter().copied().map(as_identity).collect();
    decrypt(text, format, &identities).map(|text| text.expose().to_owned())
}

/// The document in `text`, written again so that two layouts compare by content and order.
#[cfg(test)]
fn normalized(text: &str) -> String {
    let value: Value = serde_norway::from_str(text).unwrap();
    serde_norway::to_string(&value).unwrap()
}

#[cfg(test)]
fn assert_lines(encrypted: &str, format: Format, plain: &str) {
    let opened = open(encrypted, format, &[&first()]).unwrap();
    assert_eq!(opened, plain);
}

#[test]
fn dotenv_files_decrypt_to_the_bytes_sops_prints() {
    assert_lines(
        fixture!("dotenv.enc.env"),
        Format::Dotenv,
        fixture!("dotenv.enc.env.plain"),
    );
    assert_lines(
        fixture!("two-recipients.enc.env"),
        Format::Dotenv,
        fixture!("two-recipients.enc.env.plain"),
    );
}

#[test]
fn an_ini_file_decrypts_to_the_bytes_sops_prints() {
    assert_lines(
        fixture!("ini.enc.ini"),
        Format::Ini,
        fixture!("ini.enc.ini.plain"),
    );
}

#[cfg(test)]
fn assert_document(encrypted: &str, format: Format, plain: &str) {
    let opened = open(encrypted, format, &[&first()]).unwrap();
    assert_eq!(normalized(&opened), normalized(&as_read_back(plain)));
}

/// `sops` prints negative zero as an integer literal, which would read back as zero.
#[cfg(test)]
fn as_read_back(plain: &str) -> String {
    plain.replace("negative_zero: -0\n", "negative_zero: -0.0\n")
}

#[test]
fn yaml_and_json_files_decrypt_to_the_same_keys_order_values_and_types() {
    let yaml = fixture!("yaml.enc.yaml.plain");
    assert_document(fixture!("yaml.enc.yaml"), Format::Yaml, yaml);
    assert_document(fixture!("older.enc.yaml"), Format::Yaml, yaml);
    assert_document(fixture!("mac-only.enc.yaml"), Format::Yaml, yaml);
    assert_document(
        fixture!("json.enc.json"),
        Format::Json,
        fixture!("json.enc.json.plain"),
    );
}

#[test]
fn a_second_recipient_opens_the_file_too() {
    let text = fixture!("two-recipients.enc.env");
    let opened = open(text, Format::Dotenv, &[&second()]).unwrap();
    assert_eq!(opened, fixture!("two-recipients.enc.env.plain"));
}

#[test]
fn two_key_groups_need_both_keys() {
    let both = [&first(), &second()];
    let env = open(fixture!("groups.enc.env"), Format::Dotenv, &both).unwrap();
    assert_eq!(env, fixture!("groups.enc.env.plain"));
    let ini = open(fixture!("groups.enc.ini"), Format::Ini, &both).unwrap();
    assert_eq!(ini, fixture!("groups.enc.ini.plain"));
    let yaml = open(fixture!("groups.enc.yaml"), Format::Yaml, &both).unwrap();
    let plain = fixture!("groups.enc.yaml.plain");
    assert_eq!(normalized(&yaml), normalized(&as_read_back(plain)));
    let one = open(fixture!("groups.enc.env"), Format::Dotenv, &[&first()]);
    assert_eq!(one, Err(Error::ThresholdNotMet));
}

/// `text` with the first base64 character of the field after `marker` changed.
#[cfg(test)]
fn tampered(text: &str, marker: &str) -> String {
    let (before, after) = text.split_once(marker).unwrap();
    let mut rest = after.chars();
    let new = if rest.next() == Some('A') { 'B' } else { 'A' };
    format!("{before}{marker}{new}{}", rest.as_str())
}

#[test]
fn a_changed_value_mac_or_time_is_a_mac_mismatch() {
    let env = fixture!("dotenv.enc.env");
    let value = tampered(env, "\nA=ENC[AES256_GCM,data:");
    let mac = tampered(env, "sops_mac=ENC[AES256_GCM,data:");
    let time = env.replace("sops_lastmodified=2", "sops_lastmodified=1");
    let plain = env.replace("NOTE_unencrypted=plain", "NOTE_unencrypted=Plain");
    for changed in [value, mac, time, plain] {
        let refused = open(&changed, Format::Dotenv, &[&first()]);
        assert_eq!(refused, Err(Error::MacMismatch));
    }
}

#[test]
fn a_key_that_is_not_a_recipient_is_refused() {
    let stranger = generate_identity().unwrap();
    let stranger = stranger.secret().parse().unwrap();
    let refused = open(fixture!("dotenv.enc.env"), Format::Dotenv, &[&stranger]);
    assert_eq!(refused, Err(Error::NotForThisKey));
}

#[test]
fn an_unknown_type_and_a_comment_rule_are_refused() {
    let env = fixture!("dotenv.enc.env");
    let strange = env.replacen("type:str", "type:blob", 1);
    let refused = open(&strange, Format::Dotenv, &[&first()]);
    assert_eq!(refused, Err(Error::Malformed));
    let ruled = format!("{env}sops_unencrypted_comment_regex=x\n");
    let refused = open(&ruled, Format::Dotenv, &[&first()]);
    assert_eq!(refused, Err(Error::Malformed));
}

#[test]
fn an_encrypted_dotenv_file_decrypts_to_what_was_encrypted() {
    let made = generate_identity().unwrap();
    let plain = "# note\nA=hunter2\nMULTI=a\\nb\nEMPTY=\nK_unencrypted=x\n";
    let sealed = encrypt_dotenv(plain, made.recipient(), "2026-01-01T00:00:00Z").unwrap();
    assert!(!sealed.contains("hunter2"));
    let key = made.secret().parse().unwrap();
    assert_eq!(open(&sealed, Format::Dotenv, &[&key]).unwrap(), plain);
}

#[test]
fn a_recipient_that_is_no_public_key_is_refused() {
    let refused = encrypt_dotenv("A=1\n", "not-a-key", "2026-01-01T00:00:00Z");
    assert_eq!(refused, Err(Error::Recipient));
}

#[test]
fn binary_files_decrypt_to_the_exact_bytes_sops_prints() {
    let token = fixture!("token.enc.bin");
    assert_eq!(Format::detect("token", token), Format::Binary);
    assert_lines(token, Format::Binary, fixture!("token.enc.bin.plain"));
    assert_lines(
        fixture!("private-key.enc.bin"),
        Format::Binary,
        fixture!("private-key.enc.bin.plain"),
    );
}

#[test]
fn a_binary_file_that_is_not_text_or_was_changed_is_refused() {
    let raw = fixture!("raw-bytes.enc.bin");
    assert_eq!(open(raw, Format::Binary, &[&first()]), Err(Error::NotText));
    let token = fixture!("token.enc.bin");
    for marker in [
        "\"data\": \"ENC[AES256_GCM,data:",
        "\"mac\": \"ENC[AES256_GCM,data:",
    ] {
        let changed = tampered(token, marker);
        let refused = open(&changed, Format::Binary, &[&first()]);
        assert_eq!(refused, Err(Error::MacMismatch), "{marker}");
    }
}

#[test]
fn an_encrypted_binary_file_decrypts_to_what_was_encrypted() {
    let made = generate_identity().unwrap();
    let key = made.secret().parse().unwrap();
    for plain in ["hunter2\n", "two\nlines, no end", ""] {
        let sealed = encrypt_binary(plain, made.recipient(), "2026-01-01T00:00:00Z").unwrap();
        assert!(!sealed.contains("hunter2"));
        assert_eq!(Format::detect("secret", &sealed), Format::Binary);
        assert_eq!(open(&sealed, Format::Binary, &[&key]).unwrap(), plain);
    }
}
