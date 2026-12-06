//! Guacamole's REST JSON, and the pure mappings from it: the `expected` sign-in fields of an
//! error answer, and the connection tree flattened into a typed list.
use serde::Deserialize;
use zeroize::Zeroizing;

use secrecy::SecretString;

use super::{Connection, Enrolment, Field, FieldKind, Protocol, SsoRedirect};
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
    /// TOTP enrolment (only while the user's key is unconfirmed): the base32 key, the
    /// `otpauth:` URI and a QR code of it as a `data:image/png` URL. All three are key material.
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(rename = "keyUri", default)]
    pub key_uri: Option<String>,
    #[serde(rename = "qrCode", default)]
    pub qr_code: Option<String>,
    #[serde(default)]
    pub digits: Option<u32>,
    #[serde(default)]
    pub period: Option<u32>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub issuer: Option<String>,
}

impl Drop for RawField {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        for s in [&mut self.secret, &mut self.key_uri, &mut self.qr_code]
            .into_iter()
            .flatten()
        {
            s.zeroize();
        }
    }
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
    #[serde(default)]
    pub identifier: String,
    /// `ORGANIZATIONAL` (a folder) or `BALANCING` (a pool).
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(rename = "activeConnections", default, deserialize_with = "count")]
    pub active: Option<u32>,
    #[serde(rename = "childConnections", default)]
    pub connections: Vec<RawConnection>,
    #[serde(rename = "childConnectionGroups", default)]
    pub groups: Vec<Group>,
}

#[derive(Deserialize)]
pub(super) struct RawConnection {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(rename = "activeConnections", default, deserialize_with = "count")]
    pub active: Option<u32>,
    /// Present only when the user may read one.
    #[serde(rename = "sharingProfiles", default)]
    pub sharing_profiles: Vec<RawSharingProfile>,
}

#[derive(Deserialize)]
pub(super) struct RawSharingProfile {
    #[serde(default)]
    pub name: Option<String>,
}

/// A count the server shows (`activeConnections`): only displayed, so anything but a whole
/// number from 0 up (null, negative, fractional, text) reads as unknown rather than failing
/// the whole list.
fn count<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<u32>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64().and_then(|n| u32::try_from(n).ok()))
}

/// A shared view's name, or a plain one when the server sends none.
fn view_name(p: &RawSharingProfile) -> String {
    match p.name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => "Shared view".to_string(),
    }
}

/// The fields an error answer asks for, typed. A field type Hopkeel can't fill is an error that
/// says so, rather than a sign-in form that can never succeed.
/// `base` is the server's own URL: an OpenID redirect must come back to it.
pub(super) fn fields(raw: &[RawField], base: &str) -> Result<Vec<Field>> {
    raw.iter()
        .map(|f| {
            let kind = match f.kind.as_str() {
                "USERNAME" => FieldKind::Username,
                "PASSWORD" => FieldKind::Password,
                "GUAC_TOTP_CODE" => match enrolment(f) {
                    Some(e) => FieldKind::Enrol(e),
                    None => FieldKind::Code,
                },
                "REDIRECT" => {
                    let url = f.redirect_url.as_deref().ok_or_else(|| {
                        CoreError::Guac("asked for single sign-on without saying where".into())
                    })?;
                    FieldKind::Redirect(sso(url, base, &f.name)?)
                }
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

/// A server's single sign-on address, checked before anyone opens it (M3b-R9): absolute
/// `https:` with a host and no user name or password in it. For OpenID (`id_token`), the
/// `redirect_uri` it names must be on the server's own origin, or the identity provider would
/// hand the token to someone else.
fn sso(url: &str, base: &str, field: &str) -> Result<SsoRedirect> {
    let refuse =
        || CoreError::Guac("asked for single sign-on at an address Hopkeel won't open".into());
    let parsed = url::Url::parse(url).map_err(|_| refuse())?;
    let idp_host = match parsed.host_str() {
        Some(h) if parsed.scheme() == "https" && !h.is_empty() => h.to_string(),
        _ => return Err(refuse()),
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(refuse());
    }
    // The sign-in window ends on any address of the server's own origin but the return (M3b-R9),
    // so an identity provider there could never be used: say why before a window opens
    // (review M8; a beta limit).
    let own = url::Url::parse(base).map_err(|_| refuse())?;
    if parsed.origin() == own.origin() {
        return Err(CoreError::Guac(
            "has its single sign-on provider at the same address as the server, which isn't \
             supported yet"
                .into(),
        ));
    }
    // Exactly one return address: an identity provider may honour either of two (review N1).
    let mut backs = parsed
        .query_pairs()
        .filter(|(k, _)| k == "redirect_uri")
        .map(|(_, v)| v.into_owned());
    let (first, second) = (backs.next(), backs.next());
    if second.is_some() {
        return Err(refuse());
    }
    // Kept parsed and normalised (case, default port), so the window compares addresses, not
    // strings (review N2).
    let return_to = match first {
        Some(back) => {
            let back = url::Url::parse(&back).map_err(|_| refuse())?;
            if back.origin() != own.origin() {
                return Err(refuse());
            }
            Some(String::from(back))
        }
        None if field == "id_token" => return Err(refuse()),
        None => None,
    };
    Ok(SsoRedirect {
        url: url.to_string(),
        idp_host,
        return_to,
    })
}

/// The enrolment details a TOTP field carries when the user has no confirmed key yet; `None`
/// once the key is confirmed (the server then sends the bare field).
fn enrolment(f: &RawField) -> Option<Enrolment> {
    let secret = f.secret.as_deref()?;
    Some(Enrolment {
        secret: SecretString::from(secret),
        key_uri: SecretString::from(f.key_uri.as_deref().unwrap_or_default()),
        qr_code: SecretString::from(f.qr_code.as_deref().unwrap_or_default()),
        digits: f.digits.unwrap_or(6),
        period: f.period.unwrap_or(30),
        mode: f.mode.clone().unwrap_or_else(|| "sha1".into()),
        issuer: f.issuer.clone(),
    })
}

/// Every connection under `root`, depth first, with the names of the groups above it. A pool (a
/// balancing group) is an entry of its own, beside its siblings, and its members are also listed
/// in a folder of its name, so each can be opened directly. A connection or pool without an
/// identifier can't be opened and is left out.
pub(super) fn flatten(root: &Group, data_source: &str) -> Vec<Connection> {
    fn walk(g: &Group, path: &mut Vec<String>, ds: &str, out: &mut Vec<Connection>) {
        out.extend(
            g.connections
                .iter()
                .filter(|c| !c.identifier.is_empty())
                .map(|c| Connection {
                    id: c.identifier.clone(),
                    data_source: ds.to_string(),
                    name: if c.name.is_empty() {
                        c.identifier.clone()
                    } else {
                        c.name.clone()
                    },
                    protocol: Protocol::from_wire(&c.protocol),
                    groups: path.clone(),
                    active: c.active,
                    shared_views: c.sharing_profiles.iter().map(view_name).collect(),
                    pool: None,
                }),
        );
        for child in &g.groups {
            if child.kind == "BALANCING" && !child.identifier.is_empty() {
                out.push(Connection {
                    id: child.identifier.clone(),
                    data_source: ds.to_string(),
                    name: child.name.clone(),
                    protocol: child
                        .connections
                        .first()
                        .map_or(Protocol::Other(String::new()), |c| {
                            Protocol::from_wire(&c.protocol)
                        }),
                    groups: path.clone(),
                    active: child.active,
                    shared_views: vec![],
                    pool: Some(u32::try_from(child.connections.len()).unwrap_or(u32::MAX)),
                });
            }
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
        let f = fields(&e.expected.unwrap(), BASE).unwrap();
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
        let f = fields(&e.expected.unwrap(), BASE).unwrap();
        assert_eq!(f[0].name, "guac-totp");
        assert_eq!(f[0].kind, FieldKind::Code);
    }

    const BASE: &str = "https://guac.example/";

    /// The fields of one REDIRECT named `name` at `url`.
    fn redirect(name: &str, url: &str) -> Result<Vec<Field>> {
        let raw = vec![RawField {
            name: name.into(),
            kind: "REDIRECT".into(),
            redirect_url: Some(url.into()),
            secret: None,
            key_uri: None,
            qr_code: None,
            digits: None,
            period: None,
            mode: None,
            issuer: None,
        }];
        fields(&raw, BASE)
    }

    const WONT_OPEN: &str =
        "the remote desktop server asked for single sign-on at an address Hopkeel won't open";

    #[test]
    fn a_redirect_field_carries_the_idp_url() {
        let url = "https://idp.example/auth?nonce=n1&redirect_uri=https%3A%2F%2Fguac.example%2F";
        let e = err(&format!(
            r#"{{"expected":[{{"name":"id_token","type":"REDIRECT",
            "redirectUrl":"{url}","translatableMessage":{{}}}}],"type":"INVALID_CREDENTIALS"}}"#
        ));
        let f = fields(&e.expected.unwrap(), BASE).unwrap();
        assert_eq!(f[0].name, "id_token");
        assert_eq!(
            f[0].kind,
            FieldKind::Redirect(SsoRedirect {
                url: url.into(),
                idp_host: "idp.example".into(),
                return_to: Some("https://guac.example/".into()),
            })
        );
    }

    #[test]
    fn a_saml_redirect_needs_no_return_address() {
        let f = redirect(
            "state",
            "https://idp.example/saml?SAMLRequest=x&RelayState=y",
        )
        .unwrap();
        let FieldKind::Redirect(sso) = &f[0].kind else {
            panic!("expected Redirect")
        };
        assert_eq!(sso.idp_host, "idp.example");
        assert_eq!(sso.return_to, None);
    }

    #[test]
    fn single_sign_on_opens_only_https_addresses() {
        for url in [
            "http://idp.example/auth",
            "javascript:alert(1)",
            "data:text/html,<p>hi</p>",
            "file:///etc/passwd",
            "blob:https://idp.example/x",
            "tauri://localhost/",
            "hopkeel://open",
            "/relative/auth",
            "idp.example/auth",
            "https://user:pw@idp.example/auth",
            "https://user@idp.example/auth",
            "https://",
            "https://:443/auth",
            "",
        ] {
            let e = redirect("state", url).unwrap_err().to_string();
            assert_eq!(e, WONT_OPEN, "{url}");
        }
    }

    #[test]
    fn a_lookalike_idp_host_is_shown_as_it_is() {
        let f = redirect(
            "state",
            "https://login.microsoftonline.com.evil.example/saml?SAMLRequest=x",
        )
        .unwrap();
        let FieldKind::Redirect(sso) = &f[0].kind else {
            panic!("expected Redirect")
        };
        assert_eq!(sso.idp_host, "login.microsoftonline.com.evil.example");
    }

    #[test]
    fn an_openid_return_must_be_the_servers_own_origin() {
        for back in [
            "https%3A%2F%2Fguac.example.evil%2F",           // lookalike host
            "https%3A%2F%2Fevil.example%2Fguac.example%2F", // another host
            "https%3A%2F%2Fguac.example%3A8443%2F",         // another port
            "http%3A%2F%2Fguac.example%2F",                 // another scheme
            "%2Frelative",                                  // not an address
        ] {
            let url =
                format!("https://idp.example/auth?response_type=id_token&redirect_uri={back}");
            let e = redirect("id_token", &url).unwrap_err().to_string();
            assert_eq!(e, WONT_OPEN, "{back}");
        }
        // Two return addresses: an identity provider may honour either one (review N1).
        for twice in [
            "redirect_uri=https%3A%2F%2Fguac.example%2F&redirect_uri=https%3A%2F%2Fevil.example%2F",
            "redirect_uri=https%3A%2F%2Fguac.example%2F&redirect_uri=https%3A%2F%2Fguac.example%2F",
        ] {
            let url = format!("https://idp.example/auth?response_type=id_token&{twice}");
            let e = redirect("id_token", &url).unwrap_err().to_string();
            assert_eq!(e, WONT_OPEN, "{twice}");
        }
        // OpenID without any return address can't be checked: refused too.
        let e = redirect("id_token", "https://idp.example/auth?nonce=n").unwrap_err();
        assert_eq!(e.to_string(), WONT_OPEN);
        // A path under the server's origin is the same origin.
        let ok = redirect(
            "id_token",
            "https://idp.example/auth?redirect_uri=https%3A%2F%2Fguac.example%2Fsub%2F",
        );
        assert!(ok.is_ok());
    }

    #[test]
    fn an_identity_provider_on_the_servers_own_origin_is_refused_with_the_reason() {
        // Review M8: the sign-in window ends on any server address but its return, so such an
        // identity provider could never work; say so before a window opens.
        for (field, url) in [
            (
                "id_token",
                "https://guac.example/auth/realms/x/protocol/openid-connect/auth?redirect_uri=https%3A%2F%2Fguac.example%2F",
            ),
            ("state", "https://GUAC.example:443/auth/saml"),
        ] {
            let e = redirect(field, url).unwrap_err().to_string();
            assert!(
                e.contains("same address as the server") && e.contains("isn't supported yet"),
                "{field}: {e}"
            );
        }
        // Another port on the same host is another origin: allowed.
        assert!(redirect("state", "https://guac.example:8443/saml").is_ok());
    }

    #[test]
    fn the_return_address_is_kept_normalised() {
        // Case and the default port are not part of the address (review N2): the sign-in
        // window compares parsed URLs, and this is what it compares against.
        let r = redirect(
            "id_token",
            "https://idp.example/auth?redirect_uri=HTTPS%3A%2F%2FGuac.Example%3A443",
        )
        .unwrap();
        let FieldKind::Redirect(sso) = &r[0].kind else {
            panic!("expected Redirect, got {:?}", r[0].kind)
        };
        assert_eq!(sso.return_to.as_deref(), Some("https://guac.example/"));
    }

    #[test]
    fn an_unconfirmed_totp_key_offers_its_enrolment() {
        let e = err(
            r#"{"expected":[{"name":"guac-totp","type":"GUAC_TOTP_CODE","secret":"JBSWY3DPEHPK3PXP",
            "keyUri":"otpauth://totp/x:ana?secret=JBSWY3DPEHPK3PXP","qrCode":"data:image/png;base64,AA==",
            "digits":6,"period":30,"mode":"sha1","issuer":"x","username":"ana"}],
            "type":"INSUFFICIENT_CREDENTIALS"}"#,
        );
        let f = fields(&e.expected.unwrap(), BASE).unwrap();
        let FieldKind::Enrol(en) = &f[0].kind else {
            panic!("expected Enrol, got {:?}", f[0].kind)
        };
        use secrecy::ExposeSecret;
        assert_eq!(en.secret().expose_secret(), "JBSWY3DPEHPK3PXP");
        assert!(en.key_uri().expose_secret().starts_with("otpauth://totp/"));
        assert!(en.qr_code().expose_secret().starts_with("data:image/png"));
        assert_eq!((en.digits, en.period, en.mode.as_str()), (6, 30, "sha1"));
        let d = format!("{f:?}");
        assert!(
            !d.contains("JBSWY3DPEHPK3PXP") && !d.contains("AA=="),
            "{d}"
        );
    }

    #[test]
    fn an_unknown_field_type_is_refused_in_plain_words() {
        let e = err(r#"{"expected":[{"name":"x","type":"GUAC_SOMETHING\n"}]}"#);
        let msg = fields(&e.expected.unwrap(), BASE).unwrap_err().to_string();
        assert!(msg.contains("can't do yet (GUAC_SOMETHING)"), "{msg}");
    }

    #[test]
    fn a_redirect_without_a_url_is_an_error() {
        let e = err(r#"{"expected":[{"name":"state","type":"REDIRECT"}]}"#);
        assert!(fields(&e.expected.unwrap(), BASE).is_err());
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
    fn a_pool_is_one_item_and_shared_views_and_use_are_read() {
        let root: Group = serde_json::from_str(
            r#"{"name":"ROOT","identifier":"ROOT","type":"ORGANIZATIONAL",
            "childConnectionGroups":[{"name":"Build pool","identifier":"9","type":"BALANCING",
              "activeConnections":3,
              "childConnections":[{"name":"b1","identifier":"5","protocol":"rdp"},
                {"name":"b2","identifier":"6","protocol":"rdp"}]}],
            "childConnections":[{"name":"Office RDP","identifier":"1","protocol":"rdp",
              "activeConnections":1,"sharingProfiles":[{"name":"Watch only","identifier":"4",
              "primaryConnectionIdentifier":"1"}]}]}"#,
        )
        .unwrap();
        let got = flatten(&root, "postgresql");
        assert_eq!(
            got.len(),
            4,
            "the pool, then its members in a folder of its name"
        );
        let office = &got[0];
        assert_eq!((office.active, office.pool), (Some(1), None));
        assert_eq!(office.shared_views, vec!["Watch only".to_string()]);
        let pool = &got[1];
        assert_eq!(
            (pool.name.as_str(), pool.id.as_str(), pool.active, pool.pool),
            ("Build pool", "9", Some(3), Some(2))
        );
        assert_eq!(pool.protocol, Protocol::Rdp);
        assert!(pool.groups.is_empty());
    }

    #[test]
    fn odd_counts_and_names_read_as_unknown_not_as_a_broken_list() {
        let root: Group = serde_json::from_str(
            r#"{"name":"ROOT","childConnectionGroups":[
              {"name":"Empty pool","identifier":"7","type":"BALANCING","activeConnections":null},
              {"name":"No id pool","identifier":"","type":"BALANCING"}],
            "childConnections":[
              {"name":"A","identifier":"1","protocol":"rdp","activeConnections":-2,
               "sharingProfiles":[{"identifier":"4"},{"name":null},{"name":"  "}]},
              {"name":"B","identifier":"2","protocol":"vnc","activeConnections":1.5},
              {"name":"C","identifier":"3","protocol":"ssh","activeConnections":"x"},
              {"identifier":"5","protocol":"rdp"},
              {"name":"No id","identifier":"","protocol":"rdp"}]}"#,
        )
        .unwrap();
        let got = flatten(&root, "postgresql");
        let names: Vec<_> = got.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C", "5", "Empty pool"]);
        assert!(got.iter().all(|c| c.active.is_none()));
        assert_eq!(got[0].shared_views, ["Shared view"; 3]);
        let pool = &got[4];
        assert_eq!(
            pool.pool,
            Some(0),
            "a pool with no members has none to pick"
        );
        assert_eq!(pool.protocol, Protocol::Other(String::new()));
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
