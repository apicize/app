'use client'

import * as core from '@tauri-apps/api/core'
import * as dialog from '@tauri-apps/plugin-dialog'
import {
  EditableSettings, DragDropProvider, EntityType, FeedbackStore, IndexedEntityPosition, LogStore, MainPanel, Navigation, ReqwestEvent,
  SessionSaveState, DataSetContent, UpdatedNavigationEntry, WorkspaceStore, ClipboardPaylodRequest, ExecutionEvent, SessionEntity, WorkspaceInitialization,
  WorkspaceMode,
  UpdateResponse,
  EntityUpdate,
  RequestBodyInfo,
  RequestBodyMimeInfo,
  ToastSeverity,
  ClipboardDataType,
  PasswordLockType,
  LockStatusUpdate,
  CodeGenLanguage,
  ImportDocumentResponse,
  TokenInspection,
  SignatureVerification,
  LogWindowStatus,
} from '@apicize/toolkit'
import { useEffect, useState } from 'react'
import "@fontsource/roboto-mono/latin-400.css"
import '@fontsource/roboto-flex/latin-400.css'
import { ClipboardProvider } from './providers/clipboard.provider';
import { FeedbackProvider } from './providers/feedback.provider';
import { FileOperationsProvider } from './providers/file-operations.provider';
import { WorkspaceProvider } from './providers/workspace.provider';
import { ApicizeSettingsProvider } from './providers/apicize-settings.provider';
import { ConfigurableTheme } from './controls/configurable-theme';
import { OAuth2Provider } from './providers/oauth2.provider';
import { emit } from '@tauri-apps/api/event';
import { LogProvider } from './providers/log.provider';
import { CssBaseline } from '@mui/material'
import { FileDragDropProvider } from './providers/file-dragdrop.provider'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { ParameterStore, TokenResult } from '@apicize/lib-typescript'
import { openUrl } from '@tauri-apps/plugin-opener';
import { runInAction } from 'mobx'

interface WindowData {
  __TAURI_INTERNALS__: {
    metadata: {
      currentWindow: {
        label: string
      }
    }
  },
  __INIT_DATA__: WorkspaceInitialization
}

// This is defined externally via Tauri main or other boostrap application
const w = window as unknown as WindowData
const sessionId: string = w.__TAURI_INTERNALS__.metadata.currentWindow.label
const initData: WorkspaceInitialization = w.__INIT_DATA__

const feedbackStore = new FeedbackStore()
const logStore = new LogStore({
  listLogs: () => core.invoke('list_logs'),
  clearLogs: () => core.invoke('clear_logs'),
})

const workspaceStore = new WorkspaceStore(
  initData,
  feedbackStore,
  {
    close: () => {
      return core.invoke('close_workspace', {
        sessionId
      })
    },
    get: (entityType: EntityType, entityId: string) => core.invoke('get', {
      sessionId,
      entityType,
      entityId,
    }),
    setParametersPassword: (parameterStore: ParameterStore, lockType: PasswordLockType) => core.invoke('set_parameters_password', {
      sessionId,
      parameterStore,
      lockType,
    }),
    decryptParameters: (parameterStore: ParameterStore, password: string) => core.invoke('decrypt_parameters', {
      sessionId,
      parameterStore,
      password
    }),
    updateActiveEntity: (entity?: SessionEntity) => core.invoke('update_active_entity', {
      sessionId,
      entity,
    }),
    updateExpandedItems: (ids?: string[]) => core.invoke('update_expanded_items', {
      sessionId,
      ids,
    }),
    updateMode: (mode: WorkspaceMode) => core.invoke('update_mode', {
      sessionId,
      mode
    }),
    getTitle: (entityType: EntityType, entityId: string) => core.invoke('get_title', {
      sessionId,
      entityType,
      entityId
    }),
    getExecution: (requestOrGroupId: string) => core.invoke('get_execution', {
      sessionId,
      requestOrGroupId,
    }),
    getDirty: () => core.invoke('get_dirty', {
      sessionId,
    }),
    getDataSetContent: (dataSetId: string) => core.invoke<DataSetContent>('get_data_set_content', {
      sessionId,
      dataSetId,
    }),
    listParameters: (requestId?: string) => core.invoke('list_parameters', {
      sessionId,
      requestId
    }),
    getRequestActiveAuthorization: (requestId: string) => core.invoke('get_request_active_authorization', {
      sessionId,
      requestId
    }),
    add: (entityType: EntityType, relativeToId: string | null, relativePosition: IndexedEntityPosition | null, cloneFromId: string | null) =>
      core.invoke<string>('add', {
        sessionId,
        entityType,
        relativeToId,
        relativePosition,
        cloneFromId,
      }),
    clipboardPasteData: (relativeToId: string | null, relativePosition: IndexedEntityPosition | null, dataType: ClipboardDataType) =>
      core.invoke<[string, EntityType]>('clipboard_paste_data', {
        sessionId,
        relativeToId,
        relativePosition,
        dataType,
      }),
    importDocument: (fileName: string, relativeToId: string | null, relativePosition: IndexedEntityPosition | null) =>
      core.invoke<ImportDocumentResponse>('import_document', {
        sessionId,
        fileName,
        relativeToId,
        relativePosition,
      }),
    delete: (entityType: EntityType, entityId: string) => core.invoke('delete', {
      sessionId,
      entityType,
      entityId
    }),
    update: async (entityUpdate: EntityUpdate) => {
      return core.invoke<UpdateResponse>('update', {
        sessionId,
        entityUpdate,
      })
    },
    move: async (entityType: EntityType, entityId: string, relativeToId: string, relativePosition: IndexedEntityPosition) => core.invoke('move_entity', {
      sessionId,
      entityType,
      entityId,
      relativeToId,
      relativePosition,
    }),
    listLogs: () => core.invoke('list_logs'),
    clearLogs: () => core.invoke('clear_logs'),
    openLogWindow: (create: boolean) => core.invoke<LogWindowStatus>('open_log_window', { sessionId, create }),
    storeToken: (authorizationId, tokenInfo) => core.invoke('store_token', {
      authorizationId,
      tokenInfo
    }),
    clearToken: (authorizationId) => core.invoke(
      'clear_cached_authorization', { authorizationId }),
    clearAllTokens: () => core.invoke(
      'clear_all_cached_authorizations'),
    startExecution: async (requestOrGroupId: string, workbookFullName: string, singleRun: boolean) =>
      core.invoke<{ [executingRequestOrGroupId: string]: undefined }>('start_execution', { sessionId, requestOrGroupId, workbookFullName, singleRun }),
    cancelExecution: (requestOrGroupId) => core.invoke(
      'cancel_execution', { sessionId, requestOrGroupId }),
    clearExecution: (requestOrGroupId) => core.invoke(
      'clear_execution', { sessionId, requestOrGroupId }),
    getResultDetail: (execCtr) => core.invoke(
      'get_execution_result', { sessionId, execCtr }
    ),
    generateCode: (execCtr: number, language: CodeGenLanguage, includeSecrets: boolean) => core.invoke<string>(
      'generate_request_code', { sessionId, execCtr, language, includeSecrets }
    ),
    getExecutionResultViewState: (requestId) => core.invoke(
      'get_execution_result_view_state', { sessionId, requestId }
    ),
    updateExecutionResultViewState: (requestId, executionResultViewState) => core.invoke(
      'update_execution_result_view_state', { sessionId, requestId, executionResultViewState }
    ),
    getEntityType: (entityId) => core.invoke(
      'get_entity_type', { sessionId, entityId }
    ),
    findDescendantGroups: (groupId) => core.invoke(
      'find_descendant_groups', { sessionId, groupId }
    ),
    getOAuth2ClientToken: (data: { authorizationId: string }) =>
      core.invoke<TokenResult>('retrieve_oauth2_client_token', { sessionId, authorizationId: data.authorizationId }),
    getCachedTokenInfo: (authorizationId: string) =>
      core.invoke<TokenInspection | null>('get_cached_token_info', { authorizationId }),
    verifyTokenSignature: (authorizationId: string, token: string, key: string | null, secretBase64: boolean) =>
      core.invoke<SignatureVerification>('verify_token_signature', { sessionId, authorizationId, token, key, secretBase64 }),
    initializePkce: (data: { authorizationId: string }) =>
      emit('oauth2-pkce-init', data),
    closePkce: (data: { authorizationId: string }) =>
      emit('oauth2-pkce-close', data),
    refreshToken: (data: { authorizationId: string }) =>
      emit('oauth2-refresh-token', data),
    copyToClipboard: (payloadRequest: ClipboardPaylodRequest) => core.invoke(
      'copy_to_clipboard', { sessionId, payloadRequest }
    ),
    copyTextToClipboard: (text: string) => core.invoke(
      'copy_text_to_clipboard', { text }
    ),
    selectSaveFileName: async (title, defaultFileName, filters) => {
      const fileName = await dialog.save({ title, defaultPath: defaultFileName, filters })
      return (typeof fileName === 'string' && fileName.length > 0) ? fileName : null
    },
    savePayloadToFile: (payloadRequest: ClipboardPaylodRequest, fileName: string) => core.invoke(
      'save_payload_to_file', { sessionId, payloadRequest, fileName }
    ),
    getRequestBody: (requestId) => core.invoke<RequestBodyInfo>(
      'get_request_body', { sessionId, requestId }
    ),
    updateRequestBody: (requestId, body) => core.invoke<RequestBodyMimeInfo>(
      'update_request_body', { sessionId, requestId, body }
    ),
    updateRequestBodyFromClipboard: (requestId) => core.invoke<RequestBodyInfo>(
      'update_request_body_from_clipboard', { sessionId, requestId }
    ),
    openUrl: (url: string) => openUrl(url),
  },
)

export default function Home() {

  const [settings, setSettings] = useState(new EditableSettings(initData.settings))

  useEffect(() => {
    const w = getCurrentWebviewWindow()
    // Notification sent for when initialization data is available
    const unlistenInitialize = w.listen<WorkspaceInitialization>('initialize', (data) => {
      workspaceStore.initialize(data.payload)
    })
    // Notification sent on entire navigation tree update
    const unlistenNavigation = w.listen<Navigation>('navigation', (data) => {
      workspaceStore.setNavigation(data.payload)
    })
    // Toast provider
    const unlistenToast = w.listen<{ message: string, severity: ToastSeverity }>('toast', (data) => {
      feedbackStore.toast(data.payload.message, data.payload.severity)
    })
    // Notification sent on individual navigation entry update
    const unlistenNavigationEntry = w.listen<UpdatedNavigationEntry | UpdatedNavigationEntry[]>('navigation_entry', (data) => {
      workspaceStore.updateNavigationState(data.payload)
    })
    // Notification sent when the save state changes (file name change, dirty status change)
    const unlistenSaveState = w.listen<SessionSaveState>('save_state', (data) => {
      runInAction(() => {
        workspaceStore.updateSaveState(data.payload)
      })
    })
    // Notification sent when the lock status changes
    const unlistenLockStatus = w.listen<LockStatusUpdate>('lock_status', (data) => {
      runInAction(() => {
        workspaceStore.updateLockStatus(data.payload)
      })
    })    // Notification on record changes (not sent to window/session initiating the update)
    const unlistenUpdate = w.listen<EntityUpdate | EntityUpdate[]>('update', (data) => {
      runInAction(() => {
        workspaceStore.refreshFromExternalUpdate(data.payload)
      })
    })
    // Notification when saving moves query string parameters out of request URLs
    const unlistenQueryStringParamsMoved = w.listen<string[]>('query_string_params_moved', (data) => {
      workspaceStore.notifyQueryStringParamsMoved(data.payload)
    })
    // // Notification on request execution starts or stops
    // let unlistenExecution = w.listen<ExecutionStatus>('update_execution', (data) => {
    //   workspaceStore.updateExecutionStatus(data.payload)
    // })
    // Notification on request execution results
    const unlistenExecutionResults = w.listen<{ [requestOrGroupId: string]: ExecutionEvent }>('execution_event', (data) => {
      return workspaceStore.processExecutionEvents(data.payload)
    })
    // Notification on settings update
    const unlistenSettingsUpdate = w.listen<EditableSettings>('update_settings', (data) => {
      setSettings(new EditableSettings(data.payload))
    })
    const unlistenListLogs = w.listen<ReqwestEvent[]>('list_logs', () => {
      workspaceStore.listLogs().catch(console.error)
    })
    const unlistenSessionOpened = w.listen<string>('session_opened', (data) => {
      workspaceStore.notifySessionOpened(data.payload)
    })
    // Notification when the standalone Communication Logs window is displayed
    const unlistenLogWindowShown = w.listen('log_window_shown', () => {
      workspaceStore.notifyLogWindowShown()
    })

    // Show the winodow once everything is mostly set up
    const showSessionTimeout = setTimeout(() => {
      core.invoke('show_session', { sessionId }).catch(console.error)
    }, 100)

    return () => {
      clearTimeout(showSessionTimeout)
      unlistenInitialize.then(f => f()).catch(console.error)
      unlistenNavigation.then(f => f()).catch(console.error)
      unlistenToast.then(f => f()).catch(console.error)
      unlistenNavigationEntry.then(f => f()).catch(console.error)
      unlistenSaveState.then(f => f()).catch(console.error)
      unlistenLockStatus.then(f => f()).catch(console.error)
      unlistenUpdate.then(f => f()).catch(console.error)
      unlistenQueryStringParamsMoved.then(f => f()).catch(console.error)
      unlistenExecutionResults.then(f => f()).catch(console.error)
      unlistenSettingsUpdate.then(f => f()).catch(console.error)
      unlistenListLogs.then(f => f()).catch(console.error)
      unlistenSessionOpened.then(f => f()).catch(console.error)
      unlistenLogWindowShown.then(f => f()).catch(console.error)
    }
  }, [])

  return (
    <LogProvider store={logStore}>
      <ApicizeSettingsProvider settings={settings}>
        <ConfigurableTheme>
          <CssBaseline />
          <FeedbackProvider store={feedbackStore}>
            <FileOperationsProvider
              activeSessionId={sessionId}
              workspaceStore={workspaceStore}
            >
              <WorkspaceProvider store={workspaceStore}>
                <DragDropProvider>
                  <FileDragDropProvider>
                    <OAuth2Provider store={workspaceStore}>
                      <ClipboardProvider dataType={initData.clipboardDataType}>
                        <MainPanel />
                      </ClipboardProvider>
                    </OAuth2Provider>
                  </FileDragDropProvider>
                </DragDropProvider>
              </WorkspaceProvider>
            </FileOperationsProvider>
          </FeedbackProvider>
        </ConfigurableTheme >
      </ApicizeSettingsProvider >
    </LogProvider>
  )
}