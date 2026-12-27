import { Box, Button, SvgIcon } from '@mui/material'
import { observer } from 'mobx-react-lite'
import { JSX } from 'react'
import DatasetIcon from '@mui/icons-material/Dataset'
import { useWorkspace } from '../contexts/workspace.context'
import { EntityType } from '../models/workspace/entity-type'
import { IndexedEntityPosition } from '../models/workspace/indexed-entity-position'
import { IconColors } from '../theme'
import RequestIcon from '../icons/request-icon'
import FolderIcon from '../icons/folder-icon'

/**
 * Help screen control to add Requests and Groups (type "request") or Data Sets (type "data-set")
 */
export const HelpAddEntity = observer(({ type }: { type?: string }) => {
    const workspace = useWorkspace()

    const renderButton = (label: string, icon: JSX.Element, color: IconColors, onClick: () => void) =>
        <Button
            variant='outlined'
            color='inherit'
            aria-label={label}
            startIcon={<SvgIcon color={color}>{icon}</SvgIcon>}
            onClick={onClick}
        >
            {label}
        </Button>

    let buttons: JSX.Element
    switch (type) {
        case 'request':
            buttons = <>
                {renderButton('Add Request', <RequestIcon />, 'request', () => {
                    workspace.updateExpanded('hdr-r', true)
                    workspace.addRequest(null, IndexedEntityPosition.Under, null)
                })}
                {renderButton('Add Request Group', <FolderIcon />, 'folder', () => {
                    workspace.updateExpanded('hdr-r', true)
                    workspace.addGroup(null, IndexedEntityPosition.Under, null)
                })}
            </>
            break
        case 'data-set':
            buttons = renderButton('Add Data Set', <DatasetIcon />, 'data', () => {
                workspace.updateExpanded(`hdr-${EntityType.DataSet}`, true)
                workspace.addDataSet(null, IndexedEntityPosition.After, null)
            })
            break
        default:
            return null
    }

    return <Box className='help-add-entity' display='flex' flexWrap='wrap' gap='1rem' margin='1em 0'>
        {buttons}
    </Box>
})
