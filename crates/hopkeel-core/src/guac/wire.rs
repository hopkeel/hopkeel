//! Guacamole's REST JSON, and the pure mappings from it: the `expected` sign-in fields of an
//! error answer, and the connection tree flattened into a typed list.
use serde::Deserialize;
use zeroize::Zeroizing;

use super::{Connection, Field, FieldKind, Protocol};
use crate::{CoreError, Result};

/// The body of a failed REST call (`/api/tokens` answers 403 with `expected` fields).
#[derive(Deserialize)]
pub(super) struct ApiError {
    #[serde(default)]
    pub message: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub expected: Option<Vec<RawField>>,
}

#[derive(Deserialize)]
pub(super) struct RawField {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "redirectUrl")]
    pub redirect_url: Option<String>,
}

/// A successful `/api/tokens` answer.
#[derive(Deserialize)]
pub(super) struct TokenReply {
    #[serde(rename = "authToken")]
    pub auth_token: String,
    pub username: String,
    #[serde(rename = "dataSource")]
    pub data_source: String,
    #[serde(rename = "availableDataSources", default)]
    pub available: Vec<String>,
}

/// One node of `/api/session/data/{ds}/connectionGroups/ROOT/tree`.
#[derive(Deserialize)]
pub(super) struct Group {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "childConnections", default)]
    pub connections: Vec<RawConnection>,
    #[serde(rename = "childConnectionGroups", default)]
    pub groups: Vec<Group>,
}

#[derive(Deserialize)]
pub(super) struct RawConnection {
    pub name: String,
    pub identifier: String,
    #[serde(default)]
    pub protocol: String,
}

/// The fields an error answer asks for, typed. A field type Hopkeel can't fill is an error that
/// says so, rather than a sign-in form that can never succeed.
pub(super) fn fields(raw: &[RawField]) -> Result<Vec<Field>> {
    raw.iter()
        .map(|f| {
            let kind = match f.kind.as_str() {
                "USERNAME" => FieldKind::Username,
                "PASSWORD" => FieldKind::Password,
                "GUAC_TOTP_CODE" => FieldKind::Code,
                "REDIRECT" => FieldKind::Redirect {
                    url: f.redirect_url.clone().ok_or_else(|| {
                        CoreError::Guac("asked for single sign-on without saying where".into())
                    })?,
                },
                other => {
                    return Err(CoreError::Guac(format!(
                        "asks for a sign-in step Hopkeel can't do yet ({})",
                        clean(other)
                    )))
                }
            };
            Ok(Field {
                name: f.name.clone(),
                kind,
            })
        })
        .collect()
}

/// Every connection under `root`, depth first, with the names of the groups above it.
/// shortcut: balancing groups are listed as folders only (not as connectable entries); add them
/// when a server that uses them turns up.
pub(super) fn flatten(root: &Group, data_source: &str) -> Vec<Connection> {
    fn walk(g: &Group, path: &mut Vec<String>, ds: &str, out: &mut Vec<Connection>) {
        out.extend(g.connections.iter().map(|c| Connection {
            id: c.identifier.clone(),
            data_source: ds.to_string(),
            name: c.name.clone(),
            protocol: Protocol::from_wire(&c.protocol),
            groups: path.clone(),
        }));
        for child in &g.groups {
            path.push(child.name.clone());
            walk(child, path, ds, out);
            path.pop();
        }
    }
    let mut out = vec![];
    walk(root, &mut vec![], data_source, &mut out);
    out
}

/// `application/x-www-form-urlencoded`, built in a buffer that is wiped when dropped: the
/// values are passwords and codes.
pub(super) fn form(pairs: &[(&str, &str)]) -> Zeroizing<String> {
    // Sized for the worst case (every byte as %XX) so it never reallocates and leaves a partial
    // copy of a password behind in freed memory.
    let worst: usize = pairs.iter().map(|(k, v)| 3 * (k.len() + v.len()) + 2).sum();
    let mut out = Zeroizing::new(String::with_capacity(worst));
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        encode_into(&mut out, k);
        out.push('=');
        encode_into(&mut out, v);
    }
    out
}

fn encode_into(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'*' => {
                out.push(char::from(b))
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(char::from(HEX[usize::from(b >> 4)]));
                out.push(char::from(HEX[usize::from(b & 15)]));
            }
        }
    }
}

/// Server text shown to a person: printable characters only, at most 120 of them.
pub(super) fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(json: &str) -> ApiError {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn password_fields_are_read_from_expected() {
        let e = err(
            r#"{"message":"Invalid login","expected":[{"name":"username","type":"USERNAME"},
            {"name":"password","type":"PASSWORD"}],"type":"INVALID_CREDENTIALS"}"#,
        );
        assert_eq!(e.kind, "INVALID_CREDENTIALS");
        let f = fields(&e.expected.unwrap()).unwrap();
        assert_eq!(
            f,
            vec![
                Field {
                    name: "username".into(),
                    kind: FieldKind::Username
                },
                Field {
                    name: "password".into(),
                    kind: FieldKind::Password
                },
            ]
        );
    }

    #[test]
    fn the_totp_round_asks_for_a_code() {
        let e = err(
            r#"{"expected":[{"name":"guac-totp","type":"GUAC_TOTP_CODE"}],
            "type":"INSUFFICIENT_CREDENTIALS"}"#,
        );
        let f = fields(&e.expected.unwrap()).unwrap();
        assert_eq!(f[0].name, "guac-totp");
        assert_eq!(f[0].kind, FieldKind::Code);
    }

    #[test]
    fn a_redirect_field_carries_the_idp_url() {
        let e = err(r#"{"expected":[{"name":"id_token","type":"REDIRECT",
            "redirectUrl":"https://idp.example/auth?nonce=n1","translatableMessage":{}}],
            "type":"INVALID_CREDENTIALS"}"#);
        let f = fields(&e.expected.unwrap()).unwrap();
        assert_eq!(f[0].name, "id_token");
        assert_eq!(
            f[0].kind,
            FieldKind::Redirect {
                url: "https://idp.example/auth?nonce=n1".into()
            }
        );
    }

    #[test]
    fn an_unknown_field_type_is_refused_in_plain_words() {
        let e = err(r#"{"expected":[{"name":"x","type":"GUAC_SOMETHING\n"}]}"#);
        let msg = fields(&e.expected.unwrap()).unwrap_err().to_string();
        assert!(msg.contains("can't do yet (GUAC_SOMETHING)"), "{msg}");
    }

    #[test]
    fn a_redirect_without_a_url_is_an_error() {
        let e = err(r#"{"expected":[{"name":"state","type":"REDIRECT"}]}"#);
        assert!(fields(&e.expected.unwrap()).is_err());
    }

    #[test]
    fn the_tree_flattens_with_group_paths_and_protocols() {
        let root: Group = serde_json::from_str(
            r#"{"name":"ROOT","identifier":"ROOT","type":"ORGANIZATIONAL",
            "childConnectionGroups":[{"name":"Desktops","identifier":"1","type":"ORGANIZATIONAL",
              "childConnectionGroups":[{"name":"Lab","identifier":"2",
                "childConnections":[{"name":"Lab VNC","identifier":"2","protocol":"vnc"}]}],
              "childConnections":[{"name":"Office RDP","identifier":"1","protocol":"rdp"}]}],
            "childConnections":[{"name":"Build SSH","identifier":"3","protocol":"ssh"},
              {"name":"Old","identifier":"4","protocol":"telnet"}]}"#,
        )
        .unwrap();
        let got = flatten(&root, "postgresql");
        let short: Vec<_> = got
            .iter()
            .map(|c| (c.name.as_str(), c.protocol.clone(), c.groups.join("/")))
            .collect();
        assert_eq!(
            short,
            vec![
                ("Build SSH", Protocol::Ssh, String::new()),
                ("Old", Protocol::Other("telnet".into()), String::new()),
                ("Office RDP", Protocol::Rdp, "Desktops".into()),
                ("Lab VNC", Protocol::Vnc, "Desktops/Lab".into()),
            ]
        );
        assert!(got
            .iter()
            .all(|c| c.data_source == "postgresql" && !c.id.is_empty()));
    }

    #[test]
    fn an_empty_root_has_no_connections() {
        let root: Group =
            serde_json::from_str(r#"{"name":"ROOT","identifier":"ROOT","attributes":{}}"#).unwrap();
        assert!(flatten(&root, "ldap").is_empty());
    }

    #[test]
    fn form_values_are_percent_encoded() {
        let f = form(&[("username", "a b"), ("password", "p&=%ü"), ("empty", "")]);
        assert_eq!(f.as_str(), "username=a+b&password=p%26%3D%25%C3%BC&empty=");
        let worst = form(&[("k", "ü")]);
        assert!(worst.capacity() >= worst.len());
        assert_eq!(worst.as_str(), "k=%C3%BC");
        assert_eq!(form(&[]).as_str(), "");
    }
}
