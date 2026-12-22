//! Signed tokens from the sign-in proxy: their shape, their signature and their claims.
//!
//! Only RS256 (2048 to 8192 bits) and ES256 are taken. The key decides the algorithm and the
//! token's `alg` must agree; `none`, HMAC and `crit` are refused, and so are tokens over
//! [`MAX_TOKEN`], padding, characters outside base64url and a header or claims object that
//! names a field twice.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{
    ECDSA_P256_SHA256_FIXED, RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents, UnparsedPublicKey,
};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value};

/// The longest token the hub reads, in bytes.
pub(crate) const MAX_TOKEN: usize = 8 * 1024;
/// The clock difference allowed for `exp`, `nbf` and `iat`, in seconds.
pub(crate) const LEEWAY: i64 = 60;
/// The most keys one key set may hold.
pub(crate) const MAX_KEYS: usize = 32;

/// Why a token from the proxy opened no session, as `GET /api/account` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    Expired,
    NotYetValid,
    WrongIssuer,
    WrongAudience,
    Algorithm,
    UnknownKey,
    BadSignature,
    KeysUnavailable,
    Malformed,
    NotInvited,
    NeedsLink,
    Removed,
    NotSetUp,
    EmailNotVerified,
}

impl Reason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Expired => "expired",
            Self::NotYetValid => "not_yet_valid",
            Self::WrongIssuer => "wrong_issuer",
            Self::WrongAudience => "wrong_audience",
            Self::Algorithm => "algorithm",
            Self::UnknownKey => "unknown_key",
            Self::BadSignature => "bad_signature",
            Self::KeysUnavailable => "keys_unavailable",
            Self::Malformed => "malformed",
            Self::NotInvited => "not_invited",
            Self::NeedsLink => "needs_link",
            Self::Removed => "removed",
            Self::NotSetUp => "not_set_up",
            Self::EmailNotVerified => "email_not_verified",
        }
    }

    /// One sentence for the operator: what the reason means and which side to fix.
    pub(crate) fn sentence(self) -> &'static str {
        match self {
            Self::Expired => "The token has expired. The proxy signs the person in again.",
            Self::NotYetValid => {
                "The token is not valid yet. Check the clocks of the hub and the proxy."
            }
            Self::WrongIssuer => "The token's issuer is not the one in sign-in-proxy.json.",
            Self::WrongAudience => "The token is not for the audience in sign-in-proxy.json.",
            Self::Algorithm => {
                "The token uses an algorithm the hub refuses. Use RS256 or ES256 keys."
            }
            Self::UnknownKey => "The token was signed with a key the key address does not list.",
            Self::BadSignature => "The token's signature does not match its key.",
            Self::KeysUnavailable => {
                "The hub could not read the proxy's keys for an hour or more. Check keys_url and the network."
            }
            Self::Malformed => {
                "The token is not a signed token the hub reads, or lacks a subject or a verified email."
            }
            Self::NotInvited => {
                "Nobody invited this person and no rule in new_people matches them."
            }
            Self::NeedsLink => {
                "This account must be linked by its owner with their password, or by the operator with sign-in-proxy link."
            }
            Self::Removed => {
                "This person was removed from the team. An administrator can invite their email again."
            }
            Self::NotSetUp => {
                "This hub has no administrator yet. Set one up on the hub's machine first, with tether-hub admin init."
            }
            Self::EmailNotVerified => {
                "The admin rule for this email needs a token that says email_verified: true. If the provider verifies every address but does not send that, set provider_verifies_email to true in sign-in-proxy.json."
            }
        }
    }
}

/// The algorithm a token names and a key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Algorithm {
    Rs256,
    Es256,
}

/// A public key from the proxy's key set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Key {
    pub(crate) id: Option<String>,
    material: Material,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Material {
    Rsa {
        n: Vec<u8>,
        e: Vec<u8>,
    },
    /// An uncompressed P-256 point: 0x04, x and y.
    Ec(Vec<u8>),
}

impl Key {
    pub(crate) fn algorithm(&self) -> Algorithm {
        match self.material {
            Material::Rsa { .. } => Algorithm::Rs256,
            Material::Ec(_) => Algorithm::Es256,
        }
    }

    fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        match &self.material {
            Material::Rsa { n, e } => RsaPublicKeyComponents { n, e }
                .verify(&RSA_PKCS1_2048_8192_SHA256, message, signature)
                .is_ok(),
            Material::Ec(point) => {
                signature.len() == 64
                    && UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
                        .verify(message, signature)
                        .is_ok()
            }
        }
    }
}

/// Reads a JSON Web Key Set: `{"keys": [...]}` with at most [`MAX_KEYS`] entries. Keys of
/// another type, curve or use are left out; a key that claims to be RSA or P-256 but is not
/// readable, or two keys with one id, make the whole set unusable.
pub(crate) fn key_set(bytes: &[u8]) -> Result<Vec<Key>, &'static str> {
    let set: Value = serde_json::from_slice(bytes).map_err(|_| "the answer is not JSON")?;
    let entries = set
        .get("keys")
        .and_then(Value::as_array)
        .ok_or("the answer has no list of keys")?;
    if entries.len() > MAX_KEYS {
        return Err("the answer lists more than 32 keys");
    }
    let mut keys: Vec<Key> = Vec::new();
    for entry in entries {
        let Some(key) = jwk(entry)? else { continue };
        if key.id.is_some() && keys.iter().any(|other| other.id == key.id) {
            return Err("two keys have the same id");
        }
        keys.push(key);
    }
    Ok(keys)
}

fn jwk(entry: &Value) -> Result<Option<Key>, &'static str> {
    const UNREADABLE: &str = "a key cannot be read";
    let text = |name: &str| entry.get(name).and_then(Value::as_str);
    let bytes = |name: &str| -> Result<Vec<u8>, &'static str> {
        let value = text(name).ok_or(UNREADABLE)?;
        decode(value).ok_or(UNREADABLE)
    };
    if text("use").is_some_and(|usage| usage != "sig") {
        return Ok(None);
    }
    let id = match entry.get("kid") {
        None => None,
        Some(Value::String(id)) if !id.is_empty() && id.len() <= 256 => Some(id.clone()),
        Some(_) => return Err(UNREADABLE),
    };
    let material = match text("kty") {
        Some("RSA") => {
            if text("alg").is_some_and(|alg| alg != "RS256") {
                return Ok(None);
            }
            let mut n = bytes("n")?;
            let e = bytes("e")?;
            while n.first() == Some(&0) {
                n.remove(0);
            }
            // ring takes 2048 to 8192 bits; refuse others here, so that the key is not offered.
            if !(256..=1024).contains(&n.len()) || e.is_empty() || e.len() > 4 {
                return Ok(None);
            }
            Material::Rsa { n, e }
        }
        Some("EC") => {
            if text("crv") != Some("P-256") || text("alg").is_some_and(|alg| alg != "ES256") {
                return Ok(None);
            }
            let (x, y) = (bytes("x")?, bytes("y")?);
            if x.len() != 32 || y.len() != 32 {
                return Err(UNREADABLE);
            }
            let mut point = vec![4];
            point.extend(x);
            point.extend(y);
            Material::Ec(point)
        }
        _ => return Ok(None),
    };
    Ok(Some(Key { id, material }))
}

/// Base64url without padding, and nothing else.
fn decode(text: &str) -> Option<Vec<u8>> {
    if text.is_empty()
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return None;
    }
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// A token whose shape has been checked, before its signature.
pub(crate) struct Parsed<'a> {
    signed: &'a str,
    signature: Vec<u8>,
    pub(crate) algorithm: Algorithm,
    pub(crate) key_id: Option<String>,
    claims: Map<String, Value>,
}

/// Whether `text` has the shape of a signed token: three base64url parts.
pub(crate) fn looks_signed(text: &str) -> bool {
    text.len() <= MAX_TOKEN
        && text.split('.').count() == 3
        && text.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
}

/// Checks the token's shape and header.
pub(crate) fn parse(token: &str) -> Result<Parsed<'_>, Reason> {
    if !looks_signed(token) {
        return Err(Reason::Malformed);
    }
    let mut parts = token.split('.');
    let (Some(header), Some(claims), Some(signature)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(Reason::Malformed);
    };
    let header = object(&decode(header).ok_or(Reason::Malformed)?)?;
    let claims = object(&decode(claims).ok_or(Reason::Malformed)?)?;
    let signature = decode(signature).ok_or(Reason::Malformed)?;
    if header.contains_key("crit") {
        return Err(Reason::Malformed);
    }
    let algorithm = match header.get("alg").and_then(Value::as_str) {
        Some("RS256") => Algorithm::Rs256,
        Some("ES256") => Algorithm::Es256,
        Some(_) => return Err(Reason::Algorithm),
        None => return Err(Reason::Malformed),
    };
    let key_id = match header.get("kid") {
        None => None,
        Some(Value::String(id)) if !id.is_empty() && id.len() <= 256 => Some(id.clone()),
        Some(_) => return Err(Reason::Malformed),
    };
    let signed = &token[..token.rfind('.').unwrap_or(0)];
    Ok(Parsed {
        signed,
        signature,
        algorithm,
        key_id,
        claims,
    })
}

/// A JSON object that names no field twice.
fn object(bytes: &[u8]) -> Result<Map<String, Value>, Reason> {
    struct Unique;
    impl<'de> Visitor<'de> for Unique {
        type Value = Map<String, Value>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut map = Map::new();
            while let Some(name) = access.next_key::<String>()? {
                if map.contains_key(&name) {
                    return Err(serde::de::Error::custom("a field is repeated"));
                }
                let value: Value = access.next_value()?;
                map.insert(name, value);
            }
            Ok(map)
        }
    }
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    let map = reader
        .deserialize_map(Unique)
        .map_err(|_| Reason::Malformed)?;
    reader.end().map_err(|_| Reason::Malformed)?;
    Ok(map)
}

/// Whose a token is, once its signature and claims hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) issuer: String,
    pub(crate) subject: String,
    /// Lowercase.
    pub(crate) email: String,
    /// Whether the token says `email_verified: true`; without the claim it is not known.
    pub(crate) email_verified: bool,
    pub(crate) name: Option<String>,
    pub(crate) expires: i64,
    pub(crate) claims: Map<String, Value>,
}

/// What a token's claims must hold.
pub(crate) struct Expected<'a> {
    pub(crate) issuer: &'a str,
    pub(crate) audience: &'a str,
}

impl Parsed<'_> {
    /// The issuer and subject the token claims, before any check. Only for the mark that this
    /// person signed out in this browser, which nobody gains anything from forging.
    pub(crate) fn claimed(&self) -> Option<(&str, &str)> {
        Some((
            self.claims.get("iss")?.as_str()?,
            self.claims.get("sub")?.as_str()?,
        ))
    }

    /// Checks the signature with the keys of the set that fit: the one with the token's key id,
    /// or with none named, every key of the token's algorithm.
    pub(crate) fn verify(&self, keys: &[Key]) -> Result<(), Reason> {
        let candidates: Vec<&Key> = match &self.key_id {
            Some(id) => {
                let key = keys
                    .iter()
                    .find(|key| key.id.as_ref() == Some(id))
                    .ok_or(Reason::UnknownKey)?;
                if key.algorithm() != self.algorithm {
                    return Err(Reason::Algorithm);
                }
                vec![key]
            }
            None => keys
                .iter()
                .filter(|key| key.algorithm() == self.algorithm)
                .collect(),
        };
        if candidates.is_empty() {
            return Err(Reason::UnknownKey);
        }
        if candidates
            .iter()
            .any(|key| key.verifies(self.signed.as_bytes(), &self.signature))
        {
            Ok(())
        } else {
            Err(Reason::BadSignature)
        }
    }

    /// Checks the claims, after the signature, at `time` (seconds since 1970).
    pub(crate) fn identity(self, expected: &Expected<'_>, time: i64) -> Result<Identity, Reason> {
        let claims = self.claims;
        if claims.get("iss").and_then(Value::as_str) != Some(expected.issuer) {
            return Err(Reason::WrongIssuer);
        }
        let audience = match claims.get("aud") {
            Some(Value::String(one)) => one == expected.audience,
            Some(Value::Array(many)) => many
                .iter()
                .any(|one| one.as_str() == Some(expected.audience)),
            _ => false,
        };
        if !audience {
            return Err(Reason::WrongAudience);
        }
        let seconds = |name: &str| -> Result<Option<i64>, Reason> {
            match claims.get(name) {
                None => Ok(None),
                Some(Value::Number(number)) => number
                    .as_i64()
                    .or_else(|| {
                        number
                            .as_f64()
                            .filter(|value| value.is_finite() && value.abs() < 1e15)
                            .map(|value| value.floor() as i64)
                    })
                    .map(Some)
                    .ok_or(Reason::Malformed),
                Some(_) => Err(Reason::Malformed),
            }
        };
        let expires = seconds("exp")?.ok_or(Reason::Malformed)?;
        if time > expires.saturating_add(LEEWAY) {
            return Err(Reason::Expired);
        }
        let not_before = seconds("nbf")?;
        let issued = seconds("iat")?;
        if [not_before, issued]
            .into_iter()
            .flatten()
            .any(|at| at > time.saturating_add(LEEWAY))
        {
            return Err(Reason::NotYetValid);
        }
        let subject = claims
            .get("sub")
            .and_then(Value::as_str)
            .filter(|sub| {
                (1..=120).contains(&sub.chars().count()) && !sub.chars().any(char::is_control)
            })
            .ok_or(Reason::Malformed)?
            .to_owned();
        // Without the claim a member's first sign-in relies on the provider having checked the
        // address (docs/fleet-security.md); an `admin` rule does not. Some providers send the
        // string "true".
        let email_verified = match claims.get("email_verified") {
            None => false,
            Some(Value::Bool(true)) => true,
            Some(Value::String(text)) if text == "true" => true,
            _ => return Err(Reason::Malformed),
        };
        let email = claims
            .get("email")
            .and_then(Value::as_str)
            .and_then(super::email)
            .ok_or(Reason::Malformed)?;
        let name = claims
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| {
                !name.is_empty()
                    && name.chars().count() <= 60
                    && !name.chars().any(char::is_control)
            })
            .map(str::to_owned);
        Ok(Identity {
            issuer: expected.issuer.to_owned(),
            subject,
            email,
            email_verified,
            name,
            expires,
            claims,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
    use serde_json::json;

    /// A signing key made in the test, with its public half as a key set entry.
    pub(crate) struct Signer {
        pair: EcdsaKeyPair,
        pub(crate) id: String,
    }

    impl Signer {
        pub(crate) fn new(id: &str) -> Self {
            let random = SystemRandom::new();
            let document =
                EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).unwrap();
            let pair = EcdsaKeyPair::from_pkcs8(
                &ECDSA_P256_SHA256_FIXED_SIGNING,
                document.as_ref(),
                &random,
            )
            .unwrap();
            Self {
                pair,
                id: id.to_owned(),
            }
        }

        pub(crate) fn jwk(&self) -> Value {
            let point = self.pair.public_key().as_ref();
            json!({"kty":"EC","crv":"P-256","kid":self.id,"use":"sig",
                "x":URL_SAFE_NO_PAD.encode(&point[1..33]),"y":URL_SAFE_NO_PAD.encode(&point[33..])})
        }

        pub(crate) fn sign_raw(&self, header: &str, claims: &str) -> String {
            let signed = format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(header),
                URL_SAFE_NO_PAD.encode(claims)
            );
            let signature = self
                .pair
                .sign(&SystemRandom::new(), signed.as_bytes())
                .unwrap();
            format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
        }

        pub(crate) fn sign(&self, claims: &Value) -> String {
            let header = json!({"alg":"ES256","kid":self.id,"typ":"JWT"});
            self.sign_raw(&header.to_string(), &claims.to_string())
        }
    }

    const NOW: i64 = 1_800_000_000;

    fn claims() -> Value {
        json!({"iss":"https://sso.example.com","aud":"fleet","sub":"person-1",
            "email":"Someone@Example.com","exp":NOW + 300,"iat":NOW,"name":"Someone"})
    }

    fn expected() -> Expected<'static> {
        Expected {
            issuer: "https://sso.example.com",
            audience: "fleet",
        }
    }

    fn check(signer: &Signer, token: &str) -> Result<Identity, Reason> {
        let parsed = parse(token)?;
        parsed.verify(&key_set(json!({"keys":[signer.jwk()]}).to_string().as_bytes()).unwrap())?;
        parsed.identity(&expected(), NOW)
    }

    #[test]
    fn takes_a_good_token_and_says_whose_it_is() {
        let signer = Signer::new("one");
        let identity = check(&signer, &signer.sign(&claims())).unwrap();
        assert_eq!(identity.subject, "person-1");
        assert_eq!(identity.email, "someone@example.com");
        assert_eq!(identity.name.as_deref(), Some("Someone"));
        assert_eq!(identity.expires, NOW + 300);
        let mut many = claims();
        many["aud"] = json!(["other", "fleet"]);
        check(&signer, &signer.sign(&many)).unwrap();
        for verified in [json!(true), json!("true")] {
            let mut claims = claims();
            claims["email_verified"] = verified;
            assert!(
                check(&signer, &signer.sign(&claims))
                    .unwrap()
                    .email_verified
            );
        }
        assert!(!identity.email_verified, "the token did not say so");
    }

    #[test]
    fn refuses_each_bad_claim_with_its_reason() {
        let signer = Signer::new("one");
        let cases: Vec<(&str, Value, Reason)> = vec![
            (
                "iss",
                json!("https://other.example.com"),
                Reason::WrongIssuer,
            ),
            (
                "iss",
                json!("https://sso.example.com/"),
                Reason::WrongIssuer,
            ),
            ("aud", json!("fleet2"), Reason::WrongAudience),
            ("aud", json!(["a", "b"]), Reason::WrongAudience),
            ("exp", json!(NOW - 61), Reason::Expired),
            ("exp", json!("soon"), Reason::Malformed),
            ("nbf", json!(NOW + 61), Reason::NotYetValid),
            ("iat", json!(NOW + 61), Reason::NotYetValid),
            ("sub", json!(""), Reason::Malformed),
            ("sub", json!("x".repeat(121)), Reason::Malformed),
            ("sub", json!(7), Reason::Malformed),
            ("email", json!("not an address"), Reason::Malformed),
            ("email_verified", json!(false), Reason::Malformed),
            ("email_verified", json!("false"), Reason::Malformed),
            ("email_verified", json!("yes"), Reason::Malformed),
            ("email_verified", json!(1), Reason::Malformed),
            ("email_verified", json!(null), Reason::Malformed),
        ];
        for (name, value, reason) in cases {
            let mut claims = claims();
            claims[name] = value.clone();
            assert_eq!(
                check(&signer, &signer.sign(&claims)),
                Err(reason),
                "{name} = {value}"
            );
        }
        for name in ["exp", "sub", "email", "aud", "iss"] {
            let mut claims = claims();
            claims.as_object_mut().unwrap().remove(name);
            assert!(check(&signer, &signer.sign(&claims)).is_err(), "{name}");
        }
        // Within the 60 seconds allowed for clocks.
        let mut claims = claims();
        claims["exp"] = json!(NOW - 60);
        claims["nbf"] = json!(NOW + 60);
        check(&signer, &signer.sign(&claims)).unwrap();
    }

    #[test]
    fn refuses_other_algorithms_and_odd_shapes() {
        let signer = Signer::new("one");
        let body = claims().to_string();
        for header in [
            json!({"alg":"none","kid":"one"}),
            json!({"alg":"HS256","kid":"one"}),
            json!({"alg":"RS256","kid":"one"}),
        ] {
            assert_eq!(
                check(&signer, &signer.sign_raw(&header.to_string(), &body)),
                Err(Reason::Algorithm),
                "{header}"
            );
        }
        let crit = json!({"alg":"ES256","kid":"one","crit":["exp"]}).to_string();
        assert_eq!(
            check(&signer, &signer.sign_raw(&crit, &body)),
            Err(Reason::Malformed)
        );
        let repeated = r#"{"alg":"ES256","kid":"one","alg":"ES256"}"#;
        assert_eq!(
            check(&signer, &signer.sign_raw(repeated, &body)),
            Err(Reason::Malformed)
        );
        let header = json!({"alg":"ES256","kid":"one"}).to_string();
        let twice = body.replacen('{', r#"{"sub":"someone-else","#, 1);
        assert_eq!(
            check(&signer, &signer.sign_raw(&header, &twice)),
            Err(Reason::Malformed)
        );
        let good = signer.sign(&claims());
        for bad in [
            format!("{good}="),
            good.replacen('.', "+.", 1),
            format!("{good}.x"),
            good.rsplit_once('.').unwrap().0.to_owned(),
            format!("{good}{}", "A".repeat(MAX_TOKEN)),
            format!(" {good}"),
        ] {
            assert_eq!(check(&signer, &bad).map(|_| ()), Err(Reason::Malformed));
        }
        // Another key's signature, and a changed claim.
        let other = Signer::new("one");
        assert_eq!(
            check(&signer, &other.sign(&claims())),
            Err(Reason::BadSignature)
        );
        let (head, rest) = good.split_once('.').unwrap();
        let signature = rest.split_once('.').unwrap().1;
        let mut changed = claims();
        changed["sub"] = json!("person-2");
        let forged = format!(
            "{head}.{}.{signature}",
            URL_SAFE_NO_PAD.encode(changed.to_string())
        );
        assert_eq!(check(&signer, &forged), Err(Reason::BadSignature));
        // A key id the set does not have.
        let stranger = Signer::new("two");
        assert_eq!(
            check(&signer, &stranger.sign(&claims())),
            Err(Reason::UnknownKey)
        );
    }

    #[test]
    fn reads_key_sets_within_their_limits() {
        let signer = Signer::new("one");
        let rsa_small =
            json!({"kty":"RSA","kid":"small","n":URL_SAFE_NO_PAD.encode([0xc5u8; 128]),"e":"AQAB"});
        let rsa =
            json!({"kty":"RSA","kid":"rsa","n":URL_SAFE_NO_PAD.encode([0xc5u8; 256]),"e":"AQAB"});
        let encrypting = json!({"kty":"RSA","kid":"enc","use":"enc","n":URL_SAFE_NO_PAD.encode([0xc5u8; 256]),"e":"AQAB"});
        let hmac = json!({"kty":"oct","kid":"secret","k":"c2VjcmV0"});
        let set = key_set(
            json!({"keys":[signer.jwk(), rsa_small, rsa, encrypting, hmac]})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        let ids: Vec<_> = set.iter().map(|key| key.id.as_deref().unwrap()).collect();
        assert_eq!(ids, ["one", "rsa"]);
        assert_eq!(set[1].algorithm(), Algorithm::Rs256);
        // A token naming the RSA key with ES256 does not get to pick the algorithm.
        let header = json!({"alg":"ES256","kid":"rsa"}).to_string();
        let token = signer.sign_raw(&header, &claims().to_string());
        assert_eq!(parse(&token).unwrap().verify(&set), Err(Reason::Algorithm));

        let many: Vec<Value> = (0..33).map(|n| json!({"kty":"oct","kid":n})).collect();
        assert!(key_set(json!({ "keys": many }).to_string().as_bytes()).is_err());
        let twice = json!({"keys":[signer.jwk(), signer.jwk()]}).to_string();
        assert!(key_set(twice.as_bytes()).is_err());
        assert!(key_set(b"<html>Sign in</html>").is_err());
        assert!(key_set(b"{}").is_err());
    }
}
