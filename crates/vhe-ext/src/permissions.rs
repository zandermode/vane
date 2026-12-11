//! Permission model: API permissions and host match patterns.
//!
//! Host patterns follow the Chrome shape `<scheme>://<host><path>` where scheme
//! may be `*`, host may be `*` or a `*.domain` suffix, and a trailing `*` in the
//! path is a prefix wildcard. `http`, `https` and `file` are supported.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRule {
    Any,
    Exact(String),
    /// Matches the bare domain and any subdomain, e.g. `*.example.com`.
    Suffix(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPattern {
    pub scheme: Option<String>,
    pub host: HostRule,
    pub path: String,
}

impl HostPattern {
    pub fn parse(pattern: &str) -> Result<Self, String> {
        if pattern == "<all_urls>" {
            return Ok(Self {
                scheme: None,
                host: HostRule::Any,
                path: "/*".to_owned(),
            });
        }
        let (scheme, rest) = pattern
            .split_once("://")
            .ok_or_else(|| format!("host pattern '{pattern}' is missing a scheme"))?;
        let scheme = match scheme {
            "*" => None,
            "http" | "https" | "file" => Some(scheme.to_ascii_lowercase()),
            other => return Err(format!("unsupported scheme '{other}' in '{pattern}'")),
        };
        let (host, path) = match rest.split_once('/') {
            Some((host, path)) => (host, format!("/{path}")),
            None => (rest, "/*".to_owned()),
        };
        if host.is_empty() {
            return Err(format!("host pattern '{pattern}' is missing a host"));
        }
        let host_rule = if host == "*" {
            HostRule::Any
        } else if let Some(domain) = host.strip_prefix("*.") {
            if domain.is_empty() {
                return Err(format!("invalid wildcard host in '{pattern}'"));
            }
            HostRule::Suffix(domain.to_ascii_lowercase())
        } else {
            HostRule::Exact(host.to_ascii_lowercase())
        };
        Ok(Self {
            scheme,
            host: host_rule,
            path,
        })
    }

    pub fn matches(&self, url: &str) -> bool {
        let Some((scheme, remainder)) = url.split_once("://") else {
            return false;
        };
        let scheme = scheme.to_ascii_lowercase();
        if let Some(required) = &self.scheme {
            if *required != scheme {
                return false;
            }
        }
        let (host, path) = match remainder.split_once('/') {
            Some((host, path)) => (host, format!("/{path}")),
            None => (remainder, "/".to_owned()),
        };
        let host = strip_port(host).to_ascii_lowercase();
        if !self.host_matches(&host) {
            return false;
        }
        path_matches(&self.path, &path)
    }

    fn host_matches(&self, host: &str) -> bool {
        match &self.host {
            HostRule::Any => true,
            HostRule::Exact(expected) => expected == host,
            HostRule::Suffix(domain) => host == domain || host.ends_with(&format!(".{domain}")),
        }
    }
}

fn path_matches(pattern: &str, path: &str) -> bool {
    if pattern == "/*" || pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return path.starts_with(prefix);
    }
    pattern == path
}

fn strip_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|character| character.is_ascii_digit()) => name,
        _ => host,
    }
}

/// The full permission grant for a loaded extension.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionSet {
    permissions: Vec<String>,
    host_patterns: Vec<HostPattern>,
}

impl PermissionSet {
    pub fn from_lists(permissions: &[String], host_permissions: &[String]) -> Result<Self, String> {
        let mut normalized = Vec::new();
        for permission in permissions {
            normalized.push(permission.to_ascii_lowercase());
        }
        let mut host_patterns = Vec::new();
        for pattern in host_permissions {
            if pattern == "<all_urls>" {
                host_patterns.push(HostPattern::parse(pattern)?);
                continue;
            }
            host_patterns.push(HostPattern::parse(pattern)?);
        }
        Ok(Self {
            permissions: normalized,
            host_patterns,
        })
    }

    pub fn has_permission(&self, permission: &str) -> bool {
        let permission = permission.to_ascii_lowercase();
        self.permissions.contains(&permission)
    }

    pub fn can_access_url(&self, url: &str) -> bool {
        if self.has_permission("<all_urls>") {
            return true;
        }
        self.host_patterns
            .iter()
            .any(|pattern| pattern.matches(url))
    }

    pub fn host_patterns(&self) -> &[HostPattern] {
        &self.host_patterns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_scheme_host_and_path() {
        let pattern = HostPattern::parse("https://*.example.com/app/*").unwrap();
        assert!(pattern.matches("https://example.com/app/index.html"));
        assert!(pattern.matches("https://docs.example.com/app/x"));
        assert!(!pattern.matches("http://example.com/app/index.html"));
        assert!(!pattern.matches("https://example.com/other"));
        assert!(!pattern.matches("https://notexample.com/app/x"));
    }

    #[test]
    fn wildcard_scheme_and_all_urls() {
        let any = HostPattern::parse("*://*/*").unwrap();
        assert!(any.matches("http://a.test/x"));
        assert!(any.matches("https://b.test/y"));
        let all = HostPattern::parse("<all_urls>").unwrap();
        assert!(all.matches("https://c.test/z"));
    }

    #[test]
    fn permission_set_checks_api_and_hosts() {
        let set = PermissionSet::from_lists(
            &["storage".to_owned(), "tabs".to_owned()],
            &["https://*.example.com/*".to_owned()],
        )
        .unwrap();
        assert!(set.has_permission("storage"));
        assert!(set.has_permission("TABS"));
        assert!(!set.has_permission("scripting"));
        assert!(set.can_access_url("https://api.example.com/v1"));
        assert!(!set.can_access_url("https://other.test/v1"));
        assert!(HostPattern::parse("ftp://x").is_err());
    }
}
