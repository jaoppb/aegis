//! The SOPS format check: it recognises metadata and never decrypts.

use aegis_adapters::SopsCheck;
use aegis_application::EncryptionCheck;
use aegis_domain::RepoPath;

fn encrypted(file: &str, text: &str) -> bool {
    RepoPath::new(file).is_ok_and(|path| SopsCheck.is_encrypted(&path, text))
}

#[test]
fn dotenv_needs_the_mac_and_the_version() {
    let sealed = "A=ENC[x]\nsops_mac=ENC[y]\nsops_version=3.9.0\n";
    assert!(encrypted(".env", sealed));
    assert!(encrypted("db.env", sealed));
    assert!(!encrypted(".env", "TOKEN=hunter2\n"));
    assert!(!encrypted(".env", "sops_mac=ENC[y]\n"));
}

#[test]
fn yaml_and_json_need_a_sops_mapping() {
    let yaml = "a: ENC[x]\nsops:\n  mac: m\n  version: 3.9.0\n";
    let json = r#"{"a": "ENC[x]", "sops": {"mac": "m", "version": "3.9.0"}}"#;
    assert!(encrypted("s.yaml", yaml));
    assert!(encrypted("s.yml", yaml));
    assert!(encrypted("s.json", json));
    assert!(!encrypted("s.yaml", "a: plain\n"));
    assert!(!encrypted("s.yaml", "sops: plain\n"));
    assert!(!encrypted("s.json", "not json {"));
}

#[test]
fn ini_needs_a_sops_section() {
    assert!(encrypted(
        "s.ini",
        "[a]\nk=ENC[x]\n[sops]\nmac = m\nversion = 3\n"
    ));
    assert!(!encrypted("s.ini", "[a]\nk=v\n"));
}

#[test]
fn a_file_without_an_extension_may_be_dotenv_or_structured() {
    assert!(encrypted("secret", "sops_mac=m\nsops_version=3\n"));
    assert!(encrypted("secret", "sops:\n  mac: m\n  version: 3\n"));
    assert!(!encrypted("secret", "hunter2\n"));
}

#[test]
fn partial_metadata_is_not_enough() {
    assert!(!encrypted("s.yaml", "sops:\n  mac: m\n"));
    assert!(!encrypted("s.yaml", "sops:\n  version: 3\n"));
    assert!(!encrypted("s.json", r#"{"sops": {"mac": "m"}}"#));
    assert!(!encrypted(".env", "sops_version=3\n"));
    assert!(!encrypted("s.ini", "[sops]\nversion = 3\n"));
    assert!(!encrypted("s.ini", "[sops]\nmachine = m\nversion = 3\n"));
}

const DOTENV_TAIL: &str = "sops_mac=ENC[m]\nsops_version=3.9.0\n";

#[test]
fn a_plaintext_dotenv_value_in_a_sealed_file_is_not_encrypted() {
    assert!(encrypted(".env", &format!("A=ENC[x]\n{DOTENV_TAIL}")));
    assert!(!encrypted(
        ".env",
        &format!("A=ENC[x]\nB=hunter2\n{DOTENV_TAIL}")
    ));
    assert!(!encrypted(
        ".env",
        &format!("A=ENC[x]\nnot a pair\n{DOTENV_TAIL}")
    ));
}

#[test]
fn dotenv_comments_and_blank_lines_may_stay_plain() {
    let text = format!("# a note\n\nA=ENC[x]\n{DOTENV_TAIL}");
    assert!(encrypted(".env", &text));
}

#[test]
fn a_dotenv_suffix_exempts_the_keys_it_ends() {
    let tail = format!("sops_unencrypted_suffix=_plain\n{DOTENV_TAIL}");
    assert!(encrypted(
        ".env",
        &format!("A=ENC[x]\nB_plain=open\n{tail}")
    ));
    assert!(!encrypted(".env", &format!("A=ENC[x]\nB=open\n{tail}")));
}

#[test]
fn a_dotenv_regex_exempts_the_keys_it_matches() {
    let tail = format!("sops_unencrypted_regex=^PUBLIC_\n{DOTENV_TAIL}");
    assert!(encrypted(
        ".env",
        &format!("PUBLIC_URL=open\nA=ENC[x]\n{tail}")
    ));
    assert!(!encrypted(".env", &format!("URL=open\nA=ENC[x]\n{tail}")));
}

#[test]
fn an_encrypted_suffix_limits_the_check_to_the_keys_it_ends() {
    let tail = format!("sops_encrypted_suffix=_secret\n{DOTENV_TAIL}");
    assert!(encrypted(
        ".env",
        &format!("A_secret=ENC[x]\nB=open\n{tail}")
    ));
    assert!(!encrypted(".env", &format!("A_secret=open\n{tail}")));
}

#[test]
fn an_invalid_regex_in_the_metadata_fails_closed() {
    let tail = format!("sops_unencrypted_regex=(\n{DOTENV_TAIL}");
    assert!(!encrypted(".env", &format!("A=ENC[x]\n{tail}")));
}

#[test]
fn a_plaintext_yaml_leaf_in_a_sealed_file_is_not_encrypted() {
    let sops = "sops:\n  mac: m\n  version: 3\n";
    assert!(!encrypted(
        "s.yaml",
        &format!("a: ENC[x]\nb: plain\n{sops}")
    ));
    assert!(!encrypted(
        "s.yaml",
        &format!("a:\n  - ENC[x]\n  - 7\n{sops}")
    ));
    assert!(!encrypted(
        "s.yaml",
        &format!("a:\n  b:\n    c: true\n{sops}")
    ));
    assert!(encrypted(
        "s.yaml",
        &format!("a:\n  b:\n    - ENC[x]\n    - ENC[y]\n{sops}")
    ));
    assert!(encrypted(
        "s.yaml",
        &format!("a: ENC[x]\nempty: ''\nnone: {{}}\n{sops}")
    ));
}

#[test]
fn yaml_exemptions_come_from_the_sops_mapping() {
    let suffix = "sops:\n  mac: m\n  version: 3\n  unencrypted_suffix: _plain\n";
    assert!(encrypted(
        "s.yaml",
        &format!("a_plain: open\nb: ENC[x]\n{suffix}")
    ));
    assert!(encrypted(
        "s.yaml",
        &format!("a_plain:\n  deep: open\n{suffix}")
    ));
    assert!(!encrypted("s.yaml", &format!("a: open\n{suffix}")));
    let regex = "sops:\n  mac: m\n  version: 3\n  unencrypted_regex: '^pub'\n";
    assert!(encrypted("s.yaml", &format!("public: open\n{regex}")));
    assert!(!encrypted("s.yaml", &format!("private: open\n{regex}")));
    let only = "sops:\n  mac: m\n  version: 3\n  encrypted_regex: '^sec'\n";
    assert!(encrypted(
        "s.yaml",
        &format!("secret: ENC[x]\nother: open\n{only}")
    ));
    assert!(!encrypted("s.yaml", &format!("secret: open\n{only}")));
}

#[test]
fn a_plaintext_json_leaf_in_a_sealed_file_is_not_encrypted() {
    let sealed = r#"{"a": "ENC[x]", "sops": {"mac": "m", "version": "3"}}"#;
    let plain = r#"{"a": "ENC[x]", "b": "open", "sops": {"mac": "m", "version": "3"}}"#;
    assert!(encrypted("s.json", sealed));
    assert!(!encrypted("s.json", plain));
}

#[test]
fn a_plaintext_ini_value_in_a_sealed_file_is_not_encrypted() {
    let sops = "[sops]\nmac = m\nversion = 3\n";
    assert!(encrypted(
        "s.ini",
        &format!("; note\n[a]\nk = ENC[x]\n{sops}")
    ));
    assert!(!encrypted(
        "s.ini",
        &format!("[a]\nk = ENC[x]\nj = open\n{sops}")
    ));
    let exempt = "[sops]\nmac = m\nversion = 3\nunencrypted_suffix = _plain\n";
    assert!(encrypted(
        "s.ini",
        &format!("[a]\nj_plain = open\n{exempt}")
    ));
}
