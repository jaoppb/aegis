# SOPS fixtures

Files written by real `sops` 3.13.3 for `crates/sops`, each beside the plaintext `sops decrypt`
prints for it (`*.plain`). The `*.enc.bin` files are in the `binary` format: one whole file as one
value.

`first.key` and `second.key` are **test-only** age keys made for these fixtures. They protect
nothing: never use them anywhere else.

`generate.sh` rebuilds every file, with new keys and ciphertext; run it from the devShell.
