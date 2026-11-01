//! Explain: every action comes with a human-readable explanation (whitepaper,
//! "Ciclo de respuesta", step 4).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::response::{Escalation, Level, Reason};
use crate::syscalls::{Abi, name};

/// What each level does to the process, in words.
pub fn measure(level: Level) -> &'static str {
    match level {
        Level::Normal => "none",
        Level::Log => "written to the audit log",
        Level::Watch => "watched, its trace kept as evidence",
        Level::Limit => "CPU limited",
        Level::Isolate => "frozen in quarantine, evidence preserved",
    }
}

/// Syscall names of a stretch (`#nr` when the table does not know one).
pub fn stretch(abi: Abi, syscalls: &[u16]) -> String {
    let names: Vec<String> =
        syscalls.iter().map(|&nr| name(abi, nr).map(String::from).unwrap_or_else(|| format!("#{nr}"))).collect();
    names.join(" → ")
}

/// One-paragraph explanation of an escalation.
pub fn explain(e: &Escalation, abi: Abi) -> String {
    let why = match &e.reason {
        Reason::Behavior { score, threshold, evidence, recent, own_model } => {
            let model = if *own_model {
                format!("its own `{}` profile", e.program)
            } else {
                String::from("the general profile (not enough experience with this program)")
            };
            format!(
                "strays from self: {score:.1} bits of surprise per syscall over its recent syscalls \
                 (threshold {threshold:.1}, judged by {model}), sustained for {evidence} syscalls. \
                 Last thing it did: {}",
                stretch(abi, recent)
            )
        }
        Reason::NovelLineage { parent, child } => format!("`{parent}` had never launched `{child}` on this machine"),
        Reason::UnknownProgram => String::from("a program with no previous experience on this machine"),
        Reason::Recognized { signature, matches } => {
            format!("repeats {matches} sequences of an already confirmed threat (\"{signature}\")")
        }
        Reason::Inherited { parent } => format!("inherits its parent's measure (pid {parent})"),
        Reason::Policy { rule, blocked: true } => {
            format!("tried to break the policy rule \"{rule}\"; the kernel blocked the call")
        }
        Reason::Policy { rule, blocked: false } => format!("broke the policy rule \"{rule}\""),
    };
    format!("pid {} (`{}`) {} → {}: {why}. Measure: {}.", e.pid, e.program, e.from.name(), e.to.name(), measure(e.to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn a_behavior_explanation_names_the_syscalls() {
        let e = Escalation::new(
            42,
            "sh".into(),
            Level::Watch,
            Level::Isolate,
            Reason::Behavior {
                score: 7.94,
                threshold: 5.1,
                evidence: 31,
                recent: vec![41, 42, 33, 59],
                own_model: false,
            },
            120,
        )
        .unwrap();
        let text = explain(&e, Abi::X86_64);
        assert!(text.contains("socket → connect → dup2 → execve"), "{text}");
        assert!(text.contains("7.9 bits"), "{text}");
        assert!(text.contains("watch → isolate"), "{text}");
        assert!(text.contains("general profile"), "{text}");
    }

    #[test]
    fn unknown_numbers_are_printed_raw() {
        assert_eq!(stretch(Abi::X86_64, &[0, 1021]), "read → #1021");
    }
}
