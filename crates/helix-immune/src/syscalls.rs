//! System call numbering per ABI.

use serde::{Deserialize, Serialize};

use crate::syscall_table::{I386, X86_64};

/// Which numbering a trace uses. The model does not need it (it only sees numbers);
/// explanations do, to print names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Abi {
    X86_64,
    I386,
}

impl Abi {
    fn table(self) -> &'static [(u16, &'static str)] {
        match self {
            Abi::X86_64 => X86_64,
            Abi::I386 => I386,
        }
    }
}

/// Name of syscall `nr`, if the table knows it.
pub fn name(abi: Abi, nr: u16) -> Option<&'static str> {
    let t = abi.table();
    t.binary_search_by_key(&nr, |&(n, _)| n).ok().map(|i| t[i].1)
}

/// Number of syscall `name` (used by tests and the lab).
pub fn number(abi: Abi, name: &str) -> Option<u16> {
    abi.table().iter().find(|(_, n)| *n == name).map(|&(nr, _)| nr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_sorted_for_binary_search() {
        for abi in [Abi::X86_64, Abi::I386] {
            let t = abi.table();
            assert!(t.windows(2).all(|w| w[0].0 < w[1].0), "{abi:?} is not sorted");
        }
    }

    #[test]
    fn the_same_syscall_has_different_numbers_per_abi() {
        assert_eq!(name(Abi::X86_64, 59), Some("execve"));
        assert_eq!(name(Abi::I386, 11), Some("execve"));
        assert_eq!(number(Abi::X86_64, "connect"), Some(42));
        assert_eq!(name(Abi::I386, 340), Some("prlimit64"));
        assert_eq!(name(Abi::X86_64, 1022), None);
    }
}
