# :icon[authorization] Authorizations :toolbar

## OAuth2 Client Flow Authorization

When authorizing using OAuth2 Client Flow, a call is made to the specified Access Token URL with the Client ID and Secret to receive a token. Optionally, you can specify a Scope.  When associating an OAuth2 Client Authorization parameter, Apicize will automatically retrieve the token, and reuse it until either it expires, or you click on "CLEAR ANY CACHED TOKEN" in the Authorization's configuration.

You can optionally specify a [Certificate](help:workspace/certificates) and/or [Proxy](help:workspace/proxies) to use when retrieving a token. If you specify these settings for the Authorization, they do not automatically apply to [Requests](help:workspace/requests) or [Request Groups](help:workspace/groups), you must configure those separately.

If **Use Certificate and Proxy for Key Validation** is checked, the selected Certificate and/or Proxy are also used when retrieving the issuer's public keys to verify the token's signature (see [Viewing the Token](#viewing-the-token) below).  By default, public keys are retrieved without a certificate or proxy.

You can use handlebars syntax (i.e. `{{foo}}`) to inject values that are defined *before* the authorization is triggered.

:image[authorization/oauth2-client.webp]

## Viewing the Token

When a token has been retrieved and cached, it is displayed in a panel to the right of the Authorization's configuration.  If the token is a JWT, it is decoded and displayed similar to [jwt.io](https://jwt.io):

:image[authorization/oauth2-token.webp]

* **Encoded**: The raw token, with its header, payload and signature segments highlighted (click :icon[copy] to copy the token)
* **Header**: The decoded JWT header
* **Payload**: The decoded JWT claims (click :icon[copy] to copy the payload)
* **Time Claims**: Issued At (`iat`), Not Before (`nbf`), Expires (`exp`) and Authenticated At (`auth_time`) claims shown as local dates, flagged if expired or not yet valid
* **Signature**: Whether the token's signature is verified, invalid or could not be verified

:image[authorization/oauth2-token-verify.webp]

The signature is checked independently of claims; an expired token with a valid signature is reported as verified.  For tokens signed with a public key (RS, PS, ES and EdDSA algorithms), Apicize retrieves the issuer's public keys using the token's `iss` claim (via `/.well-known/openid-configuration`, falling back to `/.well-known/jwks.json`).  If the signature cannot be verified automatically, a **Verify Signature** field is shown where you can enter a PEM public key, JWK or JWK set, or for HMAC (HS) tokens, the secret.  The key you enter is not saved.

Tokens that are not JWTs (opaque tokens) are displayed without decoding.


### See Also

* [**Authorizations**](help:workspace/authorizations)
* [**Certificates**](help:workspace/certificates)
* [**Proxies**](help:workspace/proxies)

