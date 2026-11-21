//! Where packages come from: apt's one-line sources (sources.list(5)),
//! `deb [signed-by=KEYRING] URL SUITE COMPONENT...`, each with the keyring its `InRelease` has to be
//! signed with. A source with no `signed-by` is refused: nothing unsigned is installed.

use crate::Fail;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The archive's URL, without a `/` at its end.
    pub url: String,
    pub suite: String,
    pub components: Vec<String>,
    pub keyring: String,
    /// Where the line was (a file and its line number), to say it.
    pub from: String,
}

impl Source {
    pub fn in_release(&self) -> String {
        format!("{}/dists/{}/InRelease", self.url, self.suite)
    }

    /// The index of a component, as `Release` lists it (under `dists/<suite>/`).
    pub fn index_path(component: &str) -> String {
        format!("{component}/binary-amd64/Packages.gz")
    }

    pub fn index_url(&self, component: &str) -> String {
        format!("{}/dists/{}/{}", self.url, self.suite, Self::index_path(component))
    }

    pub fn package_url(&self, filename: &str) -> String {
        format!("{}/{}", self.url, filename.trim_start_matches('/'))
    }

    /// `url suite`, as a person reads it.
    pub fn name(&self) -> String {
        format!("{} {} {}", self.url, self.suite, self.components.join(" "))
    }

    /// A name for its files in the cache: the URL and suite, with only letters, digits and `_`.
    pub fn cache_name(&self) -> String {
        let s = format!("{}_{}", self.url.trim_start_matches("http://"), self.suite);
        s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect()
    }
}

/// The sources of a file's text (`from`: its name), in order.
pub fn parse(text: &str, from: &str) -> Result<Vec<Source>, Fail> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let where_ = format!("{from}:{}", n + 1);
        let mut rest = line.strip_prefix("deb ").ok_or_else(|| format!("{where_}: not a `deb` line"))?.trim();
        let mut keyring = String::new();
        if let Some(options) = rest.strip_prefix('[') {
            let (inside, after) = options.split_once(']').ok_or_else(|| format!("{where_}: `[` with no `]`"))?;
            for option in inside.split_whitespace() {
                match option.split_once('=') {
                    Some(("signed-by", k)) => keyring = k.to_string(),
                    Some(("arch", a)) if a.split(',').any(|a| a == "amd64") => {}
                    Some(("arch", a)) => return Err(format!("{where_}: arch={a}: helix-get installs for amd64")),
                    _ => return Err(format!("{where_}: an option helix-get does not know: {option}")),
                }
            }
            rest = after.trim();
        }
        let words: Vec<&str> = rest.split_whitespace().collect();
        if words.len() < 3 {
            return Err(format!("{where_}: a source needs its URL, its suite and a component"));
        }
        let url = words[0].trim_end_matches('/');
        if !url.starts_with("http://") {
            return Err(format!(
                "{where_}: {url}: helix-get fetches by http:// (the archive's signature is what makes it safe)"
            ));
        }
        if keyring.is_empty() || !keyring.starts_with('/') {
            return Err(format!(
                "{where_}: no signed-by=<keyring> (a whole path): helix-get installs nothing unsigned"
            ));
        }
        if words[1].ends_with('/') {
            return Err(format!("{where_}: a flat archive ({}): helix-get reads only dists/<suite>", words[1]));
        }
        out.push(Source {
            url: url.to_string(),
            suite: words[1].to_string(),
            components: words[2..].iter().map(|s| s.to_string()).collect(),
            keyring,
            from: where_,
        });
    }
    Ok(out)
}

/// `http://host[:port]/path` in its parts: host, port and path (with its `/`).
pub fn split_url(url: &str) -> Result<(String, u16, String), Fail> {
    let rest = url.strip_prefix("http://").ok_or_else(|| format!("{url}: not an http:// URL"))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => (h, p.parse().map_err(|_| format!("{url}: not a port: {p}"))?),
        _ => (authority, 80),
    };
    if host.is_empty() {
        return Err(format!("{url}: no host"));
    }
    Ok((host.to_string(), port, path.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let text = "# Ubuntu\ndeb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu/ noble main universe\n\ndeb [signed-by=/tmp/k.gpg arch=amd64] http://10.0.2.2:8080/bueno noble main # A3\n";
        let s = parse(text, "sources").unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].url, "http://archive.ubuntu.com/ubuntu");
        assert_eq!(s[0].components, vec!["main", "universe"]);
        assert_eq!(s[0].in_release(), "http://archive.ubuntu.com/ubuntu/dists/noble/InRelease");
        assert_eq!(
            s[0].index_url("main"),
            "http://archive.ubuntu.com/ubuntu/dists/noble/main/binary-amd64/Packages.gz"
        );
        assert_eq!(s[1].keyring, "/tmp/k.gpg");
        assert_eq!(s[1].from, "sources:4");
        assert_eq!(
            s[1].package_url("pool/main/h/hello/hello.deb"),
            "http://10.0.2.2:8080/bueno/pool/main/h/hello/hello.deb"
        );
        assert_eq!(s[1].cache_name(), "10.0.2.2_8080_bueno_noble");
        assert!(parse("deb http://x/ noble main\n", "f").is_err());
        assert!(parse("deb [signed-by=/k] https://x/ noble main\n", "f").is_err());
        assert!(parse("deb [signed-by=/k] http://x/ ./\n", "f").is_err());
        assert!(parse("deb-src [signed-by=/k] http://x/ noble main\n", "f").is_err());
    }

    #[test]
    fn urls() {
        assert_eq!(split_url("http://10.0.2.2:8080/a/b").unwrap(), ("10.0.2.2".into(), 8080, "/a/b".into()));
        assert_eq!(split_url("http://archive.ubuntu.com").unwrap(), ("archive.ubuntu.com".into(), 80, "/".into()));
        assert!(split_url("https://x/").is_err());
    }
}
