// U2 (docs/ampliacion.md): the host's test of how the accounts of the sealed system and of the
// data volume are joined (helix-kernel/src/accounts_text.rs, the same file the kernel uses):
//   rustc --edition 2024 --test kernel/accounts-test.rs -o target/accounts-test && target/accounts-test
extern crate alloc;

#[allow(dead_code)]
#[path = "helix-kernel/src/accounts_text.rs"]
mod accounts_text;
