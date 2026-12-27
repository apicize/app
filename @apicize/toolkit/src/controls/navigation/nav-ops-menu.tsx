import { observer } from "mobx-react-lite";
import { useWorkspace, WorkspaceMode } from "../../contexts/workspace.context";
import { ToggleButtonGroup, ToggleButton, SvgIcon, CircularProgress } from "@mui/material";
import { SxProps } from "@mui/system";
import HelpIcon from '@mui/icons-material/Help'
import SettingsIcon from '@mui/icons-material/Settings'
import LogIcon from "../../icons/log-icon";
import { ParameterLockStatus } from "@apicize/lib-typescript";
import { useApicizeSettings } from "../../contexts/apicize-settings.context";
import { useFeedback } from "../../contexts/feedback.context";

export const NavOpsMenu = observer(({ sx, orientation }: { sx?: SxProps, orientation: 'horizontal' | 'vertical' }) => {
    const workspace = useWorkspace()
    const settings = useApicizeSettings()
    const feedback = useFeedback()

    const lockStatusesError = [ParameterLockStatus.LockedInvalidEnvVar, ParameterLockStatus.LockedInvalidPassword]
    const settingsColor = (lockStatusesError.includes(workspace.vaultLockStatus) || lockStatusesError.includes(workspace.privateLockStatus))
        ? 'error'
        : (ParameterLockStatus.Locked === workspace.vaultLockStatus || ParameterLockStatus.Locked === workspace.privateLockStatus || workspace.defaults.validationWarnings.hasEntries)
            ? 'warning'
            : 'inherit'

    return <ToggleButtonGroup orientation={orientation} value={workspace.mode} sx={sx}>
        <ToggleButton size='large' title='Settings' value={WorkspaceMode.Settings} sx={{ border: 'none', padding: '8px' }} onClick={() => workspace.toggleMode(WorkspaceMode.Settings)}>
            <SettingsIcon color={settingsColor} />
        </ToggleButton>
        <ToggleButton size='large' title={workspace.logWindowOpening ? 'Opening Communication Logs...' : 'Communication Logs'} value={WorkspaceMode.Console} sx={{ border: 'none', padding: '8px' }} onClick={() => { workspace.showCommunicationLogs(settings.logsInWindow).catch(e => feedback.toastError(e)) }}>
            {
                workspace.logWindowOpening
                    ? <CircularProgress size='1.5rem' color='inherit' aria-label='Opening Communication Logs' />
                    : <SvgIcon><LogIcon /></SvgIcon>
            }
        </ToggleButton>
        <ToggleButton size='large' title='Help' value={WorkspaceMode.Help} sx={{ border: 'none', padding: '8px' }} onClick={() => { workspace.toggleNextHelpTopic() }}>
            <SvgIcon><HelpIcon /></SvgIcon>
        </ToggleButton>
    </ToggleButtonGroup>
})