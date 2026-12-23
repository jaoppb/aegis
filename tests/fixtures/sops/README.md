# SOPS fixtures

Files written by real `sops` 3.13.3 for `crates/sops`, each beside the plaintext `sops decrypt`
prints for it (`*.plain`).

`first.key` and `second.key` are **test-only** age keys made for these fixtures. They protect
nothing: never use them anywhere else.

`generate.sh` rebuilds every file, with new keys and ciphertext; run it from the devShell.
