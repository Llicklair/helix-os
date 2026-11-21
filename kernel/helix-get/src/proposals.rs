//! What the kernel says of the person's proposals (ampliacion.md, P1), as reading
//! /dev/helix/proposals gives them: for each, `proposal <n> <title> <state>`, `by`, `why`, its
//! `text` lines, `decided` once it is, and `end`.

/// How a proposal stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decided {
    Pending,
    Approved,
    Rejected,
    Failed(String),
}

/// The number of the proposal a block is of.
pub fn number(block: &str) -> Option<u32> {
    block.lines().next()?.strip_prefix("proposal ")?.split_whitespace().next()?.parse().ok()
}

/// How proposal `id` stands in a listing.
pub fn state(listing: &str, id: u32) -> Option<Decided> {
    let head = format!("proposal {id} ");
    let line = listing.lines().find(|l| l.starts_with(&head))?;
    if let Some((_, why)) = line.split_once(" failed: ") {
        return Some(Decided::Failed(why.to_string()));
    }
    Some(match line.rsplit(' ').next()? {
        "pending" => Decided::Pending,
        "approved" => Decided::Approved,
        "rejected" => Decided::Rejected,
        other => Decided::Failed(format!("a state helix-get does not know: {other}")),
    })
}

/// The lines `text ...` of proposal `id` in a listing.
pub fn text_of(listing: &str, id: u32) -> Vec<String> {
    let head = format!("proposal {id} ");
    let mut out = Vec::new();
    let mut inside = false;
    for line in listing.lines() {
        if line.starts_with(&head) {
            inside = true;
        } else if inside && line == "end" {
            break;
        } else if inside && let Some(t) = line.strip_prefix("text ") {
            out.push(t.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "proposal 1 network on approved\nby helix-launchctl 9\nwhy to try\ndecided 10 by the person at the console\nend\nproposal 2 package hello 2.10-3build1 pending\nby helix-get 12\nwhy helix-get instalar hello\ntext from http://x noble main\ntext file hello 26856 abcd /h/usr/bin/hello\nend\nproposal 3 install 1 failed: the disk is not there\nby x 1\nwhy y\nend\n";

    #[test]
    fn reading_the_listing() {
        assert_eq!(number(LISTING), Some(1));
        assert_eq!(state(LISTING, 1), Some(Decided::Approved));
        assert_eq!(state(LISTING, 2), Some(Decided::Pending));
        assert_eq!(state(LISTING, 3), Some(Decided::Failed("the disk is not there".into())));
        assert_eq!(state(LISTING, 4), None);
        assert_eq!(text_of(LISTING, 2), vec!["from http://x noble main", "file hello 26856 abcd /h/usr/bin/hello"]);
    }
}
