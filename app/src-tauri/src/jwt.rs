//! Decoding and signature verification of cached OAuth2 tokens (JWTs)
//!
//! Signature verification is performed independently of claims (exp, nbf, aud, etc.)

use std::{str::FromStr, time::Duration};

use apicize_lib::{Certificate, Proxy};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{
    Algorithm, AlgorithmFamily, DecodingKey,
    jwk::{Jwk, JwkSet},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Information about a cached token, decoded if it is a JWT
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TokenInspection {
    /// Raw token
    pub token: String,
    /// Expiration of the cached token in seconds past Unix epoch, if known
    pub expiration: Option<u64>,
    /// Decoded JWT, if the token is a JWT
    pub jwt: Option<DecodedJwt>,
    /// Reason why the token could not be decoded as a JWT
    pub decode_error: Option<String>,
}

/// Decoded JWT parts
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DecodedJwt {
    /// Decoded header JSON text
    pub header: String,
    /// Decoded payload JSON text
    pub payload: String,
    /// Encoded signature
    pub signature: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SignatureStatus {
    Valid,
    Invalid,
    Unverified,
}

/// Result of signature verification
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SignatureVerification {
    pub status: SignatureStatus,
    pub message: String,
    /// Description of where the key came from (provided key or JWKS URL)
    pub key_source: Option<String>,
}

impl SignatureVerification {
    fn unverified(message: impl Into<String>, key_source: Option<String>) -> Self {
        SignatureVerification {
            status: SignatureStatus::Unverified,
            message: message.into(),
            key_source,
        }
    }
}

fn decode_segment(segment: &str) -> Result<String, String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(segment.trim_end_matches('='))
        .map_err(|e| format!("Invalid Base64URL encoding: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("Invalid UTF-8: {e}"))
}

/// Decode a token into JWT header, payload and signature (no verification)
pub fn decode_jwt(token: &str) -> Result<DecodedJwt, String> {
    let parts: Vec<&str> = token.split('.').collect();
    match parts.len() {
        3 => {}
        5 => return Err("Token is an encrypted JWT (JWE) and cannot be decoded".to_string()),
        _ => return Err("Token is not a JWT".to_string()),
    }
    let header = decode_segment(parts[0]).map_err(|e| format!("Header: {e}"))?;
    serde_json::from_str::<Value>(&header).map_err(|e| format!("Header is not JSON: {e}"))?;
    let payload = decode_segment(parts[1]).map_err(|e| format!("Payload: {e}"))?;
    serde_json::from_str::<Value>(&payload).map_err(|e| format!("Payload is not JSON: {e}"))?;
    Ok(DecodedJwt {
        header,
        payload,
        signature: parts[2].to_string(),
    })
}

/// Build token inspection for a token
pub fn inspect_token(token: String, expiration: Option<u64>) -> TokenInspection {
    match decode_jwt(&token) {
        Ok(jwt) => TokenInspection {
            token,
            expiration,
            jwt: Some(jwt),
            decode_error: None,
        },
        Err(err) => TokenInspection {
            token,
            expiration,
            jwt: None,
            decode_error: Some(err),
        },
    }
}

/// Build decoding key(s) from text the user supplied (PEM, JWK, JWKS or HMAC secret)
fn keys_from_text(
    text: &str,
    alg: Algorithm,
    kid: Option<&str>,
    secret_base64: bool,
) -> Result<Vec<DecodingKey>, String> {
    let trimmed = text.trim();
    let family = alg.family();

    if family == AlgorithmFamily::Hmac {
        let key = if secret_base64 {
            DecodingKey::from_base64_secret(trimmed)
        } else {
            DecodingKey::from_secret(text.as_bytes())
        };
        return key
            .map(|k| vec![k])
            .map_err(|e| format!("Invalid secret: {e}"));
    }

    if trimmed.starts_with('{') {
        let value: Value =
            serde_json::from_str(trimmed).map_err(|e| format!("Invalid JWK JSON: {e}"))?;
        if value.get("keys").is_some() {
            let set: JwkSet =
                serde_json::from_value(value).map_err(|e| format!("Invalid JWK set: {e}"))?;
            return keys_from_jwk_set(&set, kid, family);
        }
        let jwk: Jwk = serde_json::from_value(value).map_err(|e| format!("Invalid JWK: {e}"))?;
        return DecodingKey::from_jwk(&jwk)
            .map(|k| vec![k])
            .map_err(|e| format!("Unable to use JWK: {e}"));
    }

    if trimmed.starts_with("-----BEGIN") {
        let bytes = trimmed.as_bytes();
        let key = match family {
            AlgorithmFamily::Rsa => DecodingKey::from_rsa_pem(bytes),
            AlgorithmFamily::Ec => DecodingKey::from_ec_pem(bytes),
            AlgorithmFamily::Ed => DecodingKey::from_ed_pem(bytes),
            AlgorithmFamily::Hmac => unreachable!(),
        };
        return key
            .map(|k| vec![k])
            .map_err(|e| format!("Unable to use PEM key: {e}"));
    }

    Err("Key must be a PEM public key, JWK or JWK set".to_string())
}

/// Select keys from a JWK set, matching on kid if specified, otherwise any key of the right family
fn keys_from_jwk_set(
    set: &JwkSet,
    kid: Option<&str>,
    family: AlgorithmFamily,
) -> Result<Vec<DecodingKey>, String> {
    if let Some(kid) = kid {
        let jwk = set
            .find(kid)
            .ok_or_else(|| format!("No key with kid \"{kid}\" found in JWK set"))?;
        return DecodingKey::from_jwk(jwk)
            .map(|k| vec![k])
            .map_err(|e| format!("Unable to use JWK \"{kid}\": {e}"));
    }
    let keys: Vec<DecodingKey> = set
        .keys
        .iter()
        .filter_map(|jwk| DecodingKey::from_jwk(jwk).ok())
        .filter(|k| k.family() == family)
        .collect();
    if keys.is_empty() {
        Err("No usable keys found in JWK set".to_string())
    } else {
        Ok(keys)
    }
}

async fn fetch_json(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Unable to retrieve {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Unable to retrieve {url}: HTTP {}",
            response.status()
        ));
    }
    let text = response
        .text()
        .await
        .map_err(|e| format!("Unable to retrieve {url}: {e}"))?;
    serde_json::from_str::<Value>(&text).map_err(|e| format!("Invalid JSON from {url}: {e}"))
}

/// Locate and retrieve the issuer's JWK set via OpenID discovery, falling back to /.well-known/jwks.json,
/// using the certificate and/or proxy if specified
async fn fetch_jwks(
    issuer: &str,
    certificate: Option<&Certificate>,
    proxy: Option<&Proxy>,
) -> Result<(String, JwkSet), String> {
    if !(issuer.starts_with("https://") || issuer.starts_with("http://")) {
        return Err(format!(
            "Issuer \"{issuer}\" is not a URL, unable to discover public keys"
        ));
    }
    let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(10));
    if let Some(certificate) = certificate {
        builder = certificate
            .append_to_builder(builder)
            .map_err(|e| format!("Unable to assign certificate: {e}"))?;
    }
    if let Some(proxy) = proxy {
        builder = proxy
            .append_to_builder(builder)
            .map_err(|e| format!("Unable to assign proxy: {e}"))?;
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    let base = issuer.trim_end_matches('/');

    let discovery_url = format!("{base}/.well-known/openid-configuration");
    let jwks_uri = match fetch_json(&client, &discovery_url).await {
        Ok(config) => config
            .get("jwks_uri")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        Err(_) => None,
    }
    .unwrap_or_else(|| format!("{base}/.well-known/jwks.json"));

    let value = fetch_json(&client, &jwks_uri).await?;
    let set: JwkSet = serde_json::from_value(value)
        .map_err(|e| format!("Invalid JWK set from {jwks_uri}: {e}"))?;
    Ok((jwks_uri, set))
}

/// Verify a token's signature only (claims such as exp/nbf/aud are not evaluated).
/// If key is not provided, the public key is discovered via the token's issuer (iss),
/// using the certificate and/or proxy if specified
pub async fn verify_signature(
    token: &str,
    key: Option<&str>,
    secret_base64: bool,
    certificate: Option<&Certificate>,
    proxy: Option<&Proxy>,
) -> SignatureVerification {
    let jwt = match decode_jwt(token) {
        Ok(jwt) => jwt,
        Err(err) => return SignatureVerification::unverified(err, None),
    };

    let header: Value = serde_json::from_str(&jwt.header).unwrap_or(Value::Null);
    let payload: Value = serde_json::from_str(&jwt.payload).unwrap_or(Value::Null);
    let alg_name = header.get("alg").and_then(|v| v.as_str()).unwrap_or("");
    let kid = header.get("kid").and_then(|v| v.as_str());

    if alg_name.eq_ignore_ascii_case("none") {
        return SignatureVerification {
            status: SignatureStatus::Invalid,
            message: "Token is unsigned (alg \"none\")".to_string(),
            key_source: None,
        };
    }
    let alg = match Algorithm::from_str(alg_name) {
        Ok(alg) => alg,
        Err(_) => {
            return SignatureVerification::unverified(
                format!("Unsupported algorithm \"{alg_name}\""),
                None,
            );
        }
    };

    let key = key.filter(|k| !k.trim().is_empty());
    let (keys, key_source) = match key {
        Some(text) => match keys_from_text(text, alg, kid, secret_base64) {
            Ok(keys) => (keys, "Provided key".to_string()),
            Err(err) => {
                return SignatureVerification::unverified(err, Some("Provided key".to_string()));
            }
        },
        None => {
            if alg.family() == AlgorithmFamily::Hmac {
                return SignatureVerification::unverified(
                    format!("{alg_name} tokens require a secret to verify"),
                    None,
                );
            }
            let Some(issuer) = payload.get("iss").and_then(|v| v.as_str()) else {
                return SignatureVerification::unverified(
                    "Token has no issuer (iss), provide a public key to verify",
                    None,
                );
            };
            match fetch_jwks(issuer, certificate, proxy).await {
                Ok((jwks_uri, set)) => match keys_from_jwk_set(&set, kid, alg.family()) {
                    Ok(keys) => (keys, jwks_uri),
                    Err(err) => return SignatureVerification::unverified(err, Some(jwks_uri)),
                },
                Err(err) => return SignatureVerification::unverified(err, None),
            }
        }
    };

    let message = match token.rfind('.') {
        Some(idx) => &token[..idx],
        None => token,
    };

    let mut last_error: Option<String> = None;
    for k in &keys {
        match jsonwebtoken::crypto::verify(&jwt.signature, message.as_bytes(), k, alg) {
            Ok(true) => {
                return SignatureVerification {
                    status: SignatureStatus::Valid,
                    message: "Signature verified".to_string(),
                    key_source: Some(key_source),
                };
            }
            Ok(false) => {}
            Err(e) => last_error = Some(e.to_string()),
        }
    }

    match last_error {
        Some(err) if keys.len() == 1 => SignatureVerification::unverified(
            format!("Unable to verify signature: {err}"),
            Some(key_source),
        ),
        _ => SignatureVerification {
            status: SignatureStatus::Invalid,
            message: "Invalid signature".to_string(),
            key_source: Some(key_source),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // HS256 token from jwt.io, signed with secret "your-256-bit-secret"
    const HS256_TOKEN: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    #[test]
    fn decodes_jwt() {
        let jwt = decode_jwt(HS256_TOKEN).unwrap();
        assert!(jwt.header.contains("HS256"));
        assert!(jwt.payload.contains("John Doe"));
    }

    #[test]
    fn rejects_opaque_token() {
        assert!(decode_jwt("abc123").is_err());
    }

    #[test]
    fn verifies_hmac_secret() {
        let result = tauri::async_runtime::block_on(verify_signature(
            HS256_TOKEN,
            Some("your-256-bit-secret"),
            false,
            None,
            None,
        ));
        assert_eq!(result.status, SignatureStatus::Valid);
    }

    #[test]
    fn rejects_wrong_hmac_secret() {
        let result = tauri::async_runtime::block_on(verify_signature(
            HS256_TOKEN,
            Some("wrong"),
            false,
            None,
            None,
        ));
        assert_eq!(result.status, SignatureStatus::Invalid);
    }

    #[test]
    fn hmac_without_secret_is_unverified() {
        let result =
            tauri::async_runtime::block_on(verify_signature(HS256_TOKEN, None, false, None, None));
        assert_eq!(result.status, SignatureStatus::Unverified);
    }

    // Test-only RSA key pair
    const RSA_PRIVATE: &str = r"-----BEGIN PRIVATE KEY-----
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDvRodg4X6/WXTP
+mWyVuvtWNYQaI4/JEhndyy03a9nloZseF9n1StGozEPukNAtsh7wiwkDx9JayQB
DfuBVvoskHepYz5LBQihkRn5ar047erK5pSnrraNt6CH7xVNcYbJQrHm5qa4LpjS
b6OF3o0yhrTEGOjbBiG10+KFKVYSN/D1JGpz+mAyxpU5z3Z84ePi4gfW1p5ajoVd
44lDPPJvxAMxkSvjeI12PqPJVRIwGttKdcN61tJ9ze8eDeh0dGef0jL6MSkhJFqF
xioeydPCuKPk4iljGB5wRYJwJVfWxGsAVQZw3W8CuFT9P7L4eemyfPz42T2P4r+e
VZBqJiZHAgMBAAECggEAYjReR+ME9GAw01N//cwzFL0LTry69StdFCoTjUAXR7q9
/TMCZUlWc61y63OVOrBKZJDzMPGL88QniM9GVHVwRG4ezsTOwleUjUtSj83BT+ZG
IXS1uoS4pD2jg2cbJSfdHCllftFXx+xICMaNJNqMtRoYgwt+Nraziz8lj2XBz8Oe
0zt68JBQvzIt+zzEKlmw4vrOTfm7z1ZHmL1IkTMm7Go7PkyGr0vobILT3p0TDlJx
LW+r005pzPBKa3YmEZHjjTRSerjEHVCeN30IaVS97ola+8DVDIP/2+QyRXgADyvX
wXGUbwG1lRhDJQvSmupH1o1OsWhpXkknsLc9zEfecQKBgQD6aQSeuTfxJ3AKR/Ri
Kpwfw9iiTBMEGDwsXJVrjVbgriO/iCAdj2oosKWnprNwzGbKEZo2Ki6pR7lHX7TI
qvFGm4EFrn6TLccRZWWooi1lCRipvJF+L7//9z2L/zrwXjeg65C5coHzk2DvFiDf
e+/u3xNdZ4tRGPh5J0dcgLFUswKBgQD0neF+OBeaM3Rqkm1F28gkqOPivvny/Uzl
ErHTyyTwvCbrlR1UzBDBsjVLr/TQ4yCqffcVXfXBcHWzfYxLXFQfBt507tpI1vA4
ZNCCCQoUlTLuU4apvbe/Ja1HayoeTwksZyzSiWL+zlOvGTYDj8F6clymEhpU8Lbc
vyG1aSU6HQKBgQCZoXTELL61pYyHwj2dPKcsleuDJ0lDadsBHIxPwBddIXmtOMb7
W9G1xSrdANl2ivFFaCdEs/yMvwRdVcqEktwUhbNS2QuvIJbRhXQpUdan9jy7ZoWc
9Y7Ga9nG2oA+mI9omx3fqPExj2oZRWpFsrQxyYsH8072ImvPaNnPVuV1IQKBgQDl
JjVDuSYbFNKctxjYVV/zP6djFQYu46yx9sZRIj8zqP5IuEJm2ldkLB4TDf0n5W0H
acMZ6BA9Kq2H/Dd9rTs8aYHhRpODop4cJgzRk8g2qeGxMtu2jPvhe1kMy04EYIO2
bdymSX9MNVpdcB+STIuxugoipFi4c1rKBd59A8eU3QKBgB26jVu3xALc6Qhj9RIl
JlYgOPavmhsEpMQVgkpDnBxcjV+Vf8ZDkGWiYCRNwJi1Sj4T1uuGLj0n10dCEMQ+
jQ9OZ1xy557vzzv21fDJKS8XfGIHW1ktr9InD5QgPTT2bBEVHfN77gmmEvGtfBuh
J8XCOc8fFwDsIzSy/AvG8AZY
-----END PRIVATE KEY-----";
    const RSA_PUBLIC: &str = r"-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA70aHYOF+v1l0z/plslbr
7VjWEGiOPyRIZ3cstN2vZ5aGbHhfZ9UrRqMxD7pDQLbIe8IsJA8fSWskAQ37gVb6
LJB3qWM+SwUIoZEZ+Wq9OO3qyuaUp662jbegh+8VTXGGyUKx5uamuC6Y0m+jhd6N
Moa0xBjo2wYhtdPihSlWEjfw9SRqc/pgMsaVOc92fOHj4uIH1taeWo6FXeOJQzzy
b8QDMZEr43iNdj6jyVUSMBrbSnXDetbSfc3vHg3odHRnn9Iy+jEpISRahcYqHsnT
wrij5OIpYxgecEWCcCVX1sRrAFUGcN1vArhU/T+y+Hnpsnz8+Nk9j+K/nlWQaiYm
RwIDAQAB
-----END PUBLIC KEY-----";

    fn rs256_token() -> String {
        let header = jsonwebtoken::Header::new(Algorithm::RS256);
        let claims = serde_json::json!({"sub": "test", "exp": 1});
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(RSA_PRIVATE.as_bytes()).unwrap();
        jsonwebtoken::encode(&header, &claims, &key).unwrap()
    }

    #[test]
    fn verifies_rsa_pem_ignoring_expired_claim() {
        let token = rs256_token();
        let result = tauri::async_runtime::block_on(verify_signature(
            &token,
            Some(RSA_PUBLIC),
            false,
            None,
            None,
        ));
        assert_eq!(result.status, SignatureStatus::Valid);
    }

    #[test]
    fn rejects_tampered_rsa_token() {
        let token = rs256_token();
        let parts: Vec<&str> = token.split('.').collect();
        let tampered_payload = URL_SAFE_NO_PAD.encode(r#"{"sub":"admin","exp":1}"#);
        let tampered = format!("{}.{}.{}", parts[0], tampered_payload, parts[2]);
        let result = tauri::async_runtime::block_on(verify_signature(
            &tampered,
            Some(RSA_PUBLIC),
            false,
            None,
            None,
        ));
        assert_eq!(result.status, SignatureStatus::Invalid);
    }
}
