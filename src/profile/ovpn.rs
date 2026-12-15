//! Minimal parser for OpenVPN client configuration files (`.ovpn`).
//!
//! It extracts what the UI needs to present a profile (server, protocol,
//! whether credentials are required) and what the importer needs to copy
//! a profile safely (external files it references, script hooks).

use std::path::{Path, PathBuf};

/// Directives whose first argument is a path to a file.
const FILE_DIRECTIVES: &[&str] = &[
    "ca",
    "cert",
    "key",
    "pkcs12",
    "tls-auth",
    "tls-crypt",
    "tls-crypt-v2",
    "crl-verify",
    "extra-certs",
    "secret",
    "dh",
    "auth-user-pass",
    "askpass",
    "http-proxy-user-pass",
];

/// Directives that make OpenVPN execute programs as root.
const SCRIPT_DIRECTIVES: &[&str] = &[
    "up",
    "down",
    "route-up",
    "route-pre-down",
    "ipchange",
    "tls-verify",
    "learn-address",
    "client-connect",
    "client-disconnect",
    "auth-user-pass-verify",
    "plugin",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub host: String,
    pub port: Option<u16>,
    pub proto: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct OvpnConfig {
    pub remotes: Vec<Remote>,
    pub default_port: Option<u16>,
    pub default_proto: Option<String>,
    pub dev: Option<String>,
    /// `auth-user-pass` present (the server expects username/password).
    pub auth_user_pass: bool,
    /// `auth-user-pass <file>` — credentials come from a file instead of the user.
    pub auth_user_pass_file: Option<String>,
    pub static_challenge: Option<String>,
    /// Relative or absolute files referenced by the config.
    pub external_files: Vec<String>,
    /// Script hooks that would run as root.
    pub scripts: Vec<String>,
    pub is_client: bool,
}

impl OvpnConfig {
    pub fn parse(text: &str) -> Self {
        let mut cfg = OvpnConfig::default();
        let mut inline_block: Option<String> = None;
        let mut connection_block = false;

        for raw in text.lines() {
            let line = raw.trim();

            if let Some(tag) = &inline_block {
                if line.eq_ignore_ascii_case(&format!("</{tag}>")) {
                    inline_block = None;
                    connection_block = false;
                    continue;
                }
                // <connection> blocks contain regular directives.
                if !connection_block {
                    continue;
                }
            }

            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }

            if let Some(tag) = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')) {
                if !tag.starts_with('/') {
                    let tag = tag.to_ascii_lowercase();
                    connection_block = tag == "connection";
                    inline_block = Some(tag);
                }
                continue;
            }

            let words = split_words(line);
            let Some((directive, args)) = words.split_first() else {
                continue;
            };
            let directive = directive.trim_start_matches("--").to_ascii_lowercase();
            cfg.apply(&directive, args);
        }

        // Inline blocks (<ca>…</ca>) satisfy the matching file directive.
        cfg
    }

    fn apply(&mut self, directive: &str, args: &[String]) {
        let arg = |i: usize| args.get(i).map(String::as_str);
        match directive {
            "client" | "tls-client" | "pull" => self.is_client = true,
            "remote" => {
                if let Some(host) = arg(0) {
                    self.remotes.push(Remote {
                        host: host.to_string(),
                        port: arg(1).and_then(|p| p.parse().ok()),
                        proto: arg(2).map(normalize_proto),
                    });
                }
            }
            "port" | "rport" => self.default_port = arg(0).and_then(|p| p.parse().ok()),
            "proto" => self.default_proto = arg(0).map(normalize_proto),
            "dev" => self.dev = arg(0).map(str::to_string),
            "static-challenge" => self.static_challenge = arg(0).map(str::to_string),
            _ => {}
        }

        if directive == "auth-user-pass" {
            self.auth_user_pass = true;
            self.auth_user_pass_file = arg(0)
                .filter(|a| *a != "[inline]" && *a != "stdin")
                .map(str::to_string);
        }

        if FILE_DIRECTIVES.contains(&directive)
            && let Some(path) = arg(0)
            && path != "[inline]"
            && path != "stdin"
            && !self.external_files.iter().any(|p| p == path)
        {
            self.external_files.push(path.to_string());
        }

        if SCRIPT_DIRECTIVES.contains(&directive) {
            let cmd = args.join(" ");
            self.scripts
                .push(format!("{directive} {cmd}").trim().to_string());
        }
    }

    /// The first remote, with defaults applied.
    pub fn primary_remote(&self) -> Option<Remote> {
        self.remotes.first().map(|r| Remote {
            host: r.host.clone(),
            port: r.port.or(self.default_port).or(Some(1194)),
            proto: r
                .proto
                .clone()
                .or_else(|| self.default_proto.clone())
                .or_else(|| Some("udp".into())),
        })
    }

    pub fn looks_valid(&self) -> bool {
        !self.remotes.is_empty()
    }

    /// Resolve referenced files against the directory holding the config.
    pub fn resolve_files(&self, base: &Path) -> Vec<(String, PathBuf)> {
        self.external_files
            .iter()
            .map(|f| {
                let p = Path::new(f);
                let abs = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    base.join(p)
                };
                (f.clone(), abs)
            })
            .collect()
    }
}

fn normalize_proto(p: &str) -> String {
    let p = p.to_ascii_lowercase();
    match p.as_str() {
        "udp4" | "udp6" | "udp" => "udp".into(),
        "tcp" | "tcp4" | "tcp6" | "tcp-client" | "tcp4-client" | "tcp6-client" => "tcp".into(),
        _ => p,
    }
}

/// Split a config line into words, honouring OpenVPN quoting rules
/// (single quotes, double quotes, backslash escapes) and trailing comments.
fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    in_word = true;
                }
            }
            (None, '#' | ';') if !in_word => break,
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
client
dev tun
proto udp
remote 35.196.177.115 1194
resolv-retry infinite
nobind
auth SHA512
ignore-unknown-option block-outside-dns
setenv opt block-outside-dns # Prevent Windows 10 DNS leak
setenv IV_SSO openurl
<ca>
-----BEGIN CERTIFICATE-----
remote evil.example.com 1
-----END CERTIFICATE-----
</ca>
<tls-crypt>
abc
</tls-crypt>
"#;

    #[test]
    fn parses_inline_profile() {
        let c = OvpnConfig::parse(SAMPLE);
        assert!(c.is_client);
        assert!(c.looks_valid());
        assert_eq!(c.remotes.len(), 1, "inline blocks must be skipped");
        let r = c.primary_remote().unwrap();
        assert_eq!(r.host, "35.196.177.115");
        assert_eq!(r.port, Some(1194));
        assert_eq!(r.proto.as_deref(), Some("udp"));
        assert!(!c.auth_user_pass);
        assert!(c.external_files.is_empty());
        assert!(c.scripts.is_empty());
    }

    #[test]
    fn detects_auth_and_files() {
        let c = OvpnConfig::parse(
            "client\nremote vpn.example.com 443 tcp-client\nauth-user-pass\nca keys/ca.crt\ncert \"my cert.crt\"\nkey [inline]\nstatic-challenge \"Enter OTP\" 1\n",
        );
        assert!(c.auth_user_pass);
        assert_eq!(c.auth_user_pass_file, None);
        assert_eq!(c.external_files, vec!["keys/ca.crt", "my cert.crt"]);
        assert_eq!(c.static_challenge.as_deref(), Some("Enter OTP"));
        let r = c.primary_remote().unwrap();
        assert_eq!(r.proto.as_deref(), Some("tcp"));
        assert_eq!(r.port, Some(443));
    }

    #[test]
    fn applies_defaults_and_connection_blocks() {
        let c = OvpnConfig::parse(
            "client\nport 1195\nproto tcp\n<connection>\nremote a.example.com\n</connection>\n<connection>\nremote b.example.com 443 udp\n</connection>\n",
        );
        assert_eq!(c.remotes.len(), 2);
        let r = c.primary_remote().unwrap();
        assert_eq!(r.host, "a.example.com");
        assert_eq!(r.port, Some(1195));
        assert_eq!(r.proto.as_deref(), Some("tcp"));
    }

    #[test]
    fn flags_scripts_and_auth_files() {
        let c = OvpnConfig::parse(
            "remote x 1\nscript-security 2\nup /etc/openvpn/update-resolv-conf\nauth-user-pass creds.txt\n",
        );
        assert_eq!(c.scripts, vec!["up /etc/openvpn/update-resolv-conf"]);
        assert_eq!(c.auth_user_pass_file.as_deref(), Some("creds.txt"));
        assert!(c.external_files.contains(&"creds.txt".to_string()));
    }

    #[test]
    fn splits_quoted_words() {
        assert_eq!(
            split_words(r#"cert "a b.crt" # comment"#),
            vec!["cert", "a b.crt"]
        );
        assert_eq!(split_words(r"key a\ b.key"), vec!["key", "a b.key"]);
        assert_eq!(
            split_words("remote host 1194 ; note"),
            vec!["remote", "host", "1194"]
        );
    }
}
