import { isLocked, Persistence } from '@apicize/lib-typescript'
import { Box, Button, SvgIcon } from '@mui/material'
import { observer } from 'mobx-react-lite'
import { JSX } from 'react'
import { useWorkspace } from '../contexts/workspace.context'
import { EntityType } from '../models/workspace/entity-type'
import { IndexedEntityPosition } from "../models/workspace/indexed-entity-position"
import PublicIcon from '../icons/public-icon'
import PrivateIcon from '../icons/private-icon'
import VaultIcon from '../icons/vault-icon'

const PARAMETER_TYPES: Record<string, EntityType> = {
    scenario: EntityType.Scenario,
    authorization: EntityType.Authorization,
    certificate: EntityType.Certificate,
    proxy: EntityType.Proxy,
}

const SINGULAR_NAMES: Partial<Record<EntityType, string>> = {
    [EntityType.Scenario]: 'Scenario',
    [EntityType.Authorization]: 'Authorization',
    [EntityType.Certificate]: 'Certificate',
    [EntityType.Proxy]: 'Proxy',
}

/**
 * Help screen control to add a Public, Private or Vault parameter.  If type is not specified
 * (ex. Parameter Storage), the parameter type the help screen was opened from is used, if any
 */
export const HelpAddParameter = observer(({ type }: { type?: string }) => {
    const workspace = useWorkspace()

    const entityType = type ? PARAMETER_TYPES[type] : workspace.helpParameterType
    const singularName = entityType ? SINGULAR_NAMES[entityType] : undefined
    if (!entityType || !singularName) return null

    const add = (persistence: Persistence) => {
        workspace.updateExpanded([`hdr-${entityType}`, `hdr-${entityType}-${persistence}`], true)
        switch (entityType) {
            case EntityType.Scenario:
                workspace.addScenario(persistence, IndexedEntityPosition.Under, null)
                break
            case EntityType.Authorization:
                workspace.addAuthorization(persistence, IndexedEntityPosition.Under, null)
                break
            case EntityType.Certificate:
                workspace.addCertificate(persistence, IndexedEntityPosition.Under, null)
                break
            case EntityType.Proxy:
                workspace.addProxy(persistence, IndexedEntityPosition.Under, null)
                break
        }
    }

    const renderButton = (persistence: Persistence, label: string, icon: JSX.Element, color: 'public' | 'private' | 'vault', disabled: boolean) =>
        <Button
            variant='outlined'
            color='inherit'
            disabled={disabled}
            aria-label={`Add ${label} ${singularName}`}
            startIcon={<SvgIcon color={disabled ? 'disabled' : color}>{icon}</SvgIcon>}
            onClick={() => add(persistence)}
        >
            Add {label} {singularName}
        </Button>

    return <Box className='help-add-parameter' display='flex' flexWrap='wrap' gap='1rem' margin='1em 0'>
        {renderButton(Persistence.Workbook, 'Public', <PublicIcon />, 'public', false)}
        {renderButton(Persistence.Private, 'Private', <PrivateIcon />, 'private', isLocked(workspace.privateLockStatus))}
        {renderButton(Persistence.Vault, 'Vault', <VaultIcon />, 'vault', isLocked(workspace.vaultLockStatus))}
    </Box>
})
