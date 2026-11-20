use serde::{Deserialize, Serialize};
use ssh_key::{LineEnding, SshSig};

use super::Signer;
use crate::model::EntityId;
use crate::{CoreError, Result};

/// The sshsig namespace of manifest signatures (git's own commit signatures use `git`).
pub const NAMESPACE: &str = "hopline-change";
const BEGIN: &str = "-----BEGIN HOPLINE CHANGE-----";
const END: &str = "-----END HOPLINE CHANGE-----";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Change,
    Merge,
    Endorse,
    Anchor,
}

/// One file a change touches; `sha256` (lowercase hex) is None when the change deletes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileHash {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

// Fields are declared in sorted key order, so the signed bytes are sorted whether or not
// toml's `preserve_order` is ever switched on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub device: EntityId,
    /// The change id this one endorses; `endorse` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endorses: Option<String>,
    #[serde(rename = "file", default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileHash>,
    pub format: u32,
    pub kind: Kind,
    /// The store's change ids of this change's parents.
    pub parents: Vec<String>,
    pub person: EntityId,
    pub summary: String,
    /// Unix seconds.
    pub time: i64,
    pub vault: EntityId,
}

/// A manifest and its armored sshsig (namespace [`NAMESPACE`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub manifest: Manifest,
    pub signature: String,
}

fn table(m: &Manifest) -> toml::Table {
    #[expect(
        clippy::expect_used,
        reason = "a Manifest is plain strings, integers and arrays; it always serialises"
    )]
    toml::Table::try_from(m).expect("manifest serialises")
}

impl Manifest {
    /// The bytes the signature covers: the manifest without `signature`, keys sorted.
    pub fn signed_bytes(&self) -> Vec<u8> {
        table(self).to_string().into_bytes()
    }
}

impl Signed {
    pub fn sign(manifest: Manifest, signer: &dyn Signer) -> Result<Signed> {
        let sig = signer.sign(NAMESPACE, &manifest.signed_bytes())?;
        let signature = sig
            .to_pem(LineEnding::LF)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        Ok(Signed {
            manifest,
            signature,
        })
    }

    /// Checks the signature only: that `key` signed exactly these fields as a manifest.
    pub fn verify_signature(&self, key: &ssh_key::PublicKey) -> Result<()> {
        let bad = |e: ssh_key::Error| CoreError::Crypto(format!("bad change signature: {e}"));
        let sig = SshSig::from_pem(&self.signature).map_err(bad)?;
        key.verify(NAMESPACE, &self.manifest.signed_bytes(), &sig)
            .map_err(bad)
    }
}

/// The commit message: `summary` (one line), a blank line, then the signed manifest block.
pub fn embed(summary: &str, s: &Signed) -> String {
    let mut t = table(&s.manifest);
    t.insert("signature".into(), s.signature.clone().into());
    format!("{summary}\n\n{BEGIN}\n{t}{END}\n")
}

/// The manifest in `message`: None when it has no block. Only the LAST block counts, matched as
/// whole lines, so a summary holding the marker text cannot inject one. A block that does not
/// parse, lacks `signature` or has unknown keys is `Some(Err)`.
pub fn extract(message: &str) -> Option<Result<Signed>> {
    let lines: Vec<&str> = message.lines().collect();
    let begin = lines.iter().rposition(|l| *l == BEGIN)?;
    let body = &lines[begin + 1..];
    let parse = || -> Result<Signed> {
        let end = body
            .iter()
            .position(|l| *l == END)
            .ok_or_else(|| CoreError::Parse("unterminated change manifest".into()))?;
        let mut t: toml::Table = body[..end].join("\n").parse()?;
        let signature = match t.remove("signature") {
            Some(toml::Value::String(s)) => s,
            _ => return Err(CoreError::Parse("change manifest has no signature".into())),
        };
        Ok(Signed {
            manifest: t.try_into()?,
            signature,
        })
    };
    Some(parse())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::Signer;
    use ssh_key::rand_core::OsRng;
    use ssh_key::{Algorithm, HashAlg, PrivateKey};

    struct Key(PrivateKey);
    impl Signer for Key {
        fn person(&self) -> EntityId {
            EntityId::new()
        }
        fn device(&self) -> EntityId {
            EntityId::new()
        }
        fn public_key(&self) -> ssh_key::PublicKey {
            self.0.public_key().clone()
        }
        fn device_name(&self) -> &str {
            "test"
        }
        fn age_recipient(&self) -> age::x25519::Recipient {
            age::x25519::Identity::generate().to_public()
        }
        fn sign(&self, namespace: &str, msg: &[u8]) -> Result<ssh_key::SshSig> {
            Ok(self.0.sign(namespace, HashAlg::Sha512, msg).unwrap())
        }
    }

    fn key() -> Key {
        Key(PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap())
    }

    fn id(s: &str) -> EntityId {
        toml::Value::String(s.into()).try_into().unwrap()
    }

    fn fixed() -> Manifest {
        Manifest {
            format: 1,
            kind: Kind::Change,
            vault: id("01J00000000000000000000001"),
            person: id("01J00000000000000000000002"),
            device: id("01J00000000000000000000003"),
            time: 1_700_000_000,
            summary: "host: add prod/web".into(),
            parents: vec!["ab".repeat(20)],
            files: vec![
                FileHash {
                    path: "hosts/prod/web.toml".into(),
                    sha256: Some("cd".repeat(32)),
                },
                FileHash {
                    path: "hosts/old.toml".into(),
                    sha256: None,
                },
            ],
            endorses: None,
        }
    }

    #[test]
    fn signed_bytes_are_deterministic_and_exclude_signature() {
        let m = fixed();
        let golden = format!(
            "device = \"01J00000000000000000000003\"\n\
             format = 1\n\
             kind = \"change\"\n\
             parents = [\"{p}\"]\n\
             person = \"01J00000000000000000000002\"\n\
             summary = \"host: add prod/web\"\n\
             time = 1700000000\n\
             vault = \"01J00000000000000000000001\"\n\
             \n\
             [[file]]\n\
             path = \"hosts/prod/web.toml\"\n\
             sha256 = \"{s}\"\n\
             \n\
             [[file]]\n\
             path = \"hosts/old.toml\"\n",
            p = "ab".repeat(20),
            s = "cd".repeat(32),
        );
        assert_eq!(String::from_utf8(m.signed_bytes()).unwrap(), golden);
        assert_eq!(m.signed_bytes(), fixed().signed_bytes());
        let signed = Signed::sign(m.clone(), &key()).unwrap();
        assert!(!String::from_utf8(signed.manifest.signed_bytes())
            .unwrap()
            .contains("signature"));
        // The embedded form carries the signature; parsing it back yields the same signed bytes.
        let back = extract(&embed("s", &signed)).unwrap().unwrap();
        assert_eq!(back, signed);
        assert_eq!(back.manifest.signed_bytes(), golden.as_bytes());
        let endorse = Manifest {
            kind: Kind::Endorse,
            endorses: Some("ef".repeat(20)),
            ..fixed()
        };
        let text = String::from_utf8(endorse.signed_bytes()).unwrap();
        assert!(text.contains("endorses = \"") && text.contains("kind = \"endorse\""));
    }

    #[test]
    fn tampered_field_fails_signature() {
        let k = key();
        let signed = Signed::sign(fixed(), &k).unwrap();
        signed.verify_signature(&k.public_key()).unwrap();
        let tampers: [fn(&mut Manifest); 6] = [
            |m| m.summary.push('!'),
            |m| m.time += 1,
            |m| m.kind = Kind::Anchor,
            |m| m.files[0].sha256 = Some("00".repeat(32)),
            |m| m.files[1].sha256 = Some("00".repeat(32)),
            |m| m.parents.clear(),
        ];
        for t in tampers {
            let mut bad = signed.clone();
            t(&mut bad.manifest);
            assert!(bad.verify_signature(&k.public_key()).is_err());
        }
        assert!(
            signed.verify_signature(&key().public_key()).is_err(),
            "other key"
        );
        // A signature over the same bytes in another namespace (git's) is not a manifest signature.
        let git = k.sign("git", &fixed().signed_bytes()).unwrap();
        let cross = Signed {
            manifest: fixed(),
            signature: git.to_pem(ssh_key::LineEnding::LF).unwrap(),
        };
        assert!(cross.verify_signature(&k.public_key()).is_err());
    }

    #[test]
    fn embed_extract_round_trip_survives_summary_with_markers_in_it() {
        let k = key();
        for summary in [
            format!("host: add {BEGIN}"),
            BEGIN.to_string(),
            END.to_string(),
            format!("{END} {BEGIN}"),
        ] {
            let m = Manifest {
                summary: summary.clone(),
                ..fixed()
            };
            let signed = Signed::sign(m, &k).unwrap();
            let msg = embed(&summary, &signed);
            assert!(msg.starts_with(&format!("{summary}\n\n{BEGIN}\n")), "{msg}");
            let back = extract(&msg).unwrap().unwrap();
            assert_eq!(back, signed);
            back.verify_signature(&k.public_key()).unwrap();
        }
        // A forged block earlier in the message never wins over the last one.
        let real = Signed::sign(fixed(), &k).unwrap();
        let other = Signed::sign(
            Manifest {
                summary: "forged".into(),
                ..fixed()
            },
            &k,
        )
        .unwrap();
        let fake = embed("x", &other);
        let msg = embed(&fake, &real);
        assert_eq!(extract(&msg).unwrap().unwrap(), real);

        assert!(extract("host: add web").is_none());
        assert!(extract(&format!("x\n\n{BEGIN}\nformat = 1\n"))
            .unwrap()
            .is_err());
        let unknown = embed("x", &real).replace("format = 1\n", "format = 1\nextra = 2\n");
        assert!(extract(&unknown).unwrap().is_err(), "unknown key");
        let unknown_file = embed("x", &real).replace(
            "path = \"hosts/old.toml\"\n",
            "path = \"hosts/old.toml\"\nmode = 1\n",
        );
        assert!(extract(&unknown_file).unwrap().is_err(), "unknown file key");
        let unsigned = embed("x", &real).replace("signature", "sig");
        assert!(extract(&unsigned).unwrap().is_err(), "no signature");
        assert!(extract(&format!("x\n\n{BEGIN}\nnot toml [\n{END}\n"))
            .unwrap()
            .is_err());
    }
}
