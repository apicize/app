/**
 * Cached OAuth2 token, decoded if it is a JWT
 */
export interface TokenInspection {
    /**
     * Raw token
     */
    token: string
    /**
     * Expiration of the cached token in seconds past Unix epoch, if known
     */
    expiration?: number
    /**
     * Decoded JWT parts (header and payload are JSON text)
     */
    jwt?: {
        header: string
        payload: string
        signature: string
    }
    /**
     * Reason the token could not be decoded as a JWT
     */
    decodeError?: string
}

export type SignatureStatus = 'valid' | 'invalid' | 'unverified'

/**
 * Result of verifying a JWT signature (claims are not evaluated)
 */
export interface SignatureVerification {
    status: SignatureStatus
    message: string
    /**
     * Where the key came from (provided key or JWKS URL)
     */
    keySource?: string
}
