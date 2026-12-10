//! `plow verify-signature`: install.sh's check, on a Mac, of a release file
//! (`SHA256SUMS`) against its minisign signature beside it. A Mac has no
//! tool for minisign's signatures, so install.sh asks the release's own
//! plow, once codesign and Gatekeeper vouch that Plow signed it.

use std::path::Path;

use minisign_verify::{PublicKey, Signature};

use crate::cli::VerifyArgs;
use crate::failure::{BAD_SIGNATURE, Failure};
use crate::output;

pub fn run(args: &VerifyArgs, pretty: bool) -> Result<(), Failure> {
    let refused =
        |why: String| Failure::new(BAD_SIGNATURE, format!("{} {why}", args.file.display()));
    let read = |path: &Path| {
        std::fs::read(path).map_err(|err| refused(format!("could not be read: {err}")))
    };
    let mut signature = args.file.clone().into_os_string();
    signature.push(".minisig");
    check(
        &args.key,
        "plow",
        &args.tag,
        &read(&args.file)?,
        &read(Path::new(&signature))?,
    )
    .map_err(refused)?;
    output::print_json(&serde_json::json!({ "verified": args.file }), pretty);
    Ok(())
}

/// Why `signature`, a `.minisig` file, does not sign `bytes` with `key` as
/// `program`'s release `tag`. Its trusted comment, which the signature
/// covers, must be exactly `<program> <tag>`: the key signs latch's and
/// plow's releases, and none may pass for another.
pub fn check(
    key: &str,
    program: &str,
    tag: &str,
    bytes: &[u8],
    signature: &[u8],
) -> Result<(), String> {
    let key = PublicKey::from_base64(key).map_err(|_| format!("has no key: {key} is not one"))?;
    let signature = std::str::from_utf8(signature)
        .ok()
        .and_then(|text| Signature::decode(text).ok())
        .ok_or("has a signature that cannot be read")?;
    key.verify(bytes, &signature, false)
        .map_err(|_| "is not signed with the release key")?;
    let comment = signature.trusted_comment();
    if comment != format!("{program} {tag}") {
        return Err(format!("is signed for {comment:?}, not {program} {tag}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_release_asked_for_signed_with_the_key_passes() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let other = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let sign = |pair: &minisign::KeyPair, comment: &str| {
            minisign::sign(
                Some(&pair.pk),
                &pair.sk,
                &b"sums\n"[..],
                Some(comment),
                None,
            )
            .unwrap()
            .to_string()
        };
        let key = pair.pk.to_base64();
        let tag = "plow-v0.1.0-7";
        let passes = |signature: String| check(&key, "plow", tag, b"sums\n", signature.as_bytes());
        assert_eq!(passes(sign(&pair, "plow plow-v0.1.0-7")), Ok(()));
        for comment in [
            "latch plow-v0.1.0-7",
            "plow plow-v0.1.0-6",
            "latch v0.1.0-183",
        ] {
            let refused = passes(sign(&pair, comment)).unwrap_err();
            assert!(refused.contains(comment), "{refused}");
        }
        assert!(passes(sign(&other, "plow plow-v0.1.0-7")).is_err());
        assert!(
            check(
                &key,
                "plow",
                tag,
                b"other\n",
                sign(&pair, "plow plow-v0.1.0-7").as_bytes()
            )
            .is_err()
        );
    }
}
