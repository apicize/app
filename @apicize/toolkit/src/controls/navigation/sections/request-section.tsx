import { SvgIcon, IconButton, ListItemIcon, ListItemText, Menu, MenuItem, Typography, Divider } from "@mui/material"
import { Box } from "@mui/system"
import { TreeItem } from "@mui/x-tree-view/TreeItem"
import FolderIcon from "../../../icons/folder-icon"
import RequestIcon from "../../../icons/request-icon"
import ContentCopyOutlinedIcon from '@mui/icons-material/ContentCopyOutlined';
import ContentCutIcon from '@mui/icons-material/ContentCut';
import ContentCopyIcon from '@mui/icons-material/ContentCopy';
import ContentPasteIcon from '@mui/icons-material/ContentPaste';
import ApiIcon from '@mui/icons-material/Api';
import DeleteIcon from '@mui/icons-material/RemoveCircleOutline';
import MoreVertIcon from '@mui/icons-material/MoreVert';
import { EntityType } from "../../../models/workspace/entity-type"
import { NavTreeItem } from "../nav-tree-item"
import { Persistence } from "@apicize/lib-typescript"
import { MenuPosition } from "../../../models/menu-position"
import React, { useCallback, useMemo, useState } from "react"
import { useWorkspace } from "../../../contexts/workspace.context"
import { useFeedback } from "../../../contexts/feedback.context"
import { useFileOperations } from "../../../contexts/file-operations.context"
import { observer } from "mobx-react-lite"
import { useApicizeSettings } from "../../../contexts/apicize-settings.context"
import { NavigationRequestEntry } from "../../../models/navigation"
import { IndexedEntityPosition } from "../../../models/workspace/indexed-entity-position"
import { ClipboardDataType, useClipboard } from "../../../contexts/clipboard.context"

interface RequestTreeItemProps {
    entry: NavigationRequestEntry
    depth: number
    parentDisabled?: boolean,
    onSelectRequest: (id: string) => void
    onSelectGroup: (id: string) => void
    onShowMenu: (event: React.MouseEvent, id: string, type: EntityType) => void
    onMoveRequest: (id: string, relativeToId: string, relativePosition: IndexedEntityPosition) => void
    onMoveGroup: (id: string, relativeToId: string, relativePosition: IndexedEntityPosition) => void
}

const RequestTreeItem = React.memo(observer(({
    entry,
    depth,
    parentDisabled,
    onSelectRequest,
    onSelectGroup,
    onShowMenu,
    onMoveRequest,
    onMoveGroup
}: RequestTreeItemProps) => {
    const isDisabled = parentDisabled || entry.disabled
    return entry.children
        ? <NavTreeItem
            entry={entry}
            depth={depth}
            isDisabled={isDisabled}
            type={EntityType.Group}
            acceptDropTypes={[EntityType.Request, EntityType.Group]}
            acceptDropAppends={true}
            onSelect={() => onSelectGroup(entry.id)}
            onMenu={onShowMenu}
            onMove={onMoveGroup}
            isDraggable={true}
            icon={<FolderIcon />}
            iconColor="folder"
        >
            {
                entry.children.map((child) =>
                    <RequestTreeItem
                        entry={child}
                        depth={depth + 1}
                        parentDisabled={isDisabled}
                        key={child.id}
                        onSelectRequest={onSelectRequest}
                        onSelectGroup={onSelectGroup}
                        onShowMenu={onShowMenu}
                        onMoveRequest={onMoveRequest}
                        onMoveGroup={onMoveGroup}
                    />
                )
            }
        </NavTreeItem>
        : <NavTreeItem
            entry={entry}
            depth={depth}
            isDisabled={isDisabled}
            type={EntityType.Request}
            acceptDropTypes={[EntityType.Request, EntityType.Group]}
            onSelect={() => onSelectRequest(entry.id)}
            onMenu={onShowMenu}
            onMove={onMoveRequest}
            isDraggable={true}
        />
}))

export const RequestSection = observer(({ includeHeader }: { includeHeader?: boolean }) => {
    const workspace = useWorkspace()
    const feedback = useFeedback()
    const clipboard = useClipboard()
    const fileOps = useFileOperations()
    const settings = useApicizeSettings()

    const [requestsMenu, setRequestsMenu] = useState<MenuPosition | undefined>()
    const [requestMenu, setRequestMenu] = useState<MenuPosition | undefined>(undefined)
    const [focused, setFocused] = useState<boolean>(false)

    const closeRequestsMenu = () => {
        setRequestsMenu(undefined)
    }

    const closeRequestMenu = () => {
        setRequestMenu(undefined)
    }

    const handleShowRequestsMenu = (event: React.MouseEvent, id: string, type: EntityType) => {
        setRequestsMenu(
            {
                id,
                type,
                mouseX: event.clientX - 1,
                mouseY: event.clientY - 6,
                persistence: Persistence.Workbook,
            }
        )
    }

    const showRequestMenu = useCallback((event: React.MouseEvent, id: string, type: EntityType) => {
        setRequestMenu(
            {
                id,
                type,
                mouseX: event.clientX - 1,
                mouseY: event.clientY - 6,
                persistence: Persistence.Workbook,
            }
        )
    }, [])

    const handleSelectHeader = (headerId: string, helpTopic?: string) => {
        // closeAllMenus()
        if (helpTopic) {
            workspace.showHelp(helpTopic, headerId)
        }
    }
    // Adding to the section itself (no target) expands it so the new entry is visible
    const expandIfSectionTarget = (targetRequestId: string | null) => {
        if (targetRequestId === null) {
            workspace.updateExpanded('hdr-r', true)
        }
    }

    const handleAddRequest = (targetRequestId: string | null, targetPosition: IndexedEntityPosition) => {
        closeRequestsMenu()
        closeRequestMenu()
        expandIfSectionTarget(targetRequestId)
        workspace.addRequest(targetRequestId, targetPosition, null)
    }

    const handleAddRequestGroup = (targetRequestId: string | null, targetPosition: IndexedEntityPosition) => {
        closeRequestsMenu()
        closeRequestMenu()
        expandIfSectionTarget(targetRequestId)
        workspace.addGroup(targetRequestId, targetPosition, null)
    }

    const handleDeleteRequest = (id: string, type: EntityType) => {
        closeRequestMenu()
        closeRequestsMenu()

        if (id) {
            let tname: string
            switch (type) {
                case EntityType.Request:
                    tname = 'Request'
                    break
                case EntityType.Group:
                    tname = 'Group'
                    break
                default:
                    return
            }
            feedback.confirm({
                title: 'Delete ' + tname,
                message: `Are you are you sure you want to delete ${workspace.getNavigationName(id)}?`,
                okButton: 'Yes',
                cancelButton: 'No',
                defaultToCancel: true
            }).then((result) => {
                if (result) {
                    workspace.deleteRequestOrGroup(id)
                }
            }).catch(err => feedback.toastError(err))
        }
    }

    const handleCutRequest = (requestId: string, type: EntityType) => {
        closeRequestMenu()
        workspace.copyToClipboard({ payloadType: 'Request', requestId },
            type == EntityType.Request ? 'Request' : 'Group')
            .then(() => workspace.deleteRequestOrGroup(requestId))
            .catch(err => feedback.toastError(err))
    }

    const handleCopyRequest = async (requestId: string, type: EntityType) => {
        closeRequestMenu()
        await workspace.copyToClipboard({ payloadType: 'Request', requestId },
            type == EntityType.Request ? 'Request' : 'Group')
    }

    const handleMoveRequest = useCallback((id: string, relativeToId: string, relativePosition: IndexedEntityPosition) => {
        workspace.changeActive(EntityType.Request, id)
        workspace.moveRequest(id, relativeToId, relativePosition)
    }, [workspace])

    const handleMoveRequestGroup = useCallback((id: string, relativeToId: string, relativePosition: IndexedEntityPosition) => {
        workspace.changeActive(EntityType.Group, id)
        workspace.moveGroup(id, relativeToId, relativePosition)
    }, [workspace])

    const handleDupeRequest = (id: string, type: EntityType) => {
        closeRequestMenu()
        closeRequestsMenu()
        if (id) {
            switch (type) {
                case EntityType.Request:
                    workspace.addRequest(id, IndexedEntityPosition.After, id)
                    break
                case EntityType.Group:
                    workspace.addGroup(id, IndexedEntityPosition.After, id)
                    break
            }
        }
    }

    const handlePasteRequest = (relativeToId: string | null, relativePosition: IndexedEntityPosition) => {
        closeRequestMenu()
        closeRequestsMenu()
        expandIfSectionTarget(relativeToId)
        workspace.pasteFromClipboard(relativeToId, relativePosition, ClipboardDataType.RequestEntry)
            .catch(err => feedback.toastError(err))
    }

    const handleImport = (relativeToId: string | null, relativePosition: IndexedEntityPosition) => {
        closeRequestMenu()
        closeRequestsMenu()
        fileOps.selectImportFile()
            .then(fileName => {
                if (fileName) {
                    expandIfSectionTarget(relativeToId)
                    return workspace.importDocument(fileName, relativeToId, relativePosition)
                }
            })
            .catch(err => feedback.toastError(err))
    }

    function RequestsMenu() {
        return (
            <Menu
                id='requests-menu'
                open={requestsMenu !== undefined}
                onClose={closeRequestsMenu}
                anchorReference='anchorPosition'
                sx={{ fontSize: settings.navigationFontSize }}
                anchorPosition={{
                    top: requestsMenu?.mouseY ?? 0,
                    left: requestsMenu?.mouseX ?? 0
                }}
            >
                <MenuItem className='navigation-menu-item' sx={{ fontSize: 'inherit' }} onClick={(_) => handleAddRequest(null, IndexedEntityPosition.Under)} >
                    <ListItemIcon>
                        <SvgIcon fontSize='inherit' color='request'><RequestIcon /></SvgIcon>
                    </ListItemIcon>
                    <ListItemText disableTypography>Append Request</ListItemText>
                </MenuItem>
                <MenuItem className='navigation-menu-item' sx={{ fontSize: 'inherit' }} onClick={(_) => handleAddRequestGroup(null, IndexedEntityPosition.Under)}>
                    <ListItemIcon>
                        <SvgIcon fontSize='inherit' color='folder'><FolderIcon /></SvgIcon>
                    </ListItemIcon>
                    <ListItemText disableTypography>Append Group</ListItemText>
                </MenuItem>
                <MenuItem
                    className='navigation-menu-item'
                    sx={{ fontSize: 'inherit' }}
                    disabled={clipboard.type !== ClipboardDataType.RequestEntry}
                    onClick={() => handlePasteRequest(null, IndexedEntityPosition.Under)}>
                    <ListItemIcon>
                        <ContentPasteIcon fontSize='inherit' />
                    </ListItemIcon>
                    <ListItemText disableTypography>Paste from Clipboard</ListItemText>
                </MenuItem>
                <MenuItem className='navigation-menu-item' sx={{ fontSize: 'inherit' }} onClick={() => handleImport(null, IndexedEntityPosition.Under)}>
                    <ListItemIcon>
                        <ApiIcon fontSize='inherit' />
                    </ListItemIcon>
                    <ListItemText disableTypography>Import OpenAPI / Swagger / Postman</ListItemText>
                </MenuItem>
            </Menu>
        )
    }

    function RequestMenu() {
        if (!requestMenu) {
            return null
        }

        const isGroup = requestMenu.type === EntityType.Group
        const desc = isGroup ? 'Group' : 'Request'
        return <Menu
            id='req-menu'
            open={requestMenu !== undefined}
            onClose={closeRequestMenu}
            anchorReference='anchorPosition'
            sx={{ fontSize: settings.navigationFontSize }}
            anchorPosition={{
                top: requestMenu?.mouseY ?? 0,
                left: requestMenu?.mouseX ?? 0
            }}
        >
            <MenuItem className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                onClick={() => handleAddRequest(
                    requestMenu.id,
                    isGroup ? IndexedEntityPosition.Under : IndexedEntityPosition.After
                )}>
                <ListItemIcon>
                    <SvgIcon color='request' fontSize='inherit'><RequestIcon /></SvgIcon>
                </ListItemIcon>
                <ListItemText disableTypography>Add Request</ListItemText>
            </MenuItem>
            <MenuItem
                className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                onClick={() =>
                    handleAddRequestGroup(
                        requestMenu.id,
                        isGroup ? IndexedEntityPosition.Under : IndexedEntityPosition.After
                    )}>
                <ListItemIcon>
                    <SvgIcon color='folder' fontSize='inherit'><FolderIcon /></SvgIcon>
                </ListItemIcon>
                <ListItemText disableTypography>Add Request Group</ListItemText>
            </MenuItem>
            <Divider />
            <MenuItem
                className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                onClick={() => handleDupeRequest(requestMenu.id, requestMenu.type)}>
                <ListItemIcon>
                    <ContentCopyOutlinedIcon color='request' fontSize='inherit' />
                </ListItemIcon>
                <ListItemText disableTypography>Add Duplicate {desc}</ListItemText>
            </MenuItem>
            <MenuItem
                className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                onClick={() => handleDeleteRequest(requestMenu.id, requestMenu.type)}>
                <ListItemIcon>
                    <DeleteIcon color='error' fontSize='inherit' />
                </ListItemIcon>
                <ListItemText disableTypography>Delete {desc}</ListItemText>
            </MenuItem>
            <Divider />
            <MenuItem
                className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                onClick={() => handleCutRequest(requestMenu.id, requestMenu.type)}>
                <ListItemIcon>
                    <ContentCutIcon fontSize='inherit' />
                </ListItemIcon>
                <ListItemText disableTypography>Cut {desc}</ListItemText>
            </MenuItem>
            <MenuItem
                className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                onClick={() => {
                    handleCopyRequest(requestMenu.id, requestMenu.type)
                        .catch(err => feedback.toastError(err))
                }}>
                <ListItemIcon>
                    <ContentCopyIcon fontSize='inherit' />
                </ListItemIcon>
                <ListItemText disableTypography>Copy {desc}</ListItemText>
            </MenuItem>
            <MenuItem
                className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                disabled={clipboard.type !== ClipboardDataType.RequestEntry}
                onClick={() => handlePasteRequest(requestMenu.id, IndexedEntityPosition.After)}>
                <ListItemIcon>
                    <ContentPasteIcon fontSize='inherit' />
                </ListItemIcon>
                <ListItemText disableTypography>Paste from Clipboard</ListItemText>
            </MenuItem>
            <Divider />
            <MenuItem
                className='navigation-menu-item'
                sx={{ fontSize: 'inherit' }}
                onClick={() => handleImport(requestMenu.id, IndexedEntityPosition.After)}>
                <ListItemIcon>
                    <ApiIcon fontSize='inherit' />
                </ListItemIcon>
                <ListItemText disableTypography>Import OpenAPI / Swagger / Postman</ListItemText>
            </MenuItem>
        </Menu>
    }

    const onSelectRequest = useCallback((id: string) => workspace.changeActive(EntityType.Request, id), [workspace])
    const onSelectGroup = useCallback((id: string) => workspace.changeActive(EntityType.Group, id), [workspace])

    const requestTreeItemProps = useMemo(() => ({
        onSelectRequest,
        onSelectGroup,
        onShowMenu: showRequestMenu,
        onMoveRequest: handleMoveRequest,
        onMoveGroup: handleMoveRequestGroup
    }), [onSelectRequest, onSelectGroup, showRequestMenu, handleMoveRequest, handleMoveRequestGroup])

    const renderRequestTreeItems = () => workspace.navigation.requests.map(r =>
        <RequestTreeItem entry={r} depth={1} key={r.id} {...requestTreeItemProps} />
    )

    return includeHeader
        ? <><TreeItem
            itemId='hdr-r'
            key='hdr-r'
            onClick={e => {
                e.preventDefault()
                e.stopPropagation()
            }}
            onKeyDown={(e) => {
                e.defaultMuiPrevented = true
                e.preventDefault()
                // e.stopPropagation()
            }}
            onFocusCapture={e => e.stopPropagation()}
            sx={{ margin: '0.5em 0 0 0', padding: 0, fontSize: settings.navigationFontSize }}
            label={(
                <Box
                    className='nav-item'
                    typography='navigation'
                    // ref={setDropRef}
                    onClick={(e) => {
                        // Prevent label from expanding/collapsing
                        e.preventDefault()
                        e.stopPropagation()
                        handleSelectHeader('hdr-r', 'workspace/requests')
                    }}

                    onMouseEnter={() => {
                        setFocused(true)
                    }}

                    onMouseLeave={() => {
                        setFocused(false)
                    }}
                // sx={{ background: isOver ? dragPositionToColor(dragDrop.dragPosition) : 'default' }}
                >
                    <Box className='nav-icon-box'><SvgIcon className='nav-folder' color='request'><RequestIcon /></SvgIcon></Box>
                    <Box className='nav-node-text' sx={{ flexGrow: 1 }}>
                        <Typography variant="navigation">Requests</Typography>
                    </Box>
                    <IconButton sx={{ flexGrow: 0, margin: 0, padding: 0, visibility: focused ? 'normal' : 'hidden' }} onClick={(e) => {
                        e.preventDefault()
                        e.stopPropagation()
                        handleShowRequestsMenu(e, 'menu-requests', EntityType.Group)
                    }}>
                        <Box className='nav-icon-context'><MoreVertIcon style={{ fontSize: settings.navigationFontSize * 1.5 }} /></Box>
                    </IconButton>
                </Box >
            )}>
            {renderRequestTreeItems()}
        </TreeItem >
        {/* Menus render outside the TreeItem so they still open while the section is collapsed */}
        <RequestsMenu />
        <RequestMenu />
        </>
        : <>
            {renderRequestTreeItems()}
            <RequestsMenu />
            <RequestMenu />
        </>
})
