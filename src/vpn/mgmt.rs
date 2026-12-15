//! OpenVPN management-interface protocol: parsing of server messages and
//! formatting of client commands.
//!
//! See `management-notes.txt` in the OpenVPN sources for the full spec.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateLine {
    pub time: i64,
    pub name: String,
    pub desc: String,
    pub local_ip: String,
    pub remote_ip: String,
    pub remote_port: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub time: i64,
    pub flags: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticChallenge {
    pub echo: bool,
    /// Response is appended to the password instead of SCRV1 encoding.
    pub concat: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicChallenge {
    pub echo: bool,
    pub state_id: String,
    pub username: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordMsg {
    Need {
        kind: String,
        static_challenge: Option<StaticChallenge>,
    },
    Failed {
        kind: String,
        dynamic: Option<DynamicChallenge>,
    },
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notification {
    Hold,
    State(StateLine),
    ByteCount {
        rx: u64,
        tx: u64,
    },
    Password(PasswordMsg),
    Log(LogLine),
    Fatal(String),
    /// SSO: the user must open this URL in a browser.
    WebAuth(String),
    /// Pending-auth text challenge (answered with `cr-response`).
    CrText {
        echo: bool,
        text: String,
    },
    Info(String),
    Other(String),
}

/// Parse a real-time notification line (starts with `>`).
pub fn parse_notification(line: &str) -> Option<Notification> {
    let rest = line.strip_prefix('>')?;
    let (kind, body) = rest.split_once(':').unwrap_or((rest, ""));
    Some(match kind {
        "HOLD" => Notification::Hold,
        "STATE" => parse_state(body).map(Notification::State)?,
        "BYTECOUNT" => {
            let (rx, tx) = body.split_once(',')?;
            Notification::ByteCount {
                rx: rx.trim().parse().ok()?,
                tx: tx.trim().parse().ok()?,
            }
        }
        "LOG" => parse_log(body).map(Notification::Log)?,
        "FATAL" => Notification::Fatal(body.to_string()),
        "PASSWORD" => Notification::Password(parse_password(body)),
        "INFOMSG" => parse_infomsg(body),
        "INFO" => Notification::Info(body.to_string()),
        _ => Notification::Other(line.to_string()),
    })
}

/// `1700000000,CONNECTED,SUCCESS,10.8.0.2,35.1.2.3,1194,,`
pub fn parse_state(body: &str) -> Option<StateLine> {
    let f: Vec<&str> = body.split(',').collect();
    if f.len() < 2 {
        return None;
    }
    let get = |i: usize| f.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
    Some(StateLine {
        time: f[0].trim().parse().ok()?,
        name: get(1),
        desc: get(2),
        local_ip: get(3),
        remote_ip: get(4),
        remote_port: get(5),
    })
}

/// `1700000000,I,message, possibly, with commas`
pub fn parse_log(body: &str) -> Option<LogLine> {
    let mut it = body.splitn(3, ',');
    let time = it.next()?.trim().parse().ok()?;
    let flags = it.next()?.to_string();
    let message = it.next().unwrap_or_default().to_string();
    Some(LogLine {
        time,
        flags,
        message,
    })
}

fn quoted_kind(s: &str) -> Option<(&str, &str)> {
    let start = s.find('\'')?;
    let end = start + 1 + s[start + 1..].find('\'')?;
    Some((&s[start + 1..end], &s[end + 1..]))
}

fn parse_password(body: &str) -> PasswordMsg {
    if let Some(rest) = body.strip_prefix("Need ") {
        if let Some((kind, tail)) = quoted_kind(rest) {
            let static_challenge = tail.find("SC:").and_then(|i| {
                let sc = &tail[i + 3..];
                let (flags, text) = sc.split_once(',')?;
                let flags: u32 = flags.trim().parse().ok()?;
                Some(StaticChallenge {
                    echo: flags & 1 != 0,
                    concat: flags & 2 != 0,
                    text: text.to_string(),
                })
            });
            if tail.contains("password") {
                return PasswordMsg::Need {
                    kind: kind.to_string(),
                    static_challenge,
                };
            }
        }
    } else if let Some(rest) = body.strip_prefix("Verification Failed:")
        && let Some((kind, tail)) = quoted_kind(rest)
    {
        let dynamic = tail
            .find("CRV1:")
            .map(|i| tail[i..].trim_end_matches(['\'', ']']))
            .and_then(parse_crv1);
        return PasswordMsg::Failed {
            kind: kind.to_string(),
            dynamic,
        };
    }
    PasswordMsg::Other(body.to_string())
}

/// `CRV1:R,E:state_id:base64(username):challenge text`
fn parse_crv1(s: &str) -> Option<DynamicChallenge> {
    let rest = s.strip_prefix("CRV1:")?;
    let mut it = rest.splitn(4, ':');
    let flags = it.next()?;
    let state_id = it.next()?.to_string();
    let username = base64_decode(it.next()?)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let text = it.next().unwrap_or_default().to_string();
    Some(DynamicChallenge {
        echo: flags.split(',').any(|f| f == "E"),
        state_id,
        username,
        text,
    })
}

fn parse_infomsg(body: &str) -> Notification {
    if let Some(rest) = body.strip_prefix("WEB_AUTH:") {
        // WEB_AUTH:<flags>:<url>
        if let Some((_, url)) = rest.split_once(':') {
            return Notification::WebAuth(url.to_string());
        }
    }
    if let Some(url) = body.strip_prefix("OPEN_URL:") {
        return Notification::WebAuth(url.to_string());
    }
    if let Some(rest) = body.strip_prefix("CR_TEXT:")
        && let Some((flags, text)) = rest.split_once(':')
    {
        return Notification::CrText {
            echo: flags.split(',').any(|f| f == "E"),
            text: text.to_string(),
        };
    }
    Notification::Info(body.to_string())
}

/// Quote a value for a management command (`"…"` with `\` and `"` escaped).
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        if c == '\\' || c == '"' {
            out.push('\\');
        }
        if c == '\n' || c == '\r' {
            continue;
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Password string answering a static challenge.
pub fn static_challenge_password(sc: &StaticChallenge, password: &str, response: &str) -> String {
    if sc.concat {
        format!("{password}{response}")
    } else {
        format!(
            "SCRV1:{}:{}",
            base64_encode(password.as_bytes()),
            base64_encode(response.as_bytes())
        )
    }
}

/// Password string answering a dynamic (CRV1) challenge.
pub fn dynamic_challenge_password(dc: &DynamicChallenge, response: &str) -> String {
    format!("CRV1::{}::{}", dc.state_id, response)
}

/// Accept only http(s) URLs from the server before opening a browser.
pub fn is_safe_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = B64.iter().position(|&b| b == c)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_core_notifications() {
        assert_eq!(
            parse_notification(">HOLD:Waiting for hold release:0"),
            Some(Notification::Hold)
        );
        assert_eq!(
            parse_notification(">BYTECOUNT:1234,5678"),
            Some(Notification::ByteCount { rx: 1234, tx: 5678 })
        );
        let Some(Notification::State(s)) = parse_notification(
            ">STATE:1797341386,CONNECTED,SUCCESS,10.8.0.2,35.196.177.115,1194,,",
        ) else {
            panic!("state")
        };
        assert_eq!(s.name, "CONNECTED");
        assert_eq!(s.local_ip, "10.8.0.2");
        assert_eq!(s.remote_ip, "35.196.177.115");
        assert_eq!(s.remote_port, "1194");

        let Some(Notification::Log(l)) = parse_notification(">LOG:1797341392,W,WARNING: a, b")
        else {
            panic!("log")
        };
        assert_eq!(l.flags, "W");
        assert_eq!(l.message, "WARNING: a, b");
        assert_eq!(
            parse_log("1797341386,,MANAGEMENT: client_uid=1000")
                .unwrap()
                .flags,
            ""
        );
        assert_eq!(
            parse_state("1797341386,CONNECTING,,,,,,").unwrap().name,
            "CONNECTING"
        );
    }

    #[test]
    fn parses_password_requests() {
        assert_eq!(
            parse_notification(">PASSWORD:Need 'Auth' username/password"),
            Some(Notification::Password(PasswordMsg::Need {
                kind: "Auth".into(),
                static_challenge: None
            }))
        );
        assert_eq!(
            parse_notification(">PASSWORD:Need 'Auth' username/password SC:1,Enter OTP"),
            Some(Notification::Password(PasswordMsg::Need {
                kind: "Auth".into(),
                static_challenge: Some(StaticChallenge {
                    echo: true,
                    concat: false,
                    text: "Enter OTP".into()
                })
            }))
        );
        assert!(matches!(
            parse_notification(">PASSWORD:Need 'Private Key' password"),
            Some(Notification::Password(PasswordMsg::Need { kind, .. })) if kind == "Private Key"
        ));
        let Some(Notification::Password(PasswordMsg::Failed {
            kind,
            dynamic: Some(dc),
        })) = parse_notification(
            ">PASSWORD:Verification Failed: 'Auth' ['CRV1:R,E:Om01u7Fh4LrGBS7uh0SWmzwabUiGiW6l:dXNlcg==:Enter PIN']",
        )
        else {
            panic!("crv1")
        };
        assert_eq!(kind, "Auth");
        assert!(dc.echo);
        assert_eq!(dc.username, "user");
        assert_eq!(dc.state_id, "Om01u7Fh4LrGBS7uh0SWmzwabUiGiW6l");
        assert_eq!(dc.text, "Enter PIN");
        assert!(matches!(
            parse_notification(">PASSWORD:Verification Failed: 'Auth'"),
            Some(Notification::Password(PasswordMsg::Failed {
                dynamic: None,
                ..
            }))
        ));
    }

    #[test]
    fn parses_sso_and_cr_text() {
        assert_eq!(
            parse_notification(">INFOMSG:WEB_AUTH::https://sso.example.com/a?b=1"),
            Some(Notification::WebAuth(
                "https://sso.example.com/a?b=1".into()
            ))
        );
        assert_eq!(
            parse_notification(">INFOMSG:OPEN_URL:https://x.example/"),
            Some(Notification::WebAuth("https://x.example/".into()))
        );
        assert_eq!(
            parse_notification(">INFOMSG:CR_TEXT:R,E:Enter code"),
            Some(Notification::CrText {
                echo: true,
                text: "Enter code".into()
            })
        );
    }

    #[test]
    fn quoting_and_challenges() {
        assert_eq!(quote(r#"pa"ss\w"#), r#""pa\"ss\\w""#);
        assert_eq!(quote("a\nb"), "\"ab\"");
        let sc = StaticChallenge {
            echo: true,
            concat: false,
            text: String::new(),
        };
        assert_eq!(
            static_challenge_password(&sc, "bar", "123"),
            "SCRV1:YmFy:MTIz"
        );
        let sc = StaticChallenge { concat: true, ..sc };
        assert_eq!(static_challenge_password(&sc, "bar", "123"), "bar123");
    }

    #[test]
    fn base64_roundtrip() {
        for s in [
            "",
            "f",
            "fo",
            "foo",
            "foob",
            "fooba",
            "foobar",
            "user@example.com",
        ] {
            assert_eq!(
                base64_decode(&base64_encode(s.as_bytes())).unwrap(),
                s.as_bytes()
            );
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn url_safety() {
        assert!(is_safe_url("https://sso.example.com/x"));
        assert!(!is_safe_url("file:///etc/passwd"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("https://a b"));
    }
}
