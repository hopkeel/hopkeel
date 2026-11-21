//! `hopkeel://` links (M3-R22): untrusted input, parsed here and nowhere else. At most 4 KiB, and
//! only `join` (an invite), `pair` and `connect/<vault id>/<host id>`; everything else is refused
//! whole. A parsed link only names a screen to open, prefilled: it never acts by itself.
use crate::invite::{parse_join_query, InviteText};
use crate::model::EntityId;
use crate::{CoreError, Result};

/// The longest link accepted.
pub const MAX_LINK: usize = 4096;
const PAIR_CODE: usize = 6;

pub enum DeepLink {
    /// Opens Join team vault, prefilled (secret: it carries the code).
    Join(InviteText),
    /// Opens pairing with the code typed in (M3-R15; Task 15 builds the screen).
    Pair { code: String },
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
            let p = crate::invite::query(q, &["code"])?;
            let code = p[0].1.replace([' ', '-'], "").to_ascii_uppercase();
            let ok = code.len() == PAIR_CODE
                && code
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b));
            if !ok {
                return Err(refuse("a pairing code is 6 letters and digits"));
            }
            Ok(DeepLink::Pair { code })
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

    #[test]
    fn deep_link_only_opens_join_pair_or_connect_confirm() {
        let code = InviteCode::generate();
        let join = invite_text("ssh://git@git.example.com/team.git", None, FP, &code);
        assert!(matches!(parse(join.expose_secret()), Ok(DeepLink::Join(t)) if t.admin_fp == FP));
        assert!(
            matches!(parse("hopkeel://pair?code=K7F-4QX"), Ok(DeepLink::Pair { code }) if code == "K7F4QX")
        );
        let (v, h) = (EntityId::new(), EntityId::new());
        assert!(matches!(
            parse(&format!("hopkeel://connect/{v}/{h}")),
            Ok(DeepLink::Connect { vault, host }) if vault == v && host == h
        ));
        for bad in [
            "hopkeel://run?cmd=ls",
            "hopkeel://open?x=1",
            "hopkeel://join",
            "https://join?v=1",
            "hopkeel://pair?code=K7F4QX&run=1",
            "hopkeel://pair?code=K7F4Q",
            "hopkeel://pair/?code=K7F4QX",
            "hopkeel://join///?v=1",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn oversized_or_unknown_links_are_dropped() {
        let long = format!("hopkeel://pair?code=K7F4QX{}", "&".repeat(MAX_LINK));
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
