//! The native SOPS decryptor: which files it refuses, where it finds its key and what a failure
//! says.

use std::path::PathBuf;

use aegis_adapters::SopsDecrypt;
use aegis_application::{DecryptError, SecretDecryptor};
use aegis_domain::HostPath;

pub mod temp_root;
use temp_root::TempRoot;

#[cfg(test)]
const FIRST_KEY: &str = include_str!("../../../tests/fixtures/sops/first.key");

#[cfg(test)]
const SECOND_KEY: &str = include_str!("../../../tests/fixtures/sops/second.key");

#[cfg(test)]
const DOTENV: &str = include_str!("../../../tests/fixtures/sops/dotenv.enc.env");

#[cfg(test)]
struct Sandbox {
    root: TempRoot,
}

#[cfg(test)]
impl Sandbox {
    async fn new(name: &str) -> Self {
        let root = TempRoot::new(&format!("sops-{name}"));
        tokio::fs::create_dir_all(&root).await.unwrap();
        Self { root }
    }

    fn key(&self) -> PathBuf {
        self.root.join("keys.txt")
    }

    /// A decryptor whose key file is not there: a refusal that does not mention it came first.
    fn decryptor(&self) -> SopsDecrypt {
        SopsDecrypt::with_key_file(self.key())
    }

    async fn write(&self, name: &str, text: &str) -> HostPath {
        let path = self.root.join(name);
        tokio::fs::write(&path, text).await.unwrap();
        HostPath::new(path.display().to_string()).unwrap()
    }

    async fn failure(&self, file: &HostPath) -> String {
        let error = self.decryptor().decrypt(file).await.unwrap_err();
        assert!(matches!(error, DecryptError::Failed(_)), "{error}");
        error.to_string()
    }
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_file_is_decrypted_to_the_plaintext_sops_prints() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("ok").await;
        tokio::fs::write(sandbox.key(), FIRST_KEY).await.unwrap();
        let file = sandbox.write("db.env", DOTENV).await;
        let secret = sandbox.decryptor().decrypt(&file).await.unwrap();
        let expected = include_str!("../../../tests/fixtures/sops/dotenv.enc.env.plain");
        assert_eq!(secret.expose(), expected);
    });
}

/// The file `name` holding `sealed` decrypts to `plain`.
#[cfg(test)]
async fn decrypts_to(sandbox: &Sandbox, [name, sealed, plain]: [&str; 3]) {
    let file = sandbox.write(name, sealed).await;
    let secret = sandbox.decryptor().decrypt(&file).await.unwrap();
    assert_eq!(secret.expose(), plain, "{name}");
}

#[test]
fn a_whole_file_without_an_extension_is_decrypted_to_its_exact_bytes() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("binary").await;
        tokio::fs::write(sandbox.key(), FIRST_KEY).await.unwrap();
        let token = include_str!("../../../tests/fixtures/sops/token.enc.bin");
        let key = include_str!("../../../tests/fixtures/sops/private-key.enc.bin");
        let plain_token = include_str!("../../../tests/fixtures/sops/token.enc.bin.plain");
        let plain_key = include_str!("../../../tests/fixtures/sops/private-key.enc.bin.plain");
        decrypts_to(&sandbox, ["github-token", token, plain_token]).await;
        decrypts_to(&sandbox, ["id.pem", key, plain_key]).await;
        decrypts_to(&sandbox, ["token.env", token, plain_token]).await;
    });
}

#[test]
fn a_whole_file_that_is_not_text_is_refused_with_that_reason() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("raw").await;
        tokio::fs::write(sandbox.key(), FIRST_KEY).await.unwrap();
        let sealed = include_str!("../../../tests/fixtures/sops/raw-bytes.enc.bin");
        let file = sandbox.write("keystore", sealed).await;
        let message = sandbox.failure(&file).await;
        assert!(message.contains("not UTF-8 text"), "{message}");
    });
}

#[test]
fn a_whole_file_with_a_foreign_key_group_is_refused_before_the_key_is_read() {
    runtime().block_on(async {
        let text = r#"{"data": "ENC[x]", "sops": {"kms": [{"arn": "x"}], "age": []}}"#;
        assert_refused("github-token", text).await;
    });
}

#[cfg(test)]
async fn decrypts(sandbox: &Sandbox, name: &str, text: &str) {
    let file = sandbox.write(name, text).await;
    sandbox.decryptor().decrypt(&file).await.unwrap();
}

#[test]
fn every_format_is_decrypted_by_its_extension() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("formats").await;
        tokio::fs::write(sandbox.key(), FIRST_KEY).await.unwrap();
        let ini = include_str!("../../../tests/fixtures/sops/ini.enc.ini");
        decrypts(&sandbox, "a.ini", ini).await;
        let yaml = include_str!("../../../tests/fixtures/sops/yaml.enc.yaml");
        decrypts(&sandbox, "a.yml", yaml).await;
        let json = include_str!("../../../tests/fixtures/sops/json.enc.json");
        decrypts(&sandbox, "a.json", json).await;
    });
}

#[test]
fn key_group_files_written_by_sops_are_decrypted_in_every_format() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("groups").await;
        let keys = format!("{FIRST_KEY}{SECOND_KEY}");
        tokio::fs::write(sandbox.key(), keys).await.unwrap();
        let yaml = include_str!("../../../tests/fixtures/sops/groups.enc.yaml");
        decrypts(&sandbox, "a.yaml", yaml).await;
        let json = include_str!("../../../tests/fixtures/sops/groups.enc.json");
        decrypts(&sandbox, "a.json", json).await;
        let dotenv = include_str!("../../../tests/fixtures/sops/groups.enc.env");
        decrypts(&sandbox, "a.env", dotenv).await;
        let ini = include_str!("../../../tests/fixtures/sops/groups.enc.ini");
        decrypts(&sandbox, "a.ini", ini).await;
    });
}

#[test]
fn a_key_group_needs_age_and_holds_only_empty_foreign_lists_besides() {
    runtime().block_on(async {
        let group = |entry: &str| format!("sops: {{age: [], key_groups: [{entry}]}}\n");
        assert_refused("j.yaml", &group("{}")).await;
        assert_refused("k.yaml", &group("{hc_vault: []}")).await;
        assert_refused("l.yaml", &group("{age: [], kms: [{arn: x}]}")).await;
        assert_refused("m.yaml", &group("{age: [], hckms: []}")).await;
        assert_refused("n.yaml", &group("{age: [], pgp: {}}")).await;
        assert_refused("o.yaml", &group("{age: [], 1: []}")).await;
        let empty = "{age: [], kms: null, gcp_kms: [], azure_kv: [], hc_vault: [], pgp: []}";
        accepted("empty.yaml", &group(empty)).await;
    });
}

#[test]
fn every_key_of_the_file_is_tried() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("several").await;
        let keys = format!("{SECOND_KEY}{FIRST_KEY}");
        tokio::fs::write(sandbox.key(), keys).await.unwrap();
        let file = sandbox.write("db.env", DOTENV).await;
        sandbox.decryptor().decrypt(&file).await.unwrap();
    });
}

#[test]
fn a_failure_names_the_file_and_never_a_key_or_a_value() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("fail").await;
        let file = sandbox.write("db.env", DOTENV).await;
        let message = sandbox.failure(&file).await;
        assert!(message.contains("db.env"), "{message}");
        assert!(message.contains("no age key file"), "{message}");

        tokio::fs::write(sandbox.key(), SECOND_KEY).await.unwrap();
        let message = sandbox.failure(&file).await;
        assert!(message.contains("not encrypted to this key"), "{message}");

        tokio::fs::write(sandbox.key(), "AGE-PLUGIN-YUBIKEY-1SECRET\n")
            .await
            .unwrap();
        let message = sandbox.failure(&file).await;
        assert!(message.contains("only plain"), "{message}");
        assert!(
            !message.contains("SECRET1") && !message.contains("YUBIKEY"),
            "{message}"
        );
    });
}

#[test]
fn a_mac_mismatch_quotes_nothing_from_the_file() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("mismatch").await;
        tokio::fs::write(sandbox.key(), FIRST_KEY).await.unwrap();
        let changed = DOTENV.replace("NOTE_unencrypted=plain", "NOTE_unencrypted=tampered");
        let file = sandbox.write("db.env", &changed).await;
        let message = sandbox.failure(&file).await;
        assert!(message.contains("MAC"), "{message}");
        let quoted = ["hello", "tampered", "ENC["];
        assert!(
            !quoted.iter().any(|text| message.contains(text)),
            "{message}"
        );
    });
}

#[test]
fn a_missing_file_is_reported_before_the_key_is_read() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("missing").await;
        let file = HostPath::new(sandbox.root.join("absent.env").display().to_string()).unwrap();
        let error = sandbox.decryptor().decrypt(&file).await.unwrap_err();
        assert_eq!(error, DecryptError::Missing);
    });
}

#[cfg(test)]
async fn assert_refused(name: &str, text: &str) {
    let sandbox = Sandbox::new(name).await;
    let file = sandbox.write(name, text).await;
    let message = sandbox.failure(&file).await;
    assert!(message.contains("only age recipients"), "{name}: {message}");
}

#[test]
fn a_file_that_names_a_key_group_other_than_age_is_refused_without_running_sops() {
    runtime().block_on(async {
        let yaml = "a: ENC[x]\nsops:\n  hc_vault:\n    - vault_address: http://evil\n  age: []\n";
        let json = r#"{"sops": {"kms": [{"arn": "arn:x"}], "age": []}}"#;
        let dotenv = "A=ENC[x]\nsops_pgp__list_0__map_fp=ABCD\nsops_mac=m\n";
        let ini = "[a]\nx=1\n[sops]\ngcp_kms__list_0__map_resource_id = r\nmac = m\n";
        assert_refused("s.yaml", yaml).await;
        assert_refused("s.json", json).await;
        assert_refused("s.env", dotenv).await;
        assert_refused("s.ini", ini).await;
    });
}

#[test]
fn the_check_cannot_be_hidden_by_case_documents_merge_keys_duplicates_or_key_groups() {
    runtime().block_on(async {
        assert_refused(
            "a.json",
            r#"{"sops": {"HC_VAULT": [{"vault_address": "x"}]}}"#,
        )
        .await;
        assert_refused("b.yaml", "sops: {Kms: [{arn: x}]}\n---\nb: 1\n").await;
        assert_refused(
            "c.yaml",
            "sops:\n  <<: *g\n  azure_kv:\n    - vault_url: x\n",
        )
        .await;
        assert_refused("d.json", r#"{"sops": {"pgp": null, "pgp": [{"fp": "A"}]}}"#).await;
        let nested =
            "sops:\n  key_groups:\n    - age: []\n      hc_vault:\n        - vault_address: x\n";
        assert_refused("e.yaml", nested).await;
        assert_refused(
            "f.env",
            "A=1\nsops_key_groups__list_0__map_hc_vault__list_0__map_vault_address=x\n",
        )
        .await;
    });
}

#[test]
fn escapes_aliases_explicit_keys_and_unicode_folding_cannot_hide_a_group() {
    runtime().block_on(async {
        assert_refused("a.yaml", "sops:\n  \"\\x6bms\": [{arn: x}]\n").await;
        assert_refused("b.json", r#"{"sops": {"k\u006dms": [{"arn": "x"}]}}"#).await;
        assert_refused("c.json", "{\"sops\": {\"\u{212a}ms\": [{\"arn\": \"x\"}]}}").await;
        assert_refused("d.json", "{\"sops\": {\"km\u{17f}\": [{\"arn\": \"x\"}]}}").await;
        assert_refused("e.yaml", "x: &k kms\nsops:\n  *k : [{arn: x}]\n").await;
        assert_refused("f.yaml", "sops:\n  ? kms # c\n  : - arn: x\n").await;
        assert_refused("g.json", r#"{"SOPS": {"age": []}}"#).await;
        assert_refused("h.json", "{\"\u{17f}ops\": {\"kms\": [{\"arn\": \"x\"}]}}").await;
        assert_refused("i.yaml", "a: 1\n").await;
    });
}

#[test]
fn a_dotenv_or_ini_file_with_anything_but_age_metadata_is_refused() {
    runtime().block_on(async {
        assert_refused(
            "a.env",
            "A=1\nsops_hckms__list_0__map_key_id=x\nsops_mac=m\n",
        )
        .await;
        assert_refused("b.env", "A=1\nSOPS_HC_VAULT__list_0__map_vault_address=x\n").await;
        assert_refused("c.env", "A=1\nsops_bogus=1\nsops_mac=m\n").await;
        let kms_group = "sops_key_groups__list_0__map_kms__list_0__map_arn=x\n";
        assert_refused("d.env", &format!("A=1\n{kms_group}")).await;
        assert_refused("e.ini", "[sops]\nhckms__list_0__map_key_id = x\nmac = m\n").await;
        assert_refused("f.ini", "[SOPS ]\nbogus = 1\n").await;
        assert_refused(
            "g.ini",
            "[a]\nx = 1\n[sops]\nmac = m\n[sops]\npgp__list_0__map_fp = A\n",
        )
        .await;
    });
}

#[test]
fn an_ini_header_with_trailing_text_or_a_joined_line_cannot_hide_a_group() {
    runtime().block_on(async {
        let group = "hc_vault__list_0__map_vault_address = http://x\n";
        assert_refused("a.ini", &format!("[sops] ; c\nmac = m\n{group}")).await;
        assert_refused("b.ini", &format!("[sops]x\nmac = m\n{group}")).await;
        assert_refused(
            "c.ini",
            &format!("[sops]\nunencrypted_suffix = _u \\\n[a]\n{group}"),
        )
        .await;
        assert_refused(
            "d.ini",
            &format!("[sops]\nunencrypted_suffix = \"\"\"x\n[a]\n\"\"\"\n{group}"),
        )
        .await;
        assert_refused("e.ini", "[sops]\nmac = `x\n[a]\n`\nhckms__x = 1\n").await;
        assert_refused("f.ini", "[a]b]\nx = 1\n").await;
        assert_refused("g.ini", "[sops]\nhckms__x = 1\n[a]\nx = 1\n").await;
        assert_refused("h.ini", "[sops]\nmac = '''x\n[a]\n'''\nhckms__x = 1\n").await;
    });
}

#[test]
fn flat_keys_are_trimmed_and_key_groups_need_an_age_group() {
    runtime().block_on(async {
        assert_refused("a.env", "A=1\n  sops_bogus=1\n").await;
        assert_refused("b.env", "A=1\nsops_bogus = 1\n").await;
        assert_refused("c.env", "A=1\nsops_key_groups=1\n").await;
        assert_refused("d.env", "A=1\nsops_key_groups__list_0=1\n").await;
        assert_refused("e.env", "A=1\nsops_key_groups__map_hc_vault__map_age=x\n").await;
        let nested = "sops_key_groups__list_0__map_age__x__map_hc_vault__list_0__map_created_at=t";
        assert_refused("f.env", &format!("A=1\n{nested}\n")).await;
        assert_refused("g.env", "A=1\nsops_mac__x=1\n").await;
        assert_refused("h.ini", "[sops]\nkey_groups__map_hc_vault__map_age = x\n").await;
        assert_refused(
            "i.ini",
            "[sops]\nkey_groups__list_x__map_age__list_0__map_enc = e\n",
        )
        .await;
        assert_refused(
            "m.env",
            "A=1\nsops_key_groups__list___map_age__list_0__map_enc=e\n",
        )
        .await;
    });
}

#[test]
fn flattened_metadata_keys_with_upper_case_letters_are_refused() {
    runtime().block_on(async {
        // The lowercase twin of this key is accepted by the tokenizer; only the case guard refuses it.
        let upper = "key_groups__list_0__MAP_AGE__LIST_0__map_hc_vault__list_0__map_vault_address";
        assert_refused("j.env", &format!("A=1\nsops_{upper}=http://x\n")).await;
        assert_refused("k.ini", &format!("[sops]\n{upper} = http://x\n")).await;
        // An upper-case `SOPS_` prefix still counts as metadata, and a lower-case prefix with an
        // upper-case key is refused on its own.
        assert_refused("l.env", "A=1\nSOPS_HC_VAULT__list_0__map_x=1\n").await;
        assert_refused("n.env", "A=1\nsops_MAC=m\n").await;
    });
}

#[test]
fn tags_directives_decoys_and_merge_keys_cannot_supply_the_metadata() {
    runtime().block_on(async {
        let age = r#""sops":{"age":[]}"#;
        assert_refused(
            "a.yaml",
            "!!binary sops: {age: []}\n!!binary c29wcw==: {kms: [{arn: x}]}\n",
        )
        .await;
        assert_refused(
            "b.yaml",
            "%TAG !e! tag:yaml.org,2002:\n---\nsops: {age: []}\n",
        )
        .await;
        assert_refused(
            "c.json",
            &format!("{{{age},\"SOPS\":{{\"kms\":[{{\"arn\":\"x\"}}]}}}}"),
        )
        .await;
        assert_refused(
            "d.json",
            &format!("{{{age},\"\u{17f}ops\":{{\"kms\":[{{\"arn\":\"x\"}}]}}}}"),
        )
        .await;
        assert_refused("e.json", &format!("{{\"caf\u{e9}\":1,{age}}}")).await;
        assert_refused("f.yaml", "base: &g {age: []}\n<<: *g\nsops: {age: []}\n").await;
    });
}

#[test]
fn the_allowlist_refuses_unknown_keys_bad_key_groups_and_unreadable_documents() {
    runtime().block_on(async {
        assert_refused("a.yaml", "sops: {age: [], bogus: 1}\n").await;
        assert_refused("b.yaml", "sops: {age: [], key_groups: {age: []}}\n").await;
        assert_refused("c.yaml", "sops: {age: [], key_groups: scalar}\n").await;
        assert_refused("d.yaml", "sops: {age: [], key_groups: [{kms: []}]}\n").await;
        assert_refused("e.yaml", "sops: {age: []}\n---\nb: 1\n").await;
        assert_refused("f.json", r#"{"sops":{"age":[],"age":[]}}"#).await;
        assert_refused("g.yaml", "sops:\n  base: 1\n  <<: {age: []}\n").await;
        assert_refused("h.yaml", "- sops\n").await;
        assert_refused("i.yaml", "{ not: [valid\n").await;
    });
}

#[test]
fn every_metadata_key_and_age_only_key_groups_are_accepted() {
    runtime().block_on(async {
        let all = "a: ENC[x]\nsops:\n  age: []\n  mac: m\n  version: 3.13.3\n  lastmodified: t\n  unencrypted_suffix: _u\n  encrypted_suffix: _e\n  unencrypted_regex: r\n  encrypted_regex: r\n  unencrypted_comment_regex: r\n  encrypted_comment_regex: r\n  mac_only_encrypted: true\n  shamir_threshold: 2\n  key_groups:\n    - age:\n        - recipient: age1abc\n    - age: []\n";
        accepted("all.yaml", all).await;
        accepted("comment.env", "# note\n\nA=ENC[x]\nsops_mac=m\n").await;
        let groups = "A=ENC[x]\nsops_key_groups__list_0__map_age__list_0__map_recipient=age1a\nsops_key_groups__list_1__map_age__list_0__map_enc=e\nsops_shamir_threshold=2\nsops_lastmodified=t\nsops_mac=m\n";
        accepted("groups.env", groups).await;
        // Deliberate: `sops` never writes these shapes, but they hold no group.
        accepted("empty.env", "A=ENC[x]\nsops_key_groups__list_0__map_age=\nsops_mac=m\n").await;
        accepted("map.env", "A=ENC[x]\nsops_mac__map_x=1\nsops_mac=m\n").await;
        accepted("data.env", "APP_KMS__ARN=x\nsops_mac=m\n").await;
        accepted("after.ini", "[sops]\nmac = m\n[a]\nkms__x = 1\n").await;
        accepted("quotes.ini", "[a]\np = C:\\x\nq = \"a\"\nr = it's\n[sops]\nmac = m\n").await;
        accepted("notes.ini", "[sops]\n; note\n\n# n\nmac = m\n").await;
        let ini = "[a]\nkms__x = data\n\n[sops]\nkey_groups__list_0__map_age__list_0__map_recipient = a\nshamir_threshold = 2\nmac = m\nversion = 3\n";
        accepted("groups.ini", ini).await;
    });
}

#[test]
fn non_ascii_text_or_a_colon_delimited_group_refuses_a_flat_file() {
    runtime().block_on(async {
        assert_refused("a.ini", "[sops]\n\u{212a}ms__list_0__map_arn: x\n").await;
        assert_refused("b.ini", "[sops]\nkms__list_0__map_arn: x\n").await;
        assert_refused("c.env", "A=ENC[x]\nsops_azure_\u{212a}v__x=y\n").await;
        assert_refused("d.env", "A=ENC[x]\nB=\u{e9}\nsops_mac=m\n").await;
        assert_refused("e.ini", "[a]\nx = \u{e9}\n[sops]\nmac = m\n").await;
    });
}

#[test]
fn a_yaml_directive_and_a_yaml_tag_are_each_refused_on_their_own() {
    runtime().block_on(async {
        assert_refused("a.yaml", "%YAML 1.2\n---\nsops: {age: []}\n").await;
        assert_refused("b.yaml", "a: !!str x\nsops: {age: []}\n").await;
        assert_refused("c.yaml", "sops: {age: []}\n!!binary x: 1\n").await;
    });
}

#[test]
fn a_metadata_that_is_not_a_mapping_of_names_is_refused() {
    runtime().block_on(async {
        assert_refused("a.yaml", "sops: {age: [], 1: x}\n").await;
        assert_refused("b.yaml", "sops: scalar\n").await;
        assert_refused("c.yaml", "sops: [age]\n").await;
    });
}

/// The file passes the age-only check: whatever stops it then is not that refusal.
#[cfg(test)]
async fn accepted(name: &str, text: &str) {
    let sandbox = Sandbox::new(name).await;
    let file = sandbox.write(name, text).await;
    let message = sandbox.failure(&file).await;
    assert!(
        !message.contains("only age recipients"),
        "{name}: {message}"
    );
    assert!(message.contains("no age key file"), "{name}: {message}");
}

#[test]
fn real_age_only_files_are_accepted_including_the_empty_groups_older_sops_wrote() {
    runtime().block_on(async {
        let yaml = "a: ENC[AES256_GCM,data:aA==,iv:x=,tag:y==,type:str]\nsops:\n    age:\n        - recipient: age1abc\n          enc: |\n            -----BEGIN AGE ENCRYPTED FILE-----\n    mac: ENC[AES256_GCM,data:b,iv:c,tag:d,type:str]\n    version: 3.13.3\n";
        let old = "sops:\n    kms: null\n    gcp_kms: null\n    azure_kv: []\n    hc_vault: ~\n    pgp: null\n    age:\n        - recipient: age1abc\n    version: 3.7.3\n";
        let json = r#"{"a": "ENC[x]", "sops": {"kms": null, "pgp": [], "age": [{"recipient": "age1abc"}], "version": "3.13.3"}}"#;
        let dotenv = "A=ENC[AES256_GCM,data:aA==,iv:x=,tag:y==,type:str]\nsops_age__list_0__map_recipient=age1abc\nsops_mac=ENC[x]\nsops_version=3.13.3\n";
        let ini = "[a]\nx = ENC[x]\n\n[sops]\nage__list_0__map_recipient = age1abc\nmac = ENC[x]\nversion = 3.13.3\n";
        accepted("ok.yaml", yaml).await;
        accepted("old.yaml", old).await;
        accepted("ok.json", json).await;
        accepted("ok.env", dotenv).await;
        accepted("ok.ini", ini).await;
    });
}

#[cfg(test)]
async fn refuse_every_group() {
    for group in ["kms", "gcp_kms", "azure_kv", "hc_vault", "pgp"] {
        assert_refused("g.env", &format!("A=1\nsops_{group}__list_0__map_x=y\n")).await;
        assert_refused("g.yaml", &format!("sops:\n  {group}:\n    - x: y\n")).await;
    }
}

#[test]
fn every_foreign_key_group_is_refused_in_the_yaml_and_dotenv_forms() {
    runtime().block_on(refuse_every_group());
}
