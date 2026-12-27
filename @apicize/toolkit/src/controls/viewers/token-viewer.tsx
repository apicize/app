import { Alert, Box, Checkbox, Chip, CircularProgress, FormControlLabel, IconButton, Stack, TextField, Typography } from '@mui/material'
import RefreshIcon from '@mui/icons-material/Refresh'
import ContentCopyIcon from '@mui/icons-material/ContentCopy'
import { observer } from 'mobx-react-lite'
import { useEffect, useState } from 'react'
import { useWorkspace } from '../../contexts/workspace.context'
import { useFeedback } from '../../contexts/feedback.context'
import { SignatureVerification, TokenInspection } from '../../models/workspace/token-inspection'

const HEADER_COLOR = 'success.main'
const SIGNATURE_COLOR = '#00b9f1'

const TIME_CLAIMS: { [name: string]: string } = {
    iat: 'Issued At',
    nbf: 'Not Before',
    exp: 'Expires',
    auth_time: 'Authenticated At',
}

const prettyJson = (text: string) => {
    try {
        return JSON.stringify(JSON.parse(text), null, 2)
    } catch {
        return text
    }
}

const parseJson = (text: string): { [name: string]: unknown } => {
    try {
        const value = JSON.parse(text) as {[name: string]: unknown}
        return (value && typeof value === 'object') ? value : {}
    } catch {
        return {}
    }
}

/**
 * Retrieve the cached token for an authorization, refreshing when tokens are retrieved or cleared
 */
export const useCachedToken = (authorizationId: string, enabled: boolean) => {
    const workspace = useWorkspace()
    const counter = workspace.tokenUpdateCounter
    // Track which authorization the result belongs to, so a stale result is not shown
    // when the authorization changes or the hook is disabled
    const [result, setResult] = useState<{ id: string, inspection: TokenInspection | null } | null>(null)
    const [refreshCounter, setRefreshCounter] = useState(0)

    useEffect(() => {
        if (!enabled) {
            return
        }
        let cancelled = false
        workspace.getCachedTokenInfo(authorizationId)
            .then(inspection => { if (!cancelled) setResult({ id: authorizationId, inspection }) })
            .catch(err => {
                console.error(err)
                if (!cancelled) setResult({ id: authorizationId, inspection: null })
            })
        return () => { cancelled = true }
    }, [workspace, authorizationId, enabled, counter, refreshCounter])

    const inspection = (enabled && result?.id === authorizationId) ? result.inspection : null
    return { inspection, refresh: () => setRefreshCounter(c => c + 1) }
}

const SectionLabel = ({ children, onCopy, copyTitle }: { children: React.ReactNode, onCopy?: () => void, copyTitle?: string }) =>
    <Stack direction='row' alignItems='center' sx={{ paddingTop: '1.5em', paddingBottom: '1em', minHeight: '2em' }}>
        <Typography variant='body1' component='div' sx={{ fontWeight: 'bold' }}>{children}</Typography>
        {
            onCopy
                ? <IconButton color='primary' size='small' sx={{ marginLeft: '0.5em' }} aria-label={copyTitle} title={copyTitle} onClick={onCopy}>
                    <ContentCopyIcon fontSize='inherit' />
                </IconButton>
                : null
        }
    </Stack>

const CodeBlock = ({ text, color }: { text: string, color?: string }) =>
    <Box component='pre' sx={{ margin: 0, padding: '0.5em', fontFamily: "'Roboto Mono', monospace", fontSize: '1rem', color, whiteSpace: 'pre-wrap', wordBreak: 'break-all', border: '1px solid', borderColor: 'divider', borderRadius: '4px' }}>
        {text}
    </Box>

const SignatureStatusAlert = ({ verification, verifying }: { verification: SignatureVerification | null, verifying: boolean }) => {
    if (verifying || !verification) {
        return <Alert severity='info' icon={<CircularProgress size='1em' />}>Verifying signature...</Alert>
    }
    const severity = verification.status === 'valid' ? 'success' : verification.status === 'invalid' ? 'error' : 'warning'
    const title = verification.status === 'valid'
        ? 'Signature Verified'
        : verification.status === 'invalid'
            ? 'Invalid Signature'
            : 'Signature Not Verified'
    return <Alert severity={severity}>
        <strong>{title}</strong>
        {verification.status === 'valid' ? null : <div>{verification.message}</div>}
        {verification.keySource ? <div style={{ wordBreak: 'break-all' }}>Key: {verification.keySource}</div> : null}
    </Alert>
}

export const TokenViewer = observer(({ authorizationId, useCertAndProxyForKeyValidation, inspection, onRefresh }: {
    authorizationId: string,
    useCertAndProxyForKeyValidation: boolean,
    inspection: TokenInspection,
    onRefresh: () => void
}) => {
    const workspace = useWorkspace()
    const feedback = useFeedback()
    const [key, setKey] = useState('')
    const [secretBase64, setSecretBase64] = useState(false)
    const [verification, setVerification] = useState<SignatureVerification | null>(null)
    const [verifying, setVerifying] = useState(false)

    const jwt = inspection.jwt
    const header = jwt ? parseJson(jwt.header) : {}
    const payload = jwt ? parseJson(jwt.payload) : {}
    const alg = typeof header.alg === 'string' ? header.alg : ''
    const isHmac = alg.toUpperCase().startsWith('HS')

    useEffect(() => {
        if (!jwt) {
            setVerification(null)
            return
        }
        let cancelled = false
        setVerifying(true)
        const timer = setTimeout(() => {
            workspace.verifyTokenSignature(authorizationId, inspection.token, key.length > 0 ? key : null, secretBase64)
                .then(result => { if (!cancelled) setVerification(result) })
                .catch(err => {
                    if (!cancelled) setVerification({ status: 'unverified', message: `${err}` })
                })
                .finally(() => { if (!cancelled) setVerifying(false) })
        }, 400)
        return () => {
            cancelled = true
            clearTimeout(timer)
        }
    }, [workspace, authorizationId, useCertAndProxyForKeyValidation, inspection.token, jwt, key, secretBase64])

    const now = Date.now() / 1000
    const timeClaims = Object.entries(TIME_CLAIMS)
        .filter(([name]) => typeof payload[name] === 'number')
        .map(([name, label]) => {
            const value = payload[name] as number
            let status: string | null = null
            if (name === 'exp' && value < now) status = 'Expired'
            if (name === 'nbf' && value > now) status = 'Not Yet Valid'
            return { name, label, value, status }
        })

    // Hide key entry when the signature was verified automatically (via issuer JWKS)
    const showKeyEntry = key.length > 0 || (!verifying && verification !== null && verification.status !== 'valid')

    const [encHeader, encPayload, encSignature] = inspection.token.split('.')

    const copy = (text: string, description: string) => {
        workspace.copyTextToClipboard(text, description).catch(err => feedback.toastError(err))
    }

    return <Stack direction='column' className='token-viewer' sx={{ overflow: 'auto', paddingRight: '1em' }}>
        <Stack direction='row' alignItems='center'>
            <Typography variant='h2' component='div' flexGrow={1} sx={{ marginTop: 0, marginBottom: 0 }}>Token</Typography>
            <IconButton title='Refresh token from cache' aria-label='refresh token' size='small' onClick={onRefresh}>
                <RefreshIcon fontSize='small' />
            </IconButton>
        </Stack>

        <SectionLabel copyTitle='Copy Encoded Token to Clipboard' onCopy={() => copy(inspection.token, 'Encoded token')}>Encoded</SectionLabel>
        <Box sx={{ fontFamily: "'Roboto Mono', monospace", fontSize: '1rem', wordBreak: 'break-all', padding: '0.5em', border: '1px solid', borderColor: 'divider', borderRadius: '4px' }}>
            {
                jwt
                    ? <>
                        <Box component='span' sx={{ color: HEADER_COLOR }}>{encHeader}</Box>.
                        <span>{encPayload}</span>.
                        <span style={{ color: SIGNATURE_COLOR }}>{encSignature}</span>
                    </>
                    : inspection.token
            }
        </Box>

        {
            jwt
                ? <>
                    <SectionLabel>Header</SectionLabel>
                    <CodeBlock text={prettyJson(jwt.header)} color={HEADER_COLOR} />

                    <SectionLabel copyTitle='Copy Payload to Clipboard' onCopy={() => copy(prettyJson(jwt.payload), 'Token payload')}>Payload</SectionLabel>
                    <CodeBlock text={prettyJson(jwt.payload)} />

                    {
                        timeClaims.length > 0
                            ? <>
                                <SectionLabel>Time Claims</SectionLabel>
                                <Stack direction='column' spacing={0.5}>
                                    {timeClaims.map(c =>
                                        <Stack key={c.name} direction='row' spacing={1} alignItems='center'>
                                            <Typography variant='body1' sx={{ minWidth: '10em' }}>{c.label} ({c.name})</Typography>
                                            <Typography variant='body1'>{new Date(c.value * 1000).toLocaleString()}</Typography>
                                            {c.status ? <Chip size='small' color='warning' label={c.status} /> : null}
                                        </Stack>
                                    )}
                                </Stack>
                            </>
                            : null
                    }

                    <SectionLabel>Signature</SectionLabel>
                    <SignatureStatusAlert verification={verification} verifying={verifying} />

                    {
                        showKeyEntry
                            ? <>
                                <SectionLabel>Verify Signature</SectionLabel>
                                <TextField
                                    id='token-verification-key'
                                    aria-label='public key or secret used to verify token signature'
                                    label={isHmac ? 'Secret' : 'Public Key (PEM, JWK or JWK Set)'}
                                    placeholder={isHmac ? 'Secret used to sign the token' : 'Leave blank to retrieve keys from the issuer (iss)'}
                                    value={key}
                                    onChange={e => setKey(e.target.value)}
                                    multiline={!isHmac}
                                    minRows={isHmac ? undefined : 3}
                                    maxRows={isHmac ? undefined : 10}
                                    type={isHmac ? 'password' : 'text'}
                                    size='small'
                                    fullWidth
                                    sx={{ marginTop: '0.75em' }}
                                    slotProps={{ htmlInput: { spellCheck: false, style: { fontFamily: 'monospace' } } }}
                                />
                                {
                                    isHmac
                                        ? <FormControlLabel
                                            control={<Checkbox size='small' checked={secretBase64} onChange={e => setSecretBase64(e.target.checked)} />}
                                            label='Secret is Base64 encoded' />
                                        : null
                                }
                            </>
                            : null
                    }
                </>
                : <Alert severity='info' sx={{ marginTop: '1em' }}>{inspection.decodeError ?? 'Token is not a JWT'}</Alert>
        }
        {
            inspection.expiration
                ? <Typography variant='body1' color='warning' sx={{ marginTop: '1em' }}>
                    Cached token expiration: {new Date(inspection.expiration * 1000).toLocaleString()}
                </Typography>
                : null
        }
    </Stack>
})
