import * as core from '@tauri-apps/api/core'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { CssBaseline } from '@mui/material'
import { useEffect, useState } from 'react'
import { ApicizeSettings } from '@apicize/lib-typescript'
import { ClipboardDataType, EditableSettings, FeedbackStore, LogStore, StandaloneLogViewer } from '@apicize/toolkit'
import "@fontsource/roboto-mono/latin-400.css"
import '@fontsource/roboto-flex/latin-400.css'
import { LogProvider } from './providers/log.provider'
import { ApicizeSettingsProvider } from './providers/apicize-settings.provider'
import { ConfigurableTheme } from './controls/configurable-theme'
import { FeedbackProvider } from './providers/feedback.provider'
import { ClipboardProvider } from './providers/clipboard.provider'

// Settings are provided by Tauri when the log window is created
const initSettings = (window as unknown as { __LOG_INIT_DATA__: ApicizeSettings }).__LOG_INIT_DATA__

const feedbackStore = new FeedbackStore()
const logStore = new LogStore({
  listLogs: () => core.invoke('list_logs'),
  clearLogs: () => core.invoke('clear_logs'),
})

/**
 * Standalone Communication Logs window
 */
export default function LogsPage() {
  const [settings, setSettings] = useState(new EditableSettings(initSettings))

  useEffect(() => {
    const w = getCurrentWebviewWindow()
    const unlistenSettingsUpdate = w.listen<ApicizeSettings>('update_settings', (data) => {
      setSettings(new EditableSettings(data.payload))
    })
    const showTimeout = setTimeout(() => {
      core.invoke('show_log_window').catch(console.error)
    }, 100)
    return () => {
      clearTimeout(showTimeout)
      unlistenSettingsUpdate.then(f => f()).catch(console.error)
    }
  }, [])

  return (
    <LogProvider store={logStore}>
      <ApicizeSettingsProvider settings={settings}>
        <ConfigurableTheme>
          <CssBaseline />
          <FeedbackProvider store={feedbackStore}>
            <ClipboardProvider dataType={ClipboardDataType.None}>
              <StandaloneLogViewer sx={{ display: 'flex', width: '100vw', height: '100vh' }} />
            </ClipboardProvider>
          </FeedbackProvider>
        </ConfigurableTheme>
      </ApicizeSettingsProvider>
    </LogProvider>
  )
}
