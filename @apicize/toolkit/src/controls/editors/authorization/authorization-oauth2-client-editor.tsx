import { Button, Checkbox, FormControl, FormControlLabel, FormLabel, Grid, InputLabel, MenuItem, Radio, RadioGroup, Select, TextField } from "@mui/material"
import { observer } from "mobx-react-lite"
import { useWorkspace } from "../../../contexts/workspace.context"
import { EditableAuthorization } from "../../../models/workspace/editable-authorization"
import { ToastSeverity, useFeedback } from "../../../contexts/feedback.context"
import { DEFAULT_SELECTION_ID, NO_SELECTION, NO_SELECTION_ID, Selection } from "@apicize/lib-typescript"
import { useState, useEffect } from "react"
import { PasswordTextField } from "../../password-text-field"

export const AuthorizationOAuth2ClientEditor = observer(({ authorization }: { authorization: EditableAuthorization }) => {
    const workspace = useWorkspace()
    const feedback = useFeedback()

    // Register dropdowns so they can be hidden on modal dialogs
    const [showCertificateMenu, setShowCertificateMenu] = useState(false)
    const [showProxyMenu, setShowProxyMenu] = useState(false)
    useEffect(() => {
        const disposer1 = feedback.registerModalBlocker(() => setShowCertificateMenu(false))
        const disposer2 = feedback.registerModalBlocker(() => setShowProxyMenu(false))
        return (() => {
            disposer1()
            disposer2()
        })
    })

    let credIndex = 0
    const itemsFromSelections = (selections: Selection[]) => {
        return selections.map(s => (
            <MenuItem key={`creds-${credIndex++}`} value={s.id}>{s.name}</MenuItem>
        ))
    }

    const retrieveClientToken = () => {
        workspace.getOAuth2ClientToken(authorization.id)
            .then(() => {
                feedback.toast('OAuth2 client token retrieved successfully', ToastSeverity.Success)
            }).catch(err => {
                feedback.toastError(err)
            })
    }

    const clearToken = () => {
        workspace.clearToken(authorization.id)
            .then(() => {
                feedback.toast('OAuth token cleared from cache', ToastSeverity.Info)
            })
            .catch(err => {
                feedback.toastError(err)
            })
    }

    if ((!workspace.activeParameters) || workspace.activeParameters.requestOrGroupId !== null) {
        workspace.initializeParameterList(null)
        return null
    }
    const parameters = workspace.activeParameters.parameters

    return <Grid container direction={'column'} spacing={3} className='authorization-editor-subpanel'>
        <Grid>
            <TextField
                id='auth-oauth2-access-token-url'
                label='Access Token URL'
                aria-label='oauth access token url'
                value={authorization.accessTokenUrl}
                error={!!authorization.accessTokenUrlError}
                helperText={authorization.accessTokenUrlError ?? ''}
                onChange={e => {
                    authorization.setAccessTokenUrl(e.target.value).catch(err => feedback.toastError(err))
                }}
                size='small'
                fullWidth
            />
        </Grid>
        <Grid>
            <TextField
                id='auth-oauth2-client-id'
                label='Client ID'
                aria-label='oauth client id'
                value={authorization.clientId}
                error={!!authorization.clientIdError}
                helperText={authorization.clientIdError ?? ''}
                onChange={e => {
                    authorization.setClientId(e.target.value).catch(err => feedback.toastError(err))
                }}
                size='small'
                fullWidth
            />
        </Grid>
        <Grid>
            <PasswordTextField
                id='auth-oauth2-client-secret'
                label='Client Secret'
                aria-label='oauth client secret'
                value={authorization.clientSecret}
                onChange={e => {
                    authorization.setClientSecret(e.target.value).catch(err => feedback.toastError(err))
                }}
                size='small'
                fullWidth
            />
        </Grid>
        <Grid>
            <FormControl>
                <FormLabel id='lbl-auth-send-creds'>Send Crendentials In</FormLabel>
                <RadioGroup defaultValue='false' name='auth-send-creds' aria-labelledby="auth-send-creds" row value={authorization.sendCredentialsInBody} onChange={
                    e => {
                        authorization.setSendCredentialsInBody(e.target.value === 'true').catch(err => feedback.toastError(err))
                    }}>
                    <FormControlLabel value={false} control={<Radio />} label='Basic Authorization' />
                    <FormControlLabel value={true} control={<Radio />} label='Body' />
                </RadioGroup>
            </FormControl>
        </Grid>
        <Grid>
            <TextField
                id='auth-oauth2-scope'
                label='Scope'
                aria-label='oauth scope'
                value={authorization.scope}
                onChange={e => {
                    authorization.setScope(e.target.value).catch(err => feedback.toastError(err))
                }}
                size='small'
                fullWidth
            />
        </Grid>
        <Grid>
            <TextField
                id='auth-oauth2-aud'
                label='Audience'
                aria-label='oauth audience'
                value={authorization.audience}
                onChange={e => {
                    authorization.setAudience(e.target.value).catch(err => feedback.toastError(err))
                }}
                size='small'
                fullWidth
            />
        </Grid>
        <Grid container direction='row' spacing='2em'>
            <FormControl>
                <InputLabel id='cred-cert-label'>Certificate</InputLabel>
                <Select
                    labelId='cred-cert-label'
                    aria-label='client certificate to use on oauth token requests'
                    id='cred-cert'
                    label='Certificate'
                    value={authorization.selectedCertificate?.id ?? NO_SELECTION_ID}
                    sx={{ minWidth: '8em' }}
                    open={showCertificateMenu}
                    onClose={() => setShowCertificateMenu(false)}
                    onOpen={() => setShowCertificateMenu(true)}
                    onChange={(e) => {
                        const selectionId = e.target.value
                        authorization.setSelectedCertificate(
                            selectionId === DEFAULT_SELECTION_ID
                                ? undefined
                                : selectionId == NO_SELECTION_ID
                                    ? NO_SELECTION
                                    : parameters.certificates.find(a => a.id === selectionId)
                        ).catch(err => feedback.toastError(err))
                    }}
                    size='small'
                    fullWidth
                >
                    {itemsFromSelections(parameters.certificates)}
                </Select>
            </FormControl>
            <FormControl>
                <InputLabel id='cred-proxy-label'>Proxy</InputLabel>
                <Select
                    labelId='cred-proxy-label'
                    aria-label='proxy to use on oauth token requests'
                    id='cred-proxy'
                    label='Proxy'
                    value={authorization.selectedProxy?.id ?? NO_SELECTION_ID}
                    sx={{ minWidth: '8em' }}
                    open={showProxyMenu}
                    onClose={() => setShowProxyMenu(false)}
                    onOpen={() => setShowProxyMenu(true)}
                    onChange={(e) => {
                        const selectionId = e.target.value
                        authorization.setSelectedProxy(
                            selectionId === DEFAULT_SELECTION_ID
                                ? undefined
                                : selectionId === NO_SELECTION_ID
                                    ? NO_SELECTION
                                    : parameters.proxies.find(a => a.id === selectionId)
                        ).catch(err => feedback.toastError(err))
                    }}
                    size='small'
                    fullWidth
                >
                    {itemsFromSelections(parameters.proxies)}
                </Select>
            </FormControl>
        </Grid>
        <Grid>
            <FormControlLabel
                control={<Checkbox
                    id='auth-oauth2-use-cert-proxy-key-validation'
                    checked={authorization.useCertAndProxyForKeyValidation}
                    onChange={e => {
                        authorization.setUseCertAndProxyForKeyValidation(e.target.checked).catch(err => feedback.toastError(err))
                    }}
                />}
                label='Use Certificate and Proxy for Key Validation'
            />
        </Grid>
        <Grid display='flex' flexWrap='wrap' gap='1rem'>
            <Button
                color='info'
                aria-label='Retrieve client token'
                variant='outlined'
                // startIcon={<ClearIcon />}
                onClick={retrieveClientToken}>
                Retrieve Client Token
            </Button>
            <Button
                color='warning'
                aria-label='Clear cached oauth tokens'
                variant='outlined'
                // startIcon={<ClearIcon />}
                onClick={clearToken}>
                Clear Any Cached Token
            </Button>
        </Grid>
    </Grid>
})
