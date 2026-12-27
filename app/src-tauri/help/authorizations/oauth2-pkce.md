# :icon[authorization] Authorizations :toolbar

## OAuth2 PKCE Flow Authorization

When authorizing using OAuth2 PKCE Flow, a browser window is displayed for the Authorization URL.  Once the user 
successfully enters in their credentials and other two-factor authentication information (when applicable),
Apicize can use that result to retrieve access and refresh tokens using the specified Access Token URL with the Client ID and Secret.

Optionally, you can specify a Scope.  When associating an OAuth2 PKCE Authorization parameter, Apicize will automatically retrieve the token, and reuse it until either it expires, or you click on "CLEAR ANY CACHED TOKEN" in the Authorization's configuration.

The PKCE token flow will be initiated when executing tests on a Request or Group with a PKCE Authorization.  Alternatively, you can click on "RETRIEVE PKCE TOKEN" to manually trigger the process.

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

## Configuration

You can configure the port that Apicize listens for PKCE responses in [settings](help:settings/app-settings)

## Limitations

* PKCE Authorization Only Works in the UI: Because PKCE authorization may require two-factor information that can only be known at runtime, user interaction is required.  As a result, tests with PKCE Authorization will fail when using the CLI runner.
* No HTTPS: This mechanism does not support HTTPS.  Most OAuth2 providers will be okay with this as long as the callback address is http://localhost, which this is.

:image[authorization/oauth2-pkce.webp]

### See Also

* [**Authorizations**](help:workspace/authorizations)
* [**Certificates**](help:workspace/certificates)
* [**Proxies**](help:workspace/proxies)

