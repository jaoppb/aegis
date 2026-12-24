#!/usr/bin/env bash
# Rebuilds the fixtures of this directory with the sops and age-keygen of the devShell.
set -euo pipefail
cd "$(dirname "$0")"

rm -f ./*.key ./*.enc.* ./*.plain
age-keygen -pq=false -o first.key 2>/dev/null
age-keygen -pq=false -o second.key 2>/dev/null
first="$(age-keygen -y first.key)"
second="$(age-keygen -y second.key)"

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

cat >"${work}/a.env" <<'DOTENV'
# a comment
A=hello
MULTI=one\ntwo
QUOTED="kept as is" # not a comment
EMPTY=
NOTE_unencrypted=plain\nvalue
DOTENV

cat >"${work}/a.ini" <<'INI'
; top comment
top = 1

; section comment
[database]
# key comment
host = db.internal
password = with spaces inside
a_longer_key = 2
note_unencrypted = plain
INI

cat >"${work}/a.yaml" <<'YAML'
# top comment
string: hello
integer: 42
negative: -7
float: 3.50
large_float: 1.0e+21
small_float: 0.000001
negative_zero: -0.0
yes_flag: true
no_flag: false
nothing: null
empty: ""
moment: 2024-01-02T03:04:05Z
list:
  - a
  - name: one
    value: 2 # trailing
nested:
  inner:
    multi: |
      line one
      line two
    unicode: café
kept_unencrypted: 7
text_unencrypted: plain
flags_unencrypted:
  - true
  - 1.5
empty_map: {}
empty_list: []
YAML

cat >"${work}/a.json" <<'JSON'
{"b": "two", "a": 1, "big": 1234567890123, "ratio": 0.5, "flag": true, "none": null,
 "text": "a<b>&c \"quoted\"", "list": [1, ["x", {"z": false}]], "kept_unencrypted": "plain"}
JSON

encrypt() { sops encrypt --age "${first}" "${work}/$1" >"$2"; }

# Whole files, which sops stores in its `binary` format: a token, a fake private key and bytes
# that are not text.
printf 'not-a-real-token\n' >"${work}/token"
cat >"${work}/private-key" <<'KEY'
-----BEGIN TEST PRIVATE KEY-----
bm90IGEgcmVhbCBrZXksIGp1c3QgbGluZXMgb2YgdGV4dA==
dGhlIHRyYWlsaW5nIG5ld2xpbmUgaXMga2VwdA==
-----END TEST PRIVATE KEY-----
KEY
printf '\377\376\000' >"${work}/raw-bytes"
for name in token private-key raw-bytes; do
    sops encrypt --input-type binary --output-type binary --age "${first}" "${work}/${name}" \
        >"${name}.enc.bin"
done

encrypt a.env dotenv.enc.env
encrypt a.ini ini.enc.ini
encrypt a.yaml yaml.enc.yaml
encrypt a.json json.enc.json
sops encrypt --age "${first},${second}" "${work}/a.env" >two-recipients.enc.env
cat >"${work}/mac-only.yaml" <<RULES
creation_rules:
  - mac_only_encrypted: true
    age: "${first}"
RULES
sops --config "${work}/mac-only.yaml" encrypt "${work}/a.yaml" >mac-only.enc.yaml

# The empty key groups older sops wrote.
sed -e 's/^sops:$/sops:\n    kms: null\n    pgp: []/' yaml.enc.yaml >older.enc.yaml

# Two key groups of which both are needed.
cat >"${work}/.sops.yaml" <<RULES
creation_rules:
  - shamir_threshold: 2
    key_groups:
      - age: ["${first}"]
      - age: ["${second}"]
RULES
for name in a.env a.yaml a.ini a.json; do
    sops --config "${work}/.sops.yaml" encrypt "${work}/${name}" >"groups.enc.${name#a.}"
done

export SOPS_AGE_KEY_FILE="${work}/both.key"
cat first.key second.key >"${SOPS_AGE_KEY_FILE}"
for file in *.enc.*; do
    sops decrypt "${file}" >"${file}.plain"
done
