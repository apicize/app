import { useDraggable, useDroppable } from "@dnd-kit/core"
import { SvgIcon, IconButton } from "@mui/material"
import { Box } from "@mui/system"
import { TreeItem } from "@mui/x-tree-view/TreeItem"
import { observer } from "mobx-react-lite"
import { EntityType } from "../../models/workspace/entity-type"
import MoreVertIcon from '@mui/icons-material/MoreVert';
import PlayArrowIcon from '@mui/icons-material/PlayArrow';
import DirectionsRunIcon from '@mui/icons-material/DirectionsRun';// import KeyIcon from '@mui/icons-material/Key';
import WarningAmberIcon from '@mui/icons-material/WarningAmber';
import ErrorIcon from '@mui/icons-material/Error';
import { CSS, useCombinedRefs } from '@dnd-kit/utilities';
import React, { useMemo, useState, JSX } from "react"
import { useDragDrop } from "../../contexts/dragdrop.context"
import { useApicizeSettings } from "../../contexts/apicize-settings.context"
import { useWorkspace } from "../../contexts/workspace.context"
import { IndexedEntityPosition } from "../../models/workspace/indexed-entity-position"
import { NavigationEntry } from "../../models/navigation"
import {
    ResultSuccessIcon, ResultFailureIcon, ResultErrorIcon,
    ResultSuccessFailureIcon, ResultSuccessErrorIcon, ResultFailureErrorIcon, ResultSuccessFailureErrorIcon,
} from "../../icons"
import { ExecutionState, ValidationState } from "@apicize/lib-typescript"
import { IconColors } from "../../theme"
import { setTitleIfTruncated } from "../../services/truncate-name"

const stateIconSxFirst = { fontSize: '1.1rem', marginLeft: 'none' } as const
const stateIconSxSubsequent = { fontSize: '1.1rem', marginLeft: '0.5em' } as const
const menuBtnSxVisible = { visibility: 'normal' as const, margin: 0, padding: 0 }
const menuBtnSxHidden = { visibility: 'hidden' as const, margin: 0, padding: 0 }

// Helper function to generate icons from entry state
// Used inside observer components, so it will react to MobX changes
export const iconsFromState = (entry: NavigationEntry) => {
    const icons: JSX.Element[] = []

    if (entry.executionState) {
        const running = (entry.executionState as ExecutionState & ExecutionState.running) === ExecutionState.running;
        const testStarted = (entry.executionState as ExecutionState & ExecutionState.testStarted) === ExecutionState.testStarted
        if (running || testStarted) {
            if (running) {
                icons.push(<PlayArrowIcon color="success" fontSize='medium' key={`play-${entry.id}`} />)
            }
            if (testStarted) {
                icons.push(<DirectionsRunIcon color="info" fontSize='medium' key={`running-${entry.id}`} />)
            }
        } else {
            const hasSuccess = (entry.executionState & ExecutionState.success) !== 0
            const hasFailure = (entry.executionState & ExecutionState.failure) !== 0
            const hasError = (entry.executionState & ExecutionState.error) !== 0
            let icon: JSX.Element | undefined
            if (hasSuccess && hasFailure && hasError) {
                icon = <ResultSuccessFailureErrorIcon />
            } else if (hasSuccess && hasFailure) {
                icon = <ResultSuccessFailureIcon />
            } else if (hasSuccess && hasError) {
                icon = <ResultSuccessErrorIcon />
            } else if (hasFailure && hasError) {
                icon = <ResultFailureErrorIcon />
            } else if (hasSuccess) {
                icon = <ResultSuccessIcon />
            } else if (hasFailure) {
                icon = <ResultFailureIcon />
            } else if (hasError) {
                icon = <ResultErrorIcon />
            }
            if (icon) {
                icons.push(<SvgIcon fontSize='small' key={`sok-${entry.id}`}>{icon}</SvgIcon>)
            }
        }
    }

    if (entry.validationState) {
        if ((entry.validationState & ValidationState.warning) !== 0) {
            icons.push(<WarningAmberIcon color="warning" fontSize='medium' sx={icons.length === 0 ? stateIconSxFirst : stateIconSxSubsequent} key={`warn-${entry.id}`} />)
        }
        if ((entry.validationState & ValidationState.error) !== 0) {
            icons.push(<ErrorIcon color="error" fontSize='medium' sx={icons.length === 0 ? stateIconSxFirst : stateIconSxSubsequent} key={`err-${entry.id}`} />)
        }
    }

    // if (entry.encrypted) {
    //     icons.push(<KeyIcon color="error" fontSize='medium' sx={{ fontSize: '1.1rem', marginLeft: icons.length === 0 ? 'none' : '0.5em' }} key={`encrpyted-${entry.id}`} />)
    // }

    return icons.length > 0
        ? <Box className='nav-state-icon-container' typography='navigation'>{icons}</Box>
        : null
}

export const NavTreeItem = observer(({
    entry,
    type,
    depth,
    isDisabled,
    isDraggable,
    acceptDropTypes,
    acceptDropAppends,
    icon,
    iconColor,
    children,
    onMenu,
    onMove
}: {
    entry: NavigationEntry,
    type: EntityType,
    depth: number,
    isDisabled?: boolean,
    isDraggable: boolean,
    acceptDropTypes?: EntityType[],
    acceptDropAppends?: boolean,
    icon?: JSX.Element,
    iconColor?: IconColors,
    children?: JSX.Element[],
    onSelect?: (id: string) => void,
    onMenu?: (event: React.MouseEvent, id: string, type: EntityType) => void,
    onMove?: (id: string, relativeToId: string, relativePosition: IndexedEntityPosition) => void
}) => {
    const settings = useApicizeSettings()
    const workspace = useWorkspace()
    const dragDrop = useDragDrop()
    const itemId = `${type}-${entry.id}`

    const [focused, setFocused] = useState<boolean>(false)

    const draggable = useDraggable({
        id: entry.id,
        disabled: !isDraggable,
        data: {
            type,
            move: (relativeToId: string, relativePosition: IndexedEntityPosition) => {
                if (onMove) {
                    onMove(entry.id, relativeToId, relativePosition)
                }
            }
        }
    })

    const droppable = useDroppable({
        id: entry.id,
        disabled: !acceptDropTypes,
        data: {
            acceptAppend: acceptDropAppends === true,
            acceptReposition: true,
            acceptsTypes: acceptDropTypes ?? [],
            depth: depth,
            isHeader: false,
        }
    })

    const attributes = isDraggable ? draggable.attributes : undefined
    const listeners = isDraggable ? draggable.listeners : undefined
    const setDragRef = isDraggable ? draggable.setNodeRef : () => null
    const transform = isDraggable ? draggable.transform : null
    const isOver = acceptDropTypes ? droppable.isOver : false
    const setDropRef = acceptDropTypes ? droppable.setNodeRef : () => null

    const dragStyle = useMemo(() => ({
        transform: CSS.Translate.toString(transform)
    }), [transform])

    const background = isOver ? dragDrop.toBackgroundColor() : 'default'
    const treeSx = useMemo(() => (
        { background, margin: 0, padding: 0 }
    ), [background])

    return <TreeItem
        itemId={itemId}
        key={itemId}
        {...listeners}
        {...attributes}
        sx={treeSx}
        onClick={(e) => {
            e.preventDefault()
            e.stopPropagation()
        }}
        onKeyDown={(e) => {
            e.defaultMuiPrevented = true
            e.preventDefault()
            // e.stopPropagation()
        }}
        // Add a selected class so that we can mark expandable tree items as selected and have them show up properly
        label={(
            <Box
                key={`lbl-${entry.id}`}
                id={`lbl-${entry.id}`}
                ref={useCombinedRefs(setDragRef, setDropRef)}
                style={dragStyle}
                className='nav-item'
                typography='navigation'

                onClick={(e) => {
                    // Override click behavior to set active item, but not to propogate upward
                    // because we don't want to toggle expansion on anything other than the
                    // lefticon click
                    workspace.changeActive(type, entry.id)
                    e.preventDefault()
                    e.stopPropagation()
                }}

                onMouseEnter={() => {
                    setFocused(true)
                }}

                onMouseLeave={() => {
                    setFocused(false)
                }}
            >
                {
                    (icon && iconColor)
                        ? <Box className='nav-icon-box'><SvgIcon color={iconColor} >{icon}</SvgIcon></Box>
                        : null
                }
                <Box
                    className={isDisabled === true ? 'disabled nav-node-text' : 'nav-node-text'}
                    justifyContent='left'
                    alignItems='center'
                    display='flex'
                >
                    <Box
                        component='span'
                        className='nav-node-name'
                        data-testid='nav-item'
                        data-name={entry.name}
                        onMouseEnter={(e) => setTitleIfTruncated(e.currentTarget, entry.name)}
                    >
                        {entry.name.length > 0 ? entry.name : '(Unnamed)'}
                    </Box>
                    <Box className='nav-node-text-state'>
                        {iconsFromState(entry)}
                    </Box>
                </Box>
                {
                    onMenu
                        ? <IconButton
                            sx={focused ? menuBtnSxVisible : menuBtnSxHidden}
                            onClick={(e) => {
                                e.preventDefault()
                                e.stopPropagation()
                                if (onMenu) onMenu(e, entry.id, type)
                            }}
                        >
                            <Box className='nav-icon-context'><MoreVertIcon style={{ fontSize: settings.navigationFontSize * 1.5 }} /></Box>
                        </IconButton>
                        : <></>
                }
            </Box >
        )}>
        {
            children
        }
    </TreeItem >
})