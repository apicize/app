import { Box, Checkbox, FormControl, FormControlLabel, IconButton, Stack, SvgIcon, SxProps, Theme } from "@mui/material"
import { observer } from "mobx-react-lite"
import { useLog } from "../../contexts/log.context"
import { ReqwestEvent } from "../../models/trace"
import { EditorTitle } from "../editor-title"
import LogIcon from "../../icons/log-icon"
import CloseIcon from '@mui/icons-material/Close';
import ContentCopyIcon from '@mui/icons-material/ContentCopy';
import ClearAllIcon from '@mui/icons-material/ClearAll';
import OpenInNewIcon from '@mui/icons-material/OpenInNew';
import { ReactNode, useEffect, useRef } from "react"
import { useClipboard } from "../../contexts/clipboard.context"
import { useWorkspace } from "../../contexts/workspace.context"
import { reaction, runInAction } from "mobx"
import { useFeedback } from "../../contexts/feedback.context"

/**
 * Communication Logs shown within a workbook window
 */
export const LogViewer = observer(({
    sx
}: {
    sx?: SxProps<Theme>
}) => {
    const workspace = useWorkspace()
    const feedback = useFeedback()

    useEffect(() => { workspace.nextHelpTopic = 'logs' }, [workspace])

    return <LogPanel sx={sx} actions={<>
        <IconButton color='primary' size='medium' aria-label='Open in Separate Window' title='Open in Separate Window'
            onClick={() => workspace.popOutCommunicationLogs().catch(e => feedback.toastError(e))}>
            <OpenInNewIcon fontSize='inherit' />
        </IconButton>
        <IconButton color='primary' size='medium' aria-label='Close' title='Close' onClick={() => workspace.returnToNormal()}><CloseIcon fontSize='inherit' color='error' /></IconButton>
    </>} />
})

/**
 * Communication Logs shown in a standalone window (no workbook)
 */
export const StandaloneLogViewer = observer(({
    sx
}: {
    sx?: SxProps<Theme>
}) => <LogPanel sx={sx} />)

const LogPanel = observer(({
    sx,
    actions,
}: {
    sx?: SxProps<Theme>
    actions?: ReactNode
}) => {
    const log = useLog()
    const feedback = useFeedback()
    const clipboard = useClipboard()
    const bottomRef = useRef<HTMLDivElement | null>(null);

    let ctr = 0

    useEffect(() => {
        runInAction(() => {
            log.checkInitialized()
                .catch(e => feedback.toastError(e))
        })

        const disposer = reaction(
            // Track the last event too, since length stays constant once the log is full
            () => ({ follow: log.follow, _length: log.events.length, _last: log.events[log.events.length - 1] }),
            ({ follow }) => {
                // bottomRef.current?.scrollIntoView({ behavior: 'smooth' });
                setTimeout(() => {
                    if (follow && bottomRef.current) {
                        bottomRef.current.scrollTop = bottomRef.current.scrollHeight
                    }
                }, 10)
            }
        )

        return () => disposer()
    }, [feedback, log])


    const renderEvent = (e: ReqwestEvent) => {
        switch (e.event) {
            case 'Connect':
                return <Box sx={{ position: 'relative' }} key={`console-${ctr++}`}>{e.timestamp} CONNECT {e.host}</Box>
            case 'Read':
            case 'Write':
                return <Box sx={{ position: 'relative' }} key={`console-${ctr++}`}>{e.timestamp} ${e.event.toUpperCase()} [{e.id}]
                    <Box marginLeft='3em'>
                        <pre className='log'>
                            {e.data}
                        </pre>
                    </Box>
                </Box>
            default:
                return <></>
        }
    }

    const eventsToText = () => {
        return log.events.map(e => {
            switch (e.event) {
                case 'Connect':
                    return `${e.timestamp} CONNECT ${e.host}`
                case 'Read':
                case 'Write':
                    return `${e.timestamp} ${e.event.toUpperCase()} [${e.id}]\r\n${e.data.replaceAll('\r\n', '\n').split('\n').map(l => '   ' + l).join('\r\n')}`
                default:
                    return ''
            }
        }).join('\r\n\r\n')
    }

    const clear = () => {
        log.clear()
            .catch(e => feedback.toastError(e))
    }

    const isEmpty = log.events.length === 0

    return <Stack direction='column' className='log-panel' width='100%' sx={sx}>
        <Box className='editor-panel-header' sx={{ maxWidth: 'None' }} flexGrow={0}>
            <EditorTitle icon={<SvgIcon><LogIcon /></SvgIcon>} name='Communication Logs'>
                <Box>
                    <IconButton
                        aria-label="copy text to clipboard"
                        title="Copy Text to Clipboard"
                        size='medium'
                        color='primary'
                        sx={{ marginLeft: '1rem' }}
                        disabled={isEmpty}
                        onClick={_ => {
                            clipboard.writeTextToClipboard(eventsToText()).catch(err => feedback.toastError(err))
                        }}>
                        <ContentCopyIcon />
                    </IconButton>
                    <IconButton color='primary' size='medium' aria-label='Clear' title='Clear Entries' disabled={isEmpty} onClick={() => clear()}><ClearAllIcon fontSize='inherit' color={isEmpty ? 'disabled' : 'warning'} /></IconButton>
                    {actions}
                </Box>
            </EditorTitle>
            <FormControl sx={{ justifySelf: 'end' }}>
                <FormControlLabel control={<Checkbox checked={log.follow} onChange={(e) => log.setFollow(e.target.checked)} />} label="Follow Log" />
            </FormControl>
        </Box>
        <Box className='editor-panel' display='flex' flexGrow={1} minHeight={0} bottom={0} position='relative' maxWidth='None'>
            <Stack ref={bottomRef} direction={'column'} spacing={1} className='console' paddingBottom='2em' paddingRight='2em' flexGrow='1'>
                {log.events.map(renderEvent)}
            </Stack>
        </Box>
    </Stack>
})
