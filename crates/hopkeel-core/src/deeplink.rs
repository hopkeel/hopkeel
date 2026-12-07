//! `hopkeel://` links (M3-R22): untrusted input, parsed here and nowhere else. At most 4 KiB, and
//! only `join` (an invite), `pair` and `connect/<vault id>/<host id>`; everything else is refused
//! whole. A parsed link only names a screen to open, prefilled: it never acts by itself.
use crate::invite::{parse_join_query, InviteText};
use crate::model::EntityId;
use crate::sync::transport::RemoteUrl;
use crate::{CoreError, Result};

/// The longest link accepted.
pub const MAX_LINK: usize = 4096;

pub enum DeepLink {
    /// Opens Join team vault, prefilled (secret: it carries the code).
    Join(InviteText),
    /// Opens Pair this device with where to clone the personal vault (M3-R15): `url`, and an
    /// https server's CA certificate fingerprint. Never a code or a device fingerprint.
    Pair { url: String, ca: Option<String> },
    /// Opens the connect confirm for this host in this vault, if both match an open vault.
    Connect { vault: EntityId, host: EntityId },
}

fn refuse(why: &str) -> CoreError {
    CoreError::InvalidInput(format!("link refused: {why}"))
}

pub fn parse(url: &str) -> Result<DeepLink> {
    if url.len() > MAX_LINK {
        return Err(refuse("longer than 4 KiB"));
    }
    let rest = url
        .strip_prefix("hopkeel://")
        .ok_or_else(|| refuse("not a hopkeel:// link"))?;
    if let Some(path) = rest.strip_prefix("connect/") {
        // Exactly `<ULID>/<ULID>`: no query, fragment, empty, extra or trailing segment.
        let segs: Vec<&str> = path.split('/').collect();
        let [v, h] = segs.as_slice() else {
            return Err(refuse(
                "a connect link is hopkeel://connect/<vault id>/<host id>",
            ));
        };
        let id = |s: &str| {
            s.parse::<EntityId>()
                .map_err(|_| refuse("a connect link names a vault id and a host id"))
        };
        return Ok(DeepLink::Connect {
            vault: id(v)?,
            host: id(h)?,
        });
    }
    if rest.contains('#') {
        return Err(refuse("a fragment"));
    }
    let (action, q) = rest
        .split_once('?')
        .ok_or_else(|| refuse("unknown action"))?;
    // Exactly the action: `join/`, `join///` or `pair/` are refused like any other.
    match action {
        "join" => Ok(DeepLink::Join(parse_join_query(q)?)),
        "pair" => {
            let p = crate::invite::query(q, &["v", "url", "ca"])?;
            let get = |k: &str| p.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
            if get("v").as_deref() != Some("1") {
                return Err(refuse("this pair link is for a newer version of Hopkeel"));
            }
            let url = get("url").ok_or_else(|| refuse("a pair link names the vault's url"))?;
            if matches!(RemoteUrl::parse(&url)?, RemoteUrl::Local(_)) {
                return Err(refuse(
                    "a pair link's url is an ssh or https repository address",
                ));
            }
            let ca = get("ca");
            let fp_ok = |f: &str| {
                f.strip_prefix("SHA256:").is_some_and(|b| {
                    b.len() == 43
                        && b.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
                })
            };
            if ca.as_deref().is_some_and(|c| !fp_ok(c)) {
                return Err(refuse("a pair link's ca is a SHA256: fingerprint"));
            }
            Ok(DeepLink::Pair { url, ca })
        }
        _ => Err(refuse("unknown action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invite::{invite_text, InviteCode};
    use secrecy::ExposeSecret;

    const FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const PAIR: &str = "hopkeel://pair?v=1&url=ssh%3A%2F%2Fgit%40git.example.com%2Fme.git";

    #[test]
    fn deep_link_only_opens_join_pair_or_connect_confirm() {
        let code = InviteCode::generate();
        let join = invite_text("ssh://git@git.example.com/team.git", None, FP, &code);
        assert!(matches!(parse(join.expose_secret()), Ok(DeepLink::Join(t)) if t.admin_fp == FP));
        assert!(matches!(
            parse(PAIR),
            Ok(DeepLink::Pair { url, ca: None }) if url == "ssh://git@git.example.com/me.git"
        ));
        let with_ca = format!("{PAIR}&ca=SHA256%3A{}", "A".repeat(43));
        assert!(
            matches!(parse(&with_ca), Ok(DeepLink::Pair { ca: Some(c), .. }) if c == format!("SHA256:{}", "A".repeat(43)))
        );
        let (v, h) = (EntityId::new(), EntityId::new());
        assert!(matches!(
            parse(&format!("hopkeel://connect/{v}/{h}")),
            Ok(DeepLink::Connect { vault, host }) if vault == v && host == h
        ));
        for bad in [
            "hopkeel://run?cmd=ls".to_string(),
            "hopkeel://open?x=1".into(),
            "hopkeel://join".into(),
            "https://join?v=1".into(),
            "hopkeel://pair?code=K7F4QX".into(),
            format!("{PAIR}&code=K7F4QX"),
            format!("{PAIR}&run=1"),
            format!("{PAIR}&ca=MD5%3Aab"),
            PAIR.replace("v=1", "v=2"),
            "hopkeel://pair?v=1&url=%2Ftmp%2Fvault".into(),
            "hopkeel://pair?v=1".into(),
            PAIR.replace("pair?", "pair/?"),
            "hopkeel://join///?v=1".into(),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn oversized_or_unknown_links_are_dropped() {
        let long = format!("{PAIR}{}", "&".repeat(MAX_LINK));
        assert!(parse(&long).is_err());
        let (v, h) = (EntityId::new(), EntityId::new());
        let big = format!("hopkeel://connect/{v}/{h}");
        assert!(parse(&format!("{big}{}", " ".repeat(MAX_LINK))).is_err());
        assert!(parse("hopkeel://delete?all=1").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn connect_link_resolves_only_existing_hosts_and_refuses_query_fragment_or_extra_segments() {
        let (v, h) = (EntityId::new(), EntityId::new());
        let ok = format!("hopkeel://connect/{v}/{h}");
        assert!(parse(&ok).is_ok());
        for bad in [
            format!("{ok}?user=root"),
            format!("{ok}#x"),
            format!("{ok}/"),
            format!("{ok}/extra"),
            format!("hopkeel://connect/{v}"),
            format!("hopkeel://connect/{v}/"),
            format!("hopkeel://connect//{h}"),
            format!("hopkeel://connect/{v}//{h}"),
            format!("hopkeel://connect/{v}/{h}x"),
            format!("hopkeel://connect/{v}/not-a-ulid-at-all-xxxxxxxx"),
            format!("hopkeel://connect/{v}/{h}%20"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }
}
