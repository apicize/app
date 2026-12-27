import { action, computed, makeObservable, observable, runInAction } from "mobx"
import { ExecutionEvent, ExecutionResultViewState } from "../models/workspace/execution"
import { EditableRequest } from "../models/workspace/editable-request"
import { EditableRequestGroup } from "../models/workspace/editable-request-group"
import { EditableScenario } from "../models/workspace/editable-scenario"
import { EditableAuthorization } from "../models/workspace/editable-authorization"
import { EditableCertificate } from "../models/workspace/editable-certificate"
import { EditableProxy } from "../models/workspace/editable-proxy"
import {
    AuthorizationType,
    Request,
    RequestGroup,
    Authorization,
    ScenarioPlain,
    ProxyPlain,
    DataSet,
    WorkspaceDefaultParameters,
    BasicAuthorization,
    OAuth2ClientAuthorization,
    OAuth2PkceAuthorization,
    ApiKeyAuthorization,
    Pkcs12Certificate,
    Pkcs8PemCertificate,
    PemCertificate,
    ExecutionResultDetail,
    ValidationState,
    ExecutionState,
    Body,
    TokenResult,
    NO_SELECTION,
    ParameterLockStatus,
    ParameterStore,
    BodyType,
} from "@apicize/lib-typescript"
import { EntityType } from "../models/workspace/entity-type"
import { createContext, useContext } from "react"
import { EditableDefaults } from "../models/workspace/editable-defaults"
import { EditableDataSet } from "../models/workspace/editable-data-set"
import { EditableRequestEntry } from "../models/workspace/editable-request-entry"
import { Navigation, NavigationEntry, NavigationRequestEntry, ParamNavigationSection } from "../models/navigation"
import { WorkspaceParameters } from "../models/workspace/workspace-parameters"
import { CachedTokenInfo } from "../models/workspace/cached-token-info"
import { SignatureVerification, TokenInspection } from "../models/workspace/token-inspection"
import { RequestEditSessionType, ResultEditSessionType } from "../controls/editors/editor-types"
import { FeedbackStore, ToastSeverity } from "./feedback.context"
import { EditableSettings } from "../models/editable-settings"
import { IndexedEntityPosition } from "../models/workspace/indexed-entity-position"
import { ReqwestEvent } from "../models/trace"
import { editor } from "monaco-editor"
import { EditorMode } from "../models/editor-mode"
import { ClipboardPaylodRequest } from "../models/clipboard_payload_request"
import { getContentDispositionFileName, getSaveFileFilters, SaveFileFilter } from "../services/save-file-filters"
import { CodeGenLanguage } from "../models/code-generation"
import { RequestExecution } from "../models/request-execution"
import { IDataSetEditorTextModel, IRequestEditorTextModel, IResultEditorTextModel } from "../models/editor-text-model"
import { EditableEntityContext, UpdateResponse } from "../models/editable"
import { EntityUpdate } from "../models/updates/entity-update"
import { RequestBodyInfo, RequestBodyMimeInfo } from "../models/workspace/request-body-info"
import { DataSetContent } from "../models/updates/data-set-update"
import { ClipboardDataType } from "./clipboard.context"

/**
 * Result of opening the standalone Communication Logs window
 */
export type LogWindowStatus = 'focused' | 'created' | 'notOpen'

export enum WorkspaceMode {
    Normal = 0,
    Help = 1,
    Settings = 2,
    // Defaults = 3,
    // Warnings,
    Console = 4,
    RequestList = 5,
    ScenarioList = 6,
    AuthorizationList = 7,
    CertificateList = 8,
    ProxyList = 9,
    DataSetList = 10,
}

export type ResultsPanel = 'Info' | 'Headers' | 'Preview' | 'Text' | 'Code' | 'Details'
export type RequestPanel = 'Info' | 'Headers' | 'Query String' | 'Body' | 'Test Script' | 'Execution Parameters' | 'Warnings'
export type GroupPanel = 'Info' | 'Setup Script' | 'Execution Parameters' | 'Warnings'
export type SettingsPanel = 'Workspace Defaults' | 'Locks' | 'Application' | 'Warnings'

export type ActiveSelection = EditableRequest | EditableRequestGroup | EditableScenario |
    EditableAuthorization | EditableCertificate | EditableProxy | EditableDataSet |
    EditableDefaults
export class WorkspaceStore implements EditableEntityContext {
    private pkceTokens = new Map<string, CachedTokenInfo>()
    private indexedNavigationNames = new Map<string, string>()
    private indexedNavigationEntries = new Map<string, NavigationEntry>()
    private indexedDataNames = new Map<string, string>()

    @observable accessor dirty = false
    /**
     * Incremented when an OAuth2 token is retrieved or cleared, so token viewers can refresh
     */
    @observable accessor tokenUpdateCounter = 0
    /**
     * Set while the standalone Communication Logs window is being created
     */
    @observable accessor logWindowOpening = false
    private logWindowOpeningTimeout: ReturnType<typeof setTimeout> | null = null
    /**
     * Workbooks being opened in new windows, keyed by new session ID, indicating
     * which toolbar button ('new' or 'open') started them
     */
    @observable accessor sessionsOpening = new Map<string, 'new' | 'open'>()
    private logWindowShownCtr = 0
    @observable accessor editorCount = 0
    @observable accessor fileName = ''
    @observable accessor directory = ''
    @observable accessor displayName = ''
    @observable accessor navigation = {
        requests: [],
        scenarios: { public: [], private: [], vault: [] },
        dataSets: [],
        authorizations: { public: [], private: [], vault: [] },
        certificates: { public: [], private: [], vault: [] },
        proxies: { public: [], private: [], vault: [] }
    } as Navigation

    @observable accessor activeSelection: ActiveSelection | null = null
    // Incremented on each selection change or workspace (re)initialization so that
    // an in-flight performChangeActive can detect it has been superseded
    private activeSelectionGeneration = 0
    @observable accessor activeParameters: ActiveParameters | null = null

    // Code generation selection is a workspace-wide preference so that choosing
    // a runtime applies to every request's Code tab (and is applied
    // synchronously, avoiding a "select a language" flash on tab load).
    @observable accessor codeGenLanguage: CodeGenLanguage = CodeGenLanguage.None
    @observable accessor codeGenIncludeSecrets: boolean = false
    @observable accessor privateLockStatus: ParameterLockStatus = ParameterLockStatus.UnlockedNoPassword
    @observable accessor vaultLockStatus: ParameterLockStatus = ParameterLockStatus.UnlockedNoPassword
    public vaultEnvVarSet = false
    public privateEnvVarSet = false

    @observable accessor defaults = new EditableDefaults({
        selectedScenario: NO_SELECTION,
        selectedAuthorization: NO_SELECTION,
        selectedCertificate: NO_SELECTION,
        selectedProxy: NO_SELECTION,
        selectedData: NO_SELECTION,
    }, this)

    @observable accessor warnOnWorkspaceCreds: boolean = true
    // @updateActiveobservable accessor invalidItems = new Set<string>()

    @observable accessor requestPanel: RequestPanel = 'Info'
    @observable accessor groupPanel: GroupPanel = 'Info'
    @observable accessor settingsPanel: SettingsPanel = 'Workspace Defaults'
    @observable accessor responseOrRequest: ResponseOrRequest = ResponseOrRequest.response
    @observable accessor requestScriptMode: RequestScriptMode = RequestScriptMode.test

    @observable accessor executingRequestIDs: string[] = []

    private pendingPkceRequests = new Map<string, Map<string, boolean>>()

    @observable accessor expandedItems: string[] = []
    @observable accessor mode = WorkspaceMode.Normal;
    @observable accessor helpTopic: string | null = null
    // Parameter type (Scenario, Authorization, etc.) the active help topic was opened from, if any
    @observable accessor helpParameterType: EntityType | null = null

    @observable public accessor currentExecutionDetail: ExecutionResultDetail | null = null
    // Execution counter of the most recently requested execution detail
    private requestedExecCtr: number | null = null

    @observable public accessor hideSuccess = false
    @observable public accessor hideFailure = false
    @observable public accessor hideError = false

    private helpTopicHistory: string[] = []
    public nextHelpTopic: string | null = null

    // Request/Group edit sessions, indexed by request/group ID and then by type (body, test, etc.)
    private requestModels = new Map<string, Map<RequestEditSessionType, IRequestEditorTextModel>>()
    // Result edit sessions, indexed by request/group ID, and then by result index, and then by type
    private resultModels = new Map<string, Map<number, Map<ResultEditSessionType, IResultEditorTextModel>>>()
    // Result edit sessions, indexed by request/group ID, and then by result index, and then by type
    private dataSetModels = new Map<string, IDataSetEditorTextModel>()

    constructor(
        initialization: WorkspaceInitialization,
        private readonly feedback: FeedbackStore,
        private readonly callbacks: {
            close: () => Promise<void>,
            get: (entityType: EntityType, entityId: string) => Promise<Entity>,
            updateActiveEntity: (entity?: SessionEntity) => Promise<undefined>,
            updateExpandedItems: (ids?: string[]) => Promise<undefined>,
            updateMode: (mode: WorkspaceMode) => Promise<undefined>,
            setParametersPassword: (store: ParameterStore, lockType: PasswordLockType) => Promise<undefined>,
            decryptParameters: (store: ParameterStore, password: string) => Promise<undefined>,
            getTitle: (entityType: EntityType, id: string) => Promise<string>,
            getExecution: (requestOrGroupId: string) => Promise<RequestExecution>,
            getDirty: () => Promise<boolean>,
            listParameters: (requestId?: string) => Promise<WorkspaceParameters>,
            add: (entity: EntityType, relativeToId: string | null, relativePosition: IndexedEntityPosition | null, cloneFromId: string | null) => Promise<string>,
            update: (entity: EntityUpdate) => Promise<UpdateResponse>,
            delete: (entityType: EntityType, entityId: string) => Promise<void>,
            move: (entity: EntityType, entityId: string, relativeToId: string, relativePosition: IndexedEntityPosition) => Promise<string[]>,
            listLogs: () => Promise<ReqwestEvent[]>,
            clearLogs: () => Promise<void>,
            openLogWindow: (create: boolean) => Promise<LogWindowStatus>,
            getRequestActiveAuthorization: (id: string) => Promise<Authorization | undefined>,
            storeToken: (authorizationId: string, tokenInfo: CachedTokenInfo) => Promise<void>,
            clearToken: (authorizationId: string) => Promise<void>,
            clearAllTokens: () => Promise<void>,
            startExecution: (requestId: string, workbookFullName: string, singleRun: boolean) => Promise<{ [execuingRequestOrGroupId: string]: undefined }>,
            cancelExecution: (requestId: string) => Promise<void>,
            clearExecution: (requestOrGroupId: string) => Promise<void>,
            getExecutionResultViewState: (requestId: string) => Promise<ExecutionResultViewState>,
            updateExecutionResultViewState: (requestId: string, executionResultViewState: ExecutionResultViewState) => Promise<undefined>,
            getResultDetail: (execCtr: number) => Promise<ExecutionResultDetail>,
            generateCode: (execCtr: number, language: CodeGenLanguage, includeSecrets: boolean) => Promise<string>,
            getEntityType: (entityId: string) => Promise<EntityType | null>,
            getDataSetContent: (dataSetId: string) => Promise<DataSetContent>,
            findDescendantGroups: (groupId: string) => Promise<string[]>,
            getOAuth2ClientToken: (data: { authorizationId: string }) => Promise<TokenResult>,
            getCachedTokenInfo: (authorizationId: string) => Promise<TokenInspection | null>,
            verifyTokenSignature: (authorizationId: string, token: string, key: string | null, secretBase64: boolean) => Promise<SignatureVerification>,
            initializePkce: (data: { authorizationId: string }) => Promise<void>,
            closePkce: (data: { authorizationId: string }) => Promise<void>,
            refreshToken: (data: { authorizationId: string }) => Promise<void>,
            copyToClipboard: (payloadRequest: ClipboardPaylodRequest) => Promise<void>,
            copyTextToClipboard: (text: string) => Promise<void>,
            selectSaveFileName: (title: string, defaultFileName: string, filters: SaveFileFilter[]) => Promise<string | null>,
            savePayloadToFile: (payloadRequest: ClipboardPaylodRequest, fileName: string) => Promise<void>,
            clipboardPasteData: (relativeToId: string | null, relativePosition: IndexedEntityPosition | null, dataType: ClipboardDataType) => Promise<[string, EntityType]>,
            importDocument: (fileName: string, relativeToId: string | null, relativePosition: IndexedEntityPosition | null) => Promise<ImportDocumentResponse>,
            getRequestBody: (requestId: string) => Promise<RequestBodyInfo>,
            updateRequestBody: (requestId: string, body?: Body) => Promise<RequestBodyMimeInfo>,
            updateRequestBodyFromClipboard: (requestId: string) => Promise<RequestBodyInfo>,
            openUrl: (url: string) => Promise<void>,
        }) {
        makeObservable(this)
        this.initialize(initialization)
    }

    @action
    initialize(initialization: WorkspaceInitialization) {
        this.defaults = new EditableDefaults(initialization.defaults, this)
        this.fileName = initialization.saveState.fileName
        this.directory = initialization.saveState.directory
        this.displayName = initialization.saveState.displayName
        this.dirty = initialization.saveState.dirty
        this.editorCount = initialization.saveState.editorCount
        this.navigation = initialization.navigation
        this.privateLockStatus = initialization.privateLockStatus
        this.vaultLockStatus = initialization.vaultLockStatus
        this.privateEnvVarSet = initialization.privateEnvVarSet
        this.vaultEnvVarSet = initialization.vaultEnvVarSet

        this.updateIndexedNames()
        this.warnOnWorkspaceCreds = true
        // this.invalidItems.clear()
        this.executingRequestIDs = []
        // this.processExecutionEvents(initialization.executions)
        this.pendingPkceRequests.clear()
        this.mode = initialization.session.mode ?? WorkspaceMode.Normal
        this.helpTopic = null
        this.helpTopicHistory = []
        this.nextHelpTopic = null
        this.disposeRequestModels()
        this.disposeResultModels()
        this.disposeDataSetModels()
        this.expandedItems = initialization.session.expandedItems ?? []
        // Clear the active selection so that it is regenerated from the (re)loaded workspace
        this.activeSelectionGeneration++
        this.activeSelection = null
        if (initialization.session.activeEntity) {
            this.performChangeActive(
                initialization.session.activeEntity.entityType,
                initialization.session.activeEntity.entityId,
                undefined)
        } else {
            runInAction(() => {
                this.activeSelection = null
            })
        }

        this.helpTopic = initialization.session.helpTopic ?? null

        if (initialization.error) {
            this.feedback.toast(`Initialization error: ${initialization.error}`, ToastSeverity.Error)
        }
    }

    @action
    close() {
        return this.callbacks.close()
    }

    @action
    updateSaveState(state: SessionSaveState) {
        this.fileName = state.fileName
        this.directory = state.directory
        this.displayName = state.displayName
        this.dirty = state.dirty
        this.editorCount = state.editorCount
    }

    @action
    updateLockStatus(update: LockStatusUpdate) {
        switch (update.store) {
            case 'Vault':
                this.vaultLockStatus = update.status
                break
            case 'Private':
                this.privateLockStatus = update.status
        }
    }

    setParametersPassword(parameterStore: ParameterStore, lockType: PasswordLockType) {
        return this.callbacks.setParametersPassword(parameterStore, lockType)
    }

    decryptParameters(store: ParameterStore, password: string) {
        return this.callbacks.decryptParameters(store, password)
    }

    @action
    setMode(mode: WorkspaceMode) {
        this.mode = mode
        this.callbacks.updateMode(mode)
            .catch(e => this.feedback.toastError(e))
    }

    @action
    toggleMode(mode: WorkspaceMode) {
        const newMode = this.mode === mode
            ? WorkspaceMode.Normal
            : mode
        this.mode = newMode
        this.callbacks.updateMode(newMode)
            .catch(e => this.feedback.toastError(e))
    }

    @action
    updateExpanded(id: string | string[], isExpanded: boolean) {
        const expanded = [...this.expandedItems]
        for (const thisId of Array.isArray(id) ? id : [id]) {
            const idx = expanded.indexOf(thisId)
            if (isExpanded) {
                if (idx === -1) expanded.push(thisId)
            } else {
                if (idx !== -1) expanded.splice(idx, 1)
            }
        }
        this.expandedItems = expanded
        this.callbacks.updateExpandedItems(expanded.length > 0 ? expanded : undefined)
            .catch(err => this.feedback.toastError(err))
    }

    @action
    changeActive(type: EntityType, id: string) {
        const expandId = `${type}-${id}`
        const isExpanded = this.expandedItems.includes(expandId)
        const isAlreadyActive = this.activeSelection?.entityType === type && this.activeSelection?.id === id
        const updateExpandedToValue = type === EntityType.Group
            ? isAlreadyActive
                ? !isExpanded
                : true
            : null

        if (this.mode !== WorkspaceMode.Normal) {
            this.setMode(WorkspaceMode.Normal)
        }
        if (this.activeSelection?.entityType !== type || this.activeSelection?.id !== id) {
            this.setMode(WorkspaceMode.Normal)
            this.performChangeActive(type, id, () => {
                if (updateExpandedToValue !== null) {
                    this.updateExpanded(expandId, updateExpandedToValue)
                }
            })
        } else {
            if (updateExpandedToValue !== null) {
                this.updateExpanded(expandId, updateExpandedToValue)
            }
        }
    }

    performChangeActive(type: EntityType, id: string, onChange?: () => void) {
        const generation = ++this.activeSelectionGeneration
        const isStale = () => generation !== this.activeSelectionGeneration
        this.generateActiveSelection(id, type)
            .then((selection) => {
                // A newer selection or workspace initialization has superseded this one
                if (isStale()) return
                runInAction(() => {
                    this.mode = WorkspaceMode.Normal
                    // Trigger request body update when retrieving a request
                    if (selection.entityType === EntityType.Request && !selection.isBodyInitialized) {
                        this.callbacks.getRequestBody(id)
                            .then(bodyInfo => {
                                runInAction(() => {
                                    selection.initializeBody(bodyInfo)
                                })
                            })
                            .catch(err1 => { if (!isStale()) this.feedback.toastError(err1) })
                    }
                    this.activeSelection = selection
                    if (onChange) {
                        onChange()
                    }
                    this.callbacks.updateActiveEntity({
                        entityType: type,
                        entityId: id
                    }).catch(err1 => console.error(`Error on updateActiveEntity: ${err1}`))
                })
            })
            .catch(err => { if (!isStale()) this.feedback.toastError(err) })

    }

    @action
    clearActive() {
        this.activeSelection = null
        this.callbacks.updateActiveEntity()
            .then(() => { })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    clearActiveConditionally(entityType: EntityType, id: string) {
        if (this.activeSelection && this.activeSelection.entityType === entityType && this.activeSelection.id === id) {
            this.activeSelection = null
        }
    }

    /**
     * Display help, optionally triggering an expansion/collapse of a parameter header,
     * and recording the parameter type the help was opened from
     */
    @action
    public showHelp(newHelpTopic: string, expandHeaderId: string | null = null, updateHistory = true, helpParameterType: EntityType | null = null) {
        this.helpParameterType = helpParameterType
        if (expandHeaderId) {
            const isExpanded = this.expandedItems.includes(expandHeaderId)
            const updateExpandedToValue = (this.mode === WorkspaceMode.Help && this.helpTopic === newHelpTopic)
                ? !isExpanded
                : true
            if (updateExpandedToValue !== isExpanded) {
                this.updateExpanded(expandHeaderId, updateExpandedToValue)
            }
        }

        if (newHelpTopic != this.helpTopic) {
            if (updateHistory && this.helpTopic) {
                const newHistory = [...this.helpTopicHistory]
                if (newHistory.length > 10) {
                    newHistory.pop()
                }
                newHistory.push(this.helpTopic)
                this.helpTopicHistory = newHistory
            }
            this.nextHelpTopic = null
        }

        setTimeout(() => {
            runInAction(() => {
                try {
                    this.helpTopic = newHelpTopic
                    this.mode = WorkspaceMode.Help
                } catch (e) {
                    this.feedback.toastError(e)
                }
            })
        }, 100)
    }

    @action toggleNextHelpTopic() {
        if (this.mode === WorkspaceMode.Help) {
            this.mode = WorkspaceMode.Normal
            this.callbacks.updateMode(this.mode)
                .catch(e => this.feedback.toastError(e))
        } else {
            this.showHelp(
                (this.nextHelpTopic && this.nextHelpTopic.length > 0) ? this.nextHelpTopic : 'index'
            )
        }
    }

    @action
    public returnToNormal() {
        this.mode = WorkspaceMode.Normal
    }

    @computed
    public get hasHistory(): boolean {
        return this.helpTopicHistory.length > 0
    }

    @action
    public helpBack() {
        const lastTopic = this.helpTopicHistory.pop()
        if (lastTopic) {
            this.showHelp(lastTopic, null, false)
        }
    }

    @computed
    public get allowHelpContents() {
        return this.helpTopic !== 'contents'
    }

    @computed
    public get allowHelpBack() {
        return this.helpTopicHistory.length > 0
    }

    // Additional computed values for performance optimization
    @computed
    public get hasExecutingRequests(): boolean {
        return this.executingRequestIDs.length > 0
    }

    @computed
    public get executingRequestCount(): number {
        return this.executingRequestIDs.length
    }

    @computed
    public get hasActiveSelection(): boolean {
        return this.activeSelection !== null
    }

    @computed
    public get isRequestSelected(): boolean {
        return this.activeSelection instanceof EditableRequest
    }

    @computed
    public get isGroupSelected(): boolean {
        return this.activeSelection instanceof EditableRequestGroup
    }

    @computed
    public get canShowRequestPanel(): boolean {
        return this.activeSelection instanceof EditableRequest ||
            this.activeSelection instanceof EditableRequestGroup
    }

    getNavigationName(id: string) {
        return this.indexedNavigationNames.get(id) ?? '(Unnamed)'
    }

    getDataName(id: string) {
        return this.indexedDataNames.get(id) ?? '(Unnamed)'
    }

    private updateIndexedNames() {
        this.indexedNavigationNames.clear()
        this.indexedNavigationEntries.clear()

        const updateFromRequest = (entry: NavigationRequestEntry) => {
            this.indexedNavigationNames.set(entry.id, entry.name)
            this.indexedNavigationEntries.set(entry.id, entry)
            if (entry.children) {
                for (const child of entry.children) {
                    updateFromRequest(child)
                }
            }
        }

        const updateFromSection = (section: ParamNavigationSection) => {
            for (const entry of section.public) {
                this.indexedNavigationNames.set(entry.id, entry.name)
                this.indexedNavigationEntries.set(entry.id, entry)
            }
            for (const entry of section.private) {
                this.indexedNavigationNames.set(entry.id, entry.name)
                this.indexedNavigationEntries.set(entry.id, entry)
            }
            for (const entry of section.vault) {
                this.indexedNavigationNames.set(entry.id, entry.name)
                this.indexedNavigationEntries.set(entry.id, entry)
            }
        }

        for (const entry of this.navigation.requests) {
            updateFromRequest(entry)
        }
        updateFromSection(this.navigation.scenarios)
        updateFromSection(this.navigation.authorizations)
        updateFromSection(this.navigation.certificates)
        updateFromSection(this.navigation.proxies)
        for (const entry of this.navigation.dataSets) {
            this.indexedNavigationNames.set(entry.id, entry.name)
            this.indexedNavigationEntries.set(entry.id, entry)
        }
    }

    @action
    setNavigation(navigation: Navigation) {
        this.navigation = navigation
        this.updateIndexedNames()

        // If the active request/group is no longer in navigation (i.e. it was deleted), clear it
        // now rather than re-rendering its editor, which would query the backend for a missing entity
        if (this.activeSelection
            && [EntityType.RequestEntry, EntityType.Request, EntityType.Group].includes(this.activeSelection.entityType)
            && !this.indexedNavigationEntries.has(this.activeSelection.id)) {
            this.activeSelection = null
        }

        // When updating all of navigation, we should just redraw parameter lists being displayed
        if (this.mode === WorkspaceMode.Settings || (
            this.activeSelection && [EntityType.RequestEntry, EntityType.Request, EntityType.Group].includes(this.activeSelection.entityType)
        )) {
            this.clearParameterList()
        }

        // Ensure the currently active entry still exists
        if (this.activeSelection) {
            const entityType = this.activeSelection.entityType
            const id = this.activeSelection.id
            this.callbacks.getEntityType(id)
                .then(entity => { if (!entity) this.clearActiveConditionally(entityType, id) })
                .catch(e => this.feedback.toastError(e))
        }
    }

    @action
    updateNavigationState(notification: UpdatedNavigationEntry | UpdatedNavigationEntry[]) {
        const processEntry = (entry: UpdatedNavigationEntry) => {
            if (entry.entityType === EntityType.Defaults) {
                this.defaults.validationState = entry.validationState
            } else {
                const match = this.indexedNavigationEntries.get(entry.id)
                if (match) {
                    match.name = entry.disabled ? entry.name : entry.name
                    match.validationState = entry.validationState
                    match.executionState = entry.executionState
                    match.disabled = entry.disabled
                    match.parameterStore = entry.parameterStore
                    match.encrypted = entry.encrypted
                }
            }
        }
        if (Array.isArray(notification)) {
            for (const entry of notification) {
                processEntry(entry)
            }
        } else {
            processEntry(notification)
        }
    }

    @action
    setExpandedItems(expandedItems: string[]) {
        this.expandedItems = expandedItems
    }

    async generateActiveSelection(
        id: string,
        type: EntityType,
    ) {
        switch (type) {
            case EntityType.RequestEntry:
            case EntityType.Request:
            case EntityType.Group:
                return await this.getRequestEntry(id)
            case EntityType.Scenario:
                return await this.getScenario(id)
            case EntityType.Authorization:
                return await this.getAuthorization(id)
            case EntityType.Certificate:
                return await this.getCertificate(id)
            case EntityType.DataSet:
                return await this.getDataSet(id)
            case EntityType.Proxy:
                return await this.getProxy(id)
            case EntityType.Defaults:
                return this.defaults
            default:
                throw new Error(`Unhandled selection type: ${type satisfies never}`)
        }
    }

    async getRequestEntry(id: string) {
        switch (this.activeSelection?.entityType) {
            case EntityType.Request:
            case EntityType.Group:
                if (this.activeSelection.id === id) {
                    return this.activeSelection
                }
                break
        }

        const result = await this.callbacks.get(EntityType.RequestEntry, id)

        if (!result) {
            throw new Error(`Request Entry ID "${id}" is not valid`)
        }

        if (result.entityTypeName === EntityTypeName.RequestEntry) {
            const execution = await this.callbacks.getExecution(id)
            const executionResultViewState = await this.callbacks.getExecutionResultViewState(id)
            if (result.request) {
                return new EditableRequest(result.request, this, executionResultViewState, execution)
            }
            if (result.group) {
                return new EditableRequestGroup(result.group, this, executionResultViewState, execution)
            }
        }

        throw new Error(`Entity is not a request or group ${id} (${result.entityTypeName})`)
    }

    getResponseTitle(id: string) {
        return this.callbacks.getTitle(EntityType.Request, id)
    }

    @action
    addRequest(relativeToId: string | null, relativePosition: IndexedEntityPosition, cloneFromId: string | null) {
        this.callbacks.add(EntityType.Request, relativeToId, relativePosition, cloneFromId)
            .then(id => {
                if (relativeToId && relativePosition === IndexedEntityPosition.Under) {
                    this.updateExpanded(`${EntityType.Group}-${relativeToId}`, true)
                }
                this.changeActive(EntityType.Request, id)
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    deleteRequestOrGroup(id: string) {
        this.callbacks.delete(EntityType.Request, id)
            .then(() => {
                this.clearActiveConditionally(EntityType.Request, id)
                this.disposeRequestModels(id)
                this.disposeResultModels(id)
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    moveRequest(requestId: string, relativeToId: string, relativePosition: IndexedEntityPosition) {
        if (relativePosition === IndexedEntityPosition.Under) {
            this.updateExpanded(`${EntityType.Group}-${relativeToId}`, true)
        }
        this.callbacks.move(EntityType.Request, requestId, relativeToId, relativePosition)
            .then(parentIds => {
                this.updateExpanded(parentIds.map(pid => `${EntityType.Group}-${pid}`), true)
            })
            .catch(e => this.feedback.toastError(e))
    }

    getRequestActiveAuthorization(request: EditableRequestEntry) {
        return this.callbacks.getRequestActiveAuthorization(request.id)
    }

    @action
    addGroup(relativeToId: string | null, relativePosition: IndexedEntityPosition, cloneFromId: string | null) {
        this.callbacks.add(EntityType.Group, relativeToId, relativePosition, cloneFromId)
            .then(id => {
                if (relativeToId && relativePosition === IndexedEntityPosition.Under) {
                    this.updateExpanded(`${EntityType.Group}-${relativeToId}`, true)
                }
                this.changeActive(EntityType.Group, id)
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    moveGroup(groupId: string, relativeToId: string, relativePosition: IndexedEntityPosition) {
        if (relativePosition === IndexedEntityPosition.Under) {
            this.updateExpanded(`${EntityType.Group}-${relativeToId}`, true)
        }
        this.callbacks.move(EntityType.Group, groupId, relativeToId, relativePosition)
            .then(parentIds => {
                this.updateExpanded(parentIds.map(pid => `${EntityType.Group}-${pid}`), true)
            })
            .catch(e => this.feedback.toastError(e))
    }

    collectDescendantIds(groupId: string): Set<string> {
        const findGroup = (entries: NavigationRequestEntry[]): NavigationRequestEntry | null => {
            for (const entry of entries) {
                if (entry.id === groupId) return entry
                if (entry.children) {
                    const found = findGroup(entry.children)
                    if (found) return found
                }
            }
            return null
        }
        const group = findGroup(this.navigation.requests)
        if (!group?.children) return new Set()
        const ids = new Set<string>()
        const collect = (entries: NavigationRequestEntry[]) => {
            for (const entry of entries) {
                ids.add(entry.id)
                if (entry.children) collect(entry.children)
            }
        }
        collect(group.children)
        return ids
    }

    async getScenario(id: string) {
        const result = await this.callbacks.get(EntityType.Scenario, id)
        if (result.entityTypeName === EntityTypeName.Scenario) {
            return new EditableScenario(result, this)
        }
        throw new Error(`Invalid scenario ${id}`)
    }

    getScenarioTitle(id: string) {
        return this.callbacks.getTitle(EntityType.Scenario, id)
    }

    @action
    addScenario(relativeToId: string, relativePosition: IndexedEntityPosition, cloneFromId: string | null) {
        this.callbacks.add(
            EntityType.Scenario,
            relativeToId,
            relativePosition,
            cloneFromId)
            .then(id => {
                this.changeActive(EntityType.Scenario, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    async pasteFromClipboard(relativeToId: string | null, relativePosition: IndexedEntityPosition, dataType: ClipboardDataType) {
        try {
            const [id, entityType] = await this.callbacks.clipboardPasteData(relativeToId, relativePosition, dataType)
            this.changeActive(entityType, id)
            this.clearParameterList()
        } catch (e) {
            this.feedback.toastError(e)
        }
    }

    @action
    async importDocument(fileName: string, relativeToId: string | null, relativePosition: IndexedEntityPosition) {
        try {
            const result = await this.callbacks.importDocument(fileName, relativeToId, relativePosition)
            this.changeActive(result.entityType, result.id)
            this.clearParameterList()
            this.feedback.toast(result.entityType === EntityType.Scenario
                ? 'Imported scenario'
                : `Imported ${result.requestCount} request${result.requestCount === 1 ? '' : 's'}`, ToastSeverity.Success)
        } catch (e) {
            this.feedback.toastError(e)
        }
    }

    @action
    deleteScenario(id: string) {
        this.callbacks.delete(EntityType.Scenario, id)
            .then(() => {
                this.clearActiveConditionally(EntityType.Scenario, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    moveScenario(scenarioId: string, relativeToId: string, relativePosition: IndexedEntityPosition) {
        this.callbacks.move(EntityType.Scenario, scenarioId, relativeToId, relativePosition)
            .then(parentIds => {
                this.updateExpanded(parentIds.map(parentId => `hdr-${EntityType.Scenario}-${parentId}`), true)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    async getAuthorization(id: string) {
        const result = await this.callbacks.get(EntityType.Authorization, id)
        if (result.entityTypeName === EntityTypeName.Authorization) {
            return new EditableAuthorization(result, this)
        }
        throw new Error(`Invalid authorization ${id}`)
    }

    getAuthorizationTitle(id: string) {
        return this.callbacks.getTitle(EntityType.Authorization, id)
    }

    @action
    addAuthorization(relativeToId: string, relativePosition: IndexedEntityPosition, cloneFromId: string | null) {
        this.callbacks.add(
            EntityType.Authorization,
            relativeToId,
            relativePosition,
            cloneFromId)
            .then(id => {
                this.changeActive(EntityType.Authorization, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    deleteAuthorization(id: string) {
        this.callbacks.delete(EntityType.Authorization, id)
            .then(() => {
                this.clearActiveConditionally(EntityType.Authorization, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    moveAuthorization(authorizationId: string, relativeToId: string, relativePosition: IndexedEntityPosition) {
        this.callbacks.move(EntityType.Authorization, authorizationId, relativeToId, relativePosition)
            .then(parentIds => {
                this.updateExpanded(parentIds.map(parentId => `hdr-${EntityType.Authorization}-${parentId}`), true)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    async getCertificate(id: string) {
        const result = await this.callbacks.get(EntityType.Certificate, id)
        if (result.entityTypeName === EntityTypeName.Certificate) {
            return new EditableCertificate(result, this)
        }
        throw new Error(`Invalid certificate ${id}`)
    }

    getCertificateTitle(id: string) {
        return this.callbacks.getTitle(EntityType.Certificate, id)
    }

    @action
    addCertificate(relativeToId: string, relativePosition: IndexedEntityPosition, cloneFromId: string | null) {
        this.callbacks.add(
            EntityType.Certificate,
            relativeToId,
            relativePosition,
            cloneFromId
        )
            .then(id => {
                this.changeActive(EntityType.Certificate, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    deleteCertificate(id: string) {
        this.callbacks.delete(EntityType.Certificate, id)
            .then(() => {
                this.clearActiveConditionally(EntityType.Certificate, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    moveCertificate(certifiateId: string, relativeToId: string, relativePosition: IndexedEntityPosition) {
        this.callbacks.move(EntityType.Certificate, certifiateId, relativeToId, relativePosition)
            .then(parentIds => {
                this.updateExpanded(parentIds.map(parentId => `hdr-${EntityType.Certificate}-${parentId}`), true)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    async getProxy(id: string) {
        const result = await this.callbacks.get(EntityType.Proxy, id)
        if (result.entityTypeName === EntityTypeName.Proxy) {
            return new EditableProxy(result, this)
        }
        throw new Error(`Invalid proxy ${id}`)
    }

    getProxyTitle(id: string) {
        return this.callbacks.getTitle(EntityType.Proxy, id)
    }

    @action
    addProxy(relativeToId: string, relativePosition: IndexedEntityPosition, cloneFromId: string | null) {
        this.callbacks.add(
            EntityType.Proxy,
            relativeToId,
            relativePosition,
            cloneFromId)
            .then(id => {
                this.changeActive(EntityType.Proxy, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    deleteProxy(id: string) {
        this.callbacks.delete(EntityType.Proxy, id)
            .then(() => {
                this.clearActiveConditionally(EntityType.Proxy, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    moveProxy(proxyId: string, relativeToId: string, relativePosition: IndexedEntityPosition) {
        this.callbacks.move(EntityType.Proxy, proxyId, relativeToId, relativePosition)
            .then(parentIds => {
                this.updateExpanded(parentIds.map(parentId => `hdr-${EntityType.Proxy}-${parentId}`), true)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    addDataSet(relativeToId: string | null, relativePosition: IndexedEntityPosition, cloneFromId: string | null) {
        this.callbacks.add(EntityType.DataSet, relativeToId, relativePosition, cloneFromId)
            .then(id => {
                if (relativeToId && relativePosition === IndexedEntityPosition.Under) {
                    this.updateExpanded(`${EntityType.Group}-${relativeToId}`, true)
                }
                this.changeActive(EntityType.DataSet, id)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    deleteDataSet(id: string) {
        this.callbacks.delete(EntityType.DataSet, id)
            .then(() => {
                this.clearActiveConditionally(EntityType.DataSet, id)
                this.clearParameterList()
                this.disposeDataSetModels(id)
            })
            .catch(e => this.feedback.toastError(e))
    }

    @action
    moveDataSet(id: string, relativeToId: string, relativePosition: IndexedEntityPosition) {
        this.callbacks.move(EntityType.DataSet, id, relativeToId, relativePosition)
            .then(parentIds => {
                this.updateExpanded(parentIds.map(pid => `${EntityType.Group}-${pid}`), true)
                this.clearParameterList()
            })
            .catch(e => this.feedback.toastError(e))
    }


    async getDataSet(id: string) {
        const [result, content] = await Promise.all([
            this.callbacks.get(EntityType.DataSet, id),
            this.callbacks.getDataSetContent(id)
        ])
        if (result.entityTypeName === EntityTypeName.DataSet) {
            return new EditableDataSet(result, this, content)
        }
        throw new Error(`Invalid data set ${id}`)
    }

    /**
     * Initialize the parameters list
     * @returns 
     */
    initializeParameterList(requestOrGroupId: string | null) {
        this.callbacks.listParameters(requestOrGroupId ?? undefined)
            .then(parameters => runInAction(() => {
                this.activeParameters = {
                    requestOrGroupId,
                    parameters
                }
            }))
            .catch(e => this.feedback.toastError(e))
    }

    /**
     * Reset parameter list to force a re-render
     */
    @action
    clearParameterList() {
        this.activeParameters = null
    }

    /**
     * Retrieve execution result view state
     * @param requestOrGroupId
     */
    @action
    async getExecutionResultViewState(requestOrGroupId: string) {
        try {
            return await this.callbacks.getExecutionResultViewState(requestOrGroupId)
        } catch (e) {
            this.feedback.toastError(e)
        }
    }

    /**
     * Retrieve execution result view state
     * @param execCtr 
     */
    @action
    updateExecutionResultViewState(requestOrGroupId: string, executionResultViewState: ExecutionResultViewState) {
        this.callbacks.updateExecutionResultViewState(requestOrGroupId, executionResultViewState)
            .catch(e => this.feedback.toastError(e))
    }

    /**
     * Updates execution detail
     * @param execCtr 
     */
    @action
    updateExecutionDetail(execCtr: number) {
        this.currentExecutionDetail = null
        this.requestedExecCtr = execCtr
        this.callbacks.getResultDetail(execCtr)
            .then((d: ExecutionResultDetail) => runInAction(() => {
                if (this.requestedExecCtr === execCtr) {
                    this.currentExecutionDetail = d
                }
            }))
            .catch(e => {
                // Results from superseded executions are pruned, ignore errors for stale requests
                if (this.requestedExecCtr === execCtr) {
                    this.feedback.toastError(e)
                }
            })
    }

    @action
    processExecutionEvents(events: { [requestOrGroupId: string]: ExecutionEvent }) {
        for (const [requestOrGroupId, event] of Object.entries(events)) {
            this.getRequestEntry(requestOrGroupId)
                .then(r => runInAction(() => {
                    r.processExecutionEvent(event)
                    if (this.activeSelection?.id === r.id && r.selectedResultMenuItem !== null) {
                        this.updateExecutionDetail(r.selectedResultMenuItem.execCtr)
                    }
                    if (event.eventType === 'complete' || event.eventType === 'reset') {
                        const activeExecCtrs = new Set(event.menu.map(m => m.execCtr))
                        for (const execCtr of Object.keys(event.activeSummaries)) {
                            activeExecCtrs.add(parseInt(execCtr))
                        }
                        this.pruneResultModels(requestOrGroupId, activeExecCtrs)
                    }
                }))
                .catch(e => this.feedback.toastError(e))
            const navigation = this.indexedNavigationEntries.get(requestOrGroupId) ?? null
            if (navigation) {
                navigation.executionState = event.executionState
            }
        }
    }

    @action
    async startExecution(requestOrGroupId: string, singleRun: boolean = false) {
        let requestEntry: EditableRequestEntry | null = null
        try {
            try {
                requestEntry = await this.getRequestEntry(requestOrGroupId)
            } catch (e) {
                this.feedback.toastError(e)
                return
            }
            if (!requestEntry) throw new Error(`Invalid ID ${requestOrGroupId}`)

            requestEntry.startExecution()

            // Check if PKCE and initialize PKCE flow, queuing request upon completion
            const auth = await this.getRequestActiveAuthorization(requestEntry)
            if (auth && !('data' in auth) && auth.type === AuthorizationType.OAuth2Pkce) {
                const tokenInfo = this.pkceTokens.get(auth.id)
                if (tokenInfo === undefined) {
                    this.addPendingPkceRequest(auth.id, requestOrGroupId, singleRun)
                    this.callbacks.initializePkce({
                        authorizationId: auth.id
                    }).catch(err => this.feedback.toastError(err))
                    return
                } else if (tokenInfo.expiration) {
                    const nowInSec = Date.now() / 1000
                    if (tokenInfo.expiration - nowInSec < 3) {
                        this.addPendingPkceRequest(auth.id, requestOrGroupId, singleRun)
                        this.callbacks.refreshToken({
                            authorizationId: auth.id
                        }).catch(err => this.feedback.toastError(err))
                        return
                    }
                }
            }

            const idx = this.executingRequestIDs.indexOf(requestOrGroupId)
            if (idx === -1) {
                this.executingRequestIDs.push(requestOrGroupId)
            }
            await this.callbacks.startExecution(
                requestOrGroupId,
                this.fileName,
                singleRun)
            this.disposeResultModels(requestOrGroupId)
        } catch (error) {
            const msg = `${error}`
            const asWarning = msg == 'Cancelled' || msg == 'No results returned'
            this.feedback.toast(msg, asWarning ? ToastSeverity.Warning : ToastSeverity.Error)
        } finally {
            if (requestEntry && requestEntry.isRunning) {
                requestEntry.stopExecution()
            }
            const idx = this.executingRequestIDs.indexOf(requestOrGroupId)
            if (idx !== -1) {
                this.executingRequestIDs.splice(idx, 1)
            }
        }
    }

    @action
    async cancelExecution(requestOrGroupId: string) {
        const request = await this.getRequestEntry(requestOrGroupId)
        request.isRunning = false

        const idx = this.executingRequestIDs.indexOf(requestOrGroupId)
        if (idx !== -1) {
            this.executingRequestIDs.splice(idx, 1)
        }
        return this.callbacks.cancelExecution(requestOrGroupId)
    }

    @action
    clearExecution(requestOrGroupId: string) {
        return this.callbacks.clearExecution(requestOrGroupId)
    }

    @action
    async clearToken(authorizationId: string) {
        await this.callbacks.clearToken(authorizationId)
        this.pkceTokens.delete(authorizationId)
        this.notifyTokenUpdated()
    }

    @action getOAuth2ClientToken(authorizationId: string): Promise<TokenResult> {
        return this.callbacks.getOAuth2ClientToken({ authorizationId })
            .then(result => {
                this.notifyTokenUpdated()
                return result
            })
    }

    @action
    notifyTokenUpdated() {
        this.tokenUpdateCounter++
    }

    getCachedTokenInfo(authorizationId: string) {
        return this.callbacks.getCachedTokenInfo(authorizationId)
    }

    verifyTokenSignature(authorizationId: string, token: string, key: string | null, secretBase64: boolean) {
        return this.callbacks.verifyTokenSignature(authorizationId, token, key, secretBase64)
    }

    @action
    changeRequestPanel(panel: RequestPanel) {
        if (panel) {
            this.requestPanel = panel
        }
    }

    @action
    changeGroupPanel(panel: GroupPanel) {
        if (panel) {
            this.groupPanel = panel
        }
    }

    @action
    changeResponseOrRequest(value: ResponseOrRequest) {
        if (value) {
            this.responseOrRequest = value
        }
    }

    @action
    changeRequestScriptMode(value: RequestScriptMode) {
        if (value) {
            this.requestScriptMode = value
        }
    }

    @action
    changeSettingsPanel(panel: SettingsPanel) {
        if (panel) {
            this.settingsPanel = panel
        }
    }

    @action
    initializePkce(authorizationId: string) {
        this.callbacks.initializePkce({
            authorizationId
        }).catch(err => this.feedback.toastError(err))
    }

    /**
     * Update the PKCE authorization and execute any pending requests
     * @param authorizationId 
     * @param accessToken 
     * @param refreshToken 
     * @param expiration 
     */
    @action
    async updatePkceAuthorization(authorizationId: string, accessToken: string, refreshToken: string | undefined, expiration: number | undefined) {
        const auth = await this.getAuthorization(authorizationId)
        if (!auth) {
            throw new Error('Invalid authorization ID')
        }
        const pendingRequests = [...(this.pendingPkceRequests.get(authorizationId)?.entries() ?? [])]
        this.pendingPkceRequests.delete(authorizationId)

        await this.callbacks.closePkce({ authorizationId })

        const tokenInfo = { accessToken, expiration, refreshToken }
        await this.callbacks.storeToken(authorizationId, tokenInfo)
        this.pkceTokens.set(authorizationId, tokenInfo)
        this.notifyTokenUpdated()

        // Execute pending requests
        for (const [requestOrGroupId, singleRun] of pendingRequests) {
            await this.startExecution(requestOrGroupId, singleRun)
        }
    }

    /**
     * Track any requests that should be executed when a PKCE authorization is completed
     * @param authorizationId 
     * @param requestOrGroupId 
     * @param runs 
     */
    private addPendingPkceRequest(authorizationId: string, requestOrGroupId: string, singleRun: boolean) {
        const pendingForAuth = this.pendingPkceRequests.get(authorizationId)
        if (pendingForAuth) {
            pendingForAuth.set(requestOrGroupId, singleRun)
        } else {
            this.pendingPkceRequests.set(authorizationId,
                new Map([[requestOrGroupId, singleRun]]))
        }
    }

    /**
     * Cancel any pending requests
     * @param authorizationId 
     */
    @action
    cancelPendingPkceAuthorization(authorizationId: string) {
        const pending = this.pendingPkceRequests.get(authorizationId)
        if (pending) {
            for (const requestOrGroupId of pending.keys()) {
                this.cancelExecution(requestOrGroupId)
                    .catch((e) => this.feedback.toastError(e))
            }
        }
        this.pendingPkceRequests.set(authorizationId, new Map())
    }

    /**
     * Returns edit model if exists for the specified request/group
     * Note:  request.body should already be initialized when this is called
     * @param requestId
     * @param type 
     * @returns 
     */
    getRequestEditModel(request: EditableRequest | EditableRequestGroup, type: RequestEditSessionType, mode: EditorMode): IRequestEditorTextModel {
        const requestId = request.id

        const models = this.requestModels.get(requestId)
        if (models) {
            const model = models.get(type)
            if (model) {
                if (model.getLanguageId() as EditorMode === mode && !model.isDisposed()) {
                    return model
                }
                // Replaced by a model for the new language (editors detach disposed models)
                models.delete(type)
                model.dispose()
            }
        }

        let text: string
        if (type === RequestEditSessionType.Test && request.entityType === EntityType.Request) {
            text = request.test
        } else if (type === RequestEditSessionType.Body && request.entityType === EntityType.Request) {
            if (!request.isBodyInitialized) {
                throw new Error('Body is not yet initialized')
            }
            // TODO GRAPHQL - SET TEXT PROPERLY FOR GRAPHQL QUERY AND EXTENSIONS
            if (request.body && request.body.type !== BodyType.GraphQL && typeof request.body.data === 'string') {
                text = request.body.data
            } else {
                text = ''
            }
        } else if (type === RequestEditSessionType.Setup) {
            text = request.setup
        } else {
            throw new Error(`Invalid edit model type "${type}"`)
        }

        const model = editor.createModel(text, mode) as IRequestEditorTextModel
        model.requestId = requestId
        model.type = type
        if (models) {
            models.set(type, model)
        } else {
            this.requestModels.set(requestId, new Map([[type, model]]))
        }
        return model
    }

    /**
    * Returns the cached view model for the specified result, generating its text only when
    * the model is first created, the result detail is refreshed, or formatting settings change
    * @param detail
    * @param type
    * @param mode
    * @param getText generates the (formatted) text to display
    * @param formatKey identifies formatting settings used by getText
    * @returns
    */
    getResultEditModel(
        detail: ExecutionResultDetail,
        type: ResultEditSessionType,
        mode: EditorMode,
        getText: () => string,
        formatKey: string = ''): editor.ITextModel {
        let requestModels = this.resultModels.get(detail.id)
        if (!requestModels) {
            requestModels = new Map()
            this.resultModels.set(detail.id, requestModels)
        }
        let entries = requestModels.get(detail.execCtr)
        if (!entries) {
            entries = new Map()
            requestModels.set(detail.execCtr, entries)
        }
        const existing = entries.get(type)
        if (existing && !existing.isDisposed()) {
            if (existing.source !== detail || existing.formatKey !== formatKey) {
                // Update in place so any editor showing the model keeps it
                existing.setValue(getText())
                existing.source = detail
                existing.formatKey = formatKey
            }
            if (existing.getLanguageId() !== (mode as string)) {
                editor.setModelLanguage(existing, mode)
            }
            return existing
        }

        const model = editor.createModel(getText(), mode) as IResultEditorTextModel
        model.resultId = detail.id
        model.execCtr = detail.execCtr
        model.type = type
        model.source = detail
        model.formatKey = formatKey
        entries.set(type, model)
        return model
    }

    /**
     * Returns a read-only Monaco model for displaying generated code. Unlike
     * getResultEditModel, the text is supplied by the caller (fetched from the
     * backend) rather than derived from the result detail. The model is reused
     * across language changes, updating its contents and syntax mode in place.
     */
    getGeneratedCodeModel(detail: ExecutionResultDetail, mode: EditorMode, code: string): editor.ITextModel {
        let requestModels = this.resultModels.get(detail.id)
        if (!requestModels) {
            requestModels = new Map()
            this.resultModels.set(detail.id, requestModels)
        }
        let entries = requestModels.get(detail.execCtr)
        if (!entries) {
            entries = new Map()
            requestModels.set(detail.execCtr, entries)
        }
        const existing = entries.get(ResultEditSessionType.GeneratedCode)
        if (existing && !existing.isDisposed()) {
            if (existing.getValue() !== code) {
                existing.setValue(code)
            }
            // eslint-disable-next-line @typescript-eslint/no-unsafe-enum-comparison
            if (existing.getLanguageId() !== mode) {
                editor.setModelLanguage(existing, mode)
            }
            return existing
        }

        const model = editor.createModel(code, mode) as IResultEditorTextModel
        model.resultId = detail.id
        model.execCtr = detail.execCtr
        model.type = ResultEditSessionType.GeneratedCode
        model.source = detail
        model.formatKey = ''
        entries.set(ResultEditSessionType.GeneratedCode, model)
        return model
    }

    /**
     * Dispose of cached request edit models, for one request/group or all of them
     * @param requestOrGroupId
     */
    private disposeRequestModels(requestOrGroupId?: string) {
        const toDispose = requestOrGroupId === undefined
            ? [...this.requestModels.values()]
            : [this.requestModels.get(requestOrGroupId)]
        for (const models of toDispose) {
            for (const model of models?.values() ?? []) {
                model.dispose()
            }
        }
        if (requestOrGroupId === undefined) {
            this.requestModels.clear()
        } else {
            this.requestModels.delete(requestOrGroupId)
        }
    }

    /**
     * Dispose of cached data set edit models, for one data set or all of them
     * @param dataSetId
     */
    private disposeDataSetModels(dataSetId?: string) {
        const toDispose = dataSetId === undefined
            ? [...this.dataSetModels.values()]
            : [this.dataSetModels.get(dataSetId)]
        for (const model of toDispose) {
            model?.dispose()
        }
        if (dataSetId === undefined) {
            this.dataSetModels.clear()
        } else {
            this.dataSetModels.delete(dataSetId)
        }
    }

    /**
     * Dispose of cached result view models for a request/group whose execution counters
     * are no longer active (i.e. replaced by a subsequent execution).  Models currently
     * displayed in an editor are retained.
     * @param requestOrGroupId
     * @param activeExecCtrs
     */
    private pruneResultModels(requestOrGroupId: string, activeExecCtrs: Set<number>) {
        const requestModels = this.resultModels.get(requestOrGroupId)
        if (!requestModels) {
            return
        }
        for (const [execCtr, entries] of requestModels) {
            if (activeExecCtrs.has(execCtr)) {
                continue
            }
            for (const [type, model] of entries) {
                if (model.isDisposed() || !model.isAttachedToEditor()) {
                    model.dispose()
                    entries.delete(type)
                }
            }
            if (entries.size === 0) {
                requestModels.delete(execCtr)
            }
        }
        if (requestModels.size === 0) {
            this.resultModels.delete(requestOrGroupId)
        }
    }

    /**
     * Dispose of cached result view models, for one request/group or all of them
     * @param requestOrGroupId
     */
    private disposeResultModels(requestOrGroupId?: string) {
        const toDispose = requestOrGroupId === undefined
            ? [...this.resultModels.values()]
            : [this.resultModels.get(requestOrGroupId)]
        for (const requestModels of toDispose) {
            for (const entries of requestModels?.values() ?? []) {
                for (const model of entries.values()) {
                    model.dispose()
                }
            }
        }
        if (requestOrGroupId === undefined) {
            this.resultModels.clear()
        } else {
            this.resultModels.delete(requestOrGroupId)
        }
    }

    /**
     * Returns edit model if exists for the specified request/group
     * Note:  request.body should already be initialized when this is called
     * @param requestId
     * @param type 
     * @returns 
     */
    getDataSetEditModel(dataSet: EditableDataSet): IDataSetEditorTextModel {
        const dataSetId = dataSet.id

        let model = this.dataSetModels.get(dataSetId)
        if (model && !model.isDisposed()) {
            return model
        }

        model = editor.createModel(dataSet.text, EditorMode.json) as IDataSetEditorTextModel
        model.dataSetId = dataSetId
        this.dataSetModels.set(dataSetId, model)
        return model
    }

    public listLogs(): Promise<ReqwestEvent[]> {
        return this.callbacks.listLogs()
    }

    public clearLogs(): Promise<void> {
        return this.callbacks.clearLogs()
    }

    /**
     * Show Communication Logs, focusing the standalone log window if it is open,
     * opening it if inWindow is set, otherwise toggling the in-window log viewer
     */
    @action
    public async showCommunicationLogs(inWindow: boolean) {
        const status = await this.openLogWindow(inWindow)
        if (status === 'notOpen') {
            this.toggleMode(WorkspaceMode.Console)
        } else if (this.mode === WorkspaceMode.Console) {
            this.returnToNormal()
        }
    }

    /**
     * Move the Communication Logs to a standalone window
     */
    @action
    public async popOutCommunicationLogs() {
        await this.openLogWindow(true)
        this.returnToNormal()
    }

    /**
     * Open (or focus) the standalone log window, flagging logWindowOpening until it is displayed
     */
    private async openLogWindow(create: boolean): Promise<LogWindowStatus> {
        const shownCtr = this.logWindowShownCtr
        if (create) {
            this.setLogWindowOpening(true)
        }
        try {
            const status = await this.callbacks.openLogWindow(create)
            // Clear indicator if the window was not created, or was already displayed before we got here
            if (status !== 'created' || this.logWindowShownCtr !== shownCtr) {
                this.setLogWindowOpening(false)
            }
            return status
        } catch (e) {
            this.setLogWindowOpening(false)
            throw e
        }
    }

    /**
     * Called when the standalone log window has been displayed
     */
    public notifyLogWindowShown() {
        this.logWindowShownCtr++
        this.setLogWindowOpening(false)
    }

    /**
     * Flag that a workbook is being opened in a new window until notifySessionOpened is called for it
     */
    @action
    public startSessionOpening(sessionId: string, kind: 'new' | 'open') {
        this.sessionsOpening.set(sessionId, kind)
        // Do not leave the indicator up if the window never reports being shown
        setTimeout(() => this.notifySessionOpened(sessionId), 15000)
    }

    /**
     * Called when a session's window has been displayed
     */
    @action
    public notifySessionOpened(sessionId: string) {
        this.sessionsOpening.delete(sessionId)
    }

    /**
     * Returns true if a workbook started by the specified toolbar button is being opened in a new window
     */
    public isSessionOpening(kind: 'new' | 'open') {
        for (const k of this.sessionsOpening.values()) {
            if (k === kind) return true
        }
        return false
    }

    @action
    private setLogWindowOpening(value: boolean) {
        if (this.logWindowOpeningTimeout) {
            clearTimeout(this.logWindowOpeningTimeout)
            this.logWindowOpeningTimeout = null
        }
        this.logWindowOpening = value
        if (value) {
            // Do not leave the indicator up if the window never reports being shown
            this.logWindowOpeningTimeout = setTimeout(() => this.setLogWindowOpening(false), 15000)
        }
    }

    public async copyToClipboard(payloadRequest: ClipboardPaylodRequest, description: string) {
        await this.callbacks.copyToClipboard(payloadRequest)
        this.feedback.toast(`${description} copied to clipboard`, ToastSeverity.Info)
    }

    /**
     * Prompt for a file name, offering the Content-Type's file type (if known) and "All Files",
     * and save the payload to that file.  The file name defaults to the one in Content-Disposition, if specified
     */
    public async savePayloadToFile(payloadRequest: ClipboardPaylodRequest, description: string, defaultName: string, headers: { [header: string]: string } | undefined) {
        const findHeader = (name: string) => Object.entries(headers ?? {}).find(([k]) => k.toLowerCase() === name)?.[1]
        const filters = getSaveFileFilters(findHeader('content-type'))
        const defaultFileName = getContentDispositionFileName(findHeader('content-disposition'))
            ?? (filters.length > 1 ? `${defaultName}.${filters[0].extensions[0]}` : defaultName)
        let fileName: string | null
        this.feedback.setModal(true)
        try {
            fileName = await this.callbacks.selectSaveFileName(`Save ${description}`, defaultFileName, filters)
        } finally {
            this.feedback.setModal(false)
        }
        if (!fileName) {
            return
        }
        await this.callbacks.savePayloadToFile(payloadRequest, fileName)
        this.feedback.toast(`${description} saved to ${fileName}`, ToastSeverity.Success)
    }

    /**
     * Generate a runnable code snippet reproducing the dispatched request for
     * the specified execution result in the requested language/runtime.
     */
    public generateCode(execCtr: number, language: CodeGenLanguage, includeSecrets: boolean): Promise<string> {
        return this.callbacks.generateCode(execCtr, language, includeSecrets)
    }

    @action
    public setCodeGenLanguage(language: CodeGenLanguage) {
        this.codeGenLanguage = language
    }

    @action
    public setCodeGenIncludeSecrets(includeSecrets: boolean) {
        this.codeGenIncludeSecrets = includeSecrets
    }

    /**
     * Copy arbitrary text (e.g. generated code) to the clipboard
     */
    public async copyTextToClipboard(text: string, description: string) {
        await this.callbacks.copyTextToClipboard(text)
        this.feedback.toast(`${description} copied to clipboard`, ToastSeverity.Info)
    }

    async updateRequestBody(requestId: string, body: Body | undefined): Promise<RequestBodyMimeInfo | null> {
        try {
            return await this.callbacks.updateRequestBody(requestId, body) ?? null
        } catch (e) {
            this.feedback.toastError(e)
            return null
        }
    }

    public async updateRequestBodyFromClipboard(requestId: string): Promise<RequestBodyInfo> {
        const bodyInfo = await this.callbacks.updateRequestBodyFromClipboard(requestId)
        runInAction(() => {
            if (this.activeSelection?.entityType === EntityType.Request && this.activeSelection.id === bodyInfo.id) {
                this.activeSelection.refreshFromExternalSpecificUpdate({
                    type: EntityTypeName.Request,
                    entityType: EntityType.Request,
                    id: bodyInfo.id,
                    body: bodyInfo.body,
                    bodyLength: bodyInfo.bodyLength,
                    bodyMimeType: bodyInfo.bodyMimeType,
                })
            }
        })
        return bodyInfo
    }

    public openUrl(url: string) {
        this.callbacks.openUrl(url)
            .catch((err) => this.feedback.toastError(err))
    }

    public async update(update: EntityUpdate) {
        const result = await this.callbacks.update(update)
        switch (update.entityType) {
            case EntityType.Scenario:
            case EntityType.DataSet:
            case EntityType.Authorization:
            case EntityType.Certificate:
            case EntityType.Proxy:
                // Refresh parameter list in place (rather than clearing it) so editors using it are not unmounted
                if (update.name !== undefined && this.activeParameters) {
                    this.initializeParameterList(this.activeParameters.requestOrGroupId)
                }
                break
        }
        return result
    }

    /**
     * Returns true if the Info panel of any of the specified requests is being viewed
     * @param requestIds IDs of requests
     */
    isViewingRequestInfo(requestIds: string[]) {
        const activeSelection = this.activeSelection
        return this.mode === WorkspaceMode.Normal
            && this.requestPanel === 'Info'
            && activeSelection?.entityType === EntityType.Request
            && requestIds.includes(activeSelection.id)
    }

    /**
     * Notify the user if query string parameters were moved out of the URL of the request being viewed
     * @param requestIds IDs of requests whose URL query string parameters were moved
     */
    notifyQueryStringParamsMoved(requestIds: string[]) {
        if (this.isViewingRequestInfo(requestIds)) {
            this.feedback.toast('Query string parameters moved from URL to list', ToastSeverity.Info)
        }
    }

    @action
    refreshFromExternalUpdate(notification: EntityUpdate | EntityUpdate[]) {
        const performUpdate = (update: EntityUpdate) => {
            switch (update.entityType) {
                case EntityType.Scenario:
                case EntityType.DataSet:
                case EntityType.Authorization:
                case EntityType.Certificate:
                case EntityType.Proxy:
                    this.activeParameters = null
                    break
            }

            if (update.entityType === EntityType.Defaults) {
                this.defaults.refreshFromExternalSpecificUpdate(update)
            } else {
                const activeSelection = this.activeSelection
                if (activeSelection && activeSelection.entityType === update.entityType && activeSelection.id === update.id) {
                    activeSelection.refreshFromExternalSpecificUpdate(update)
                }
            }
        }

        if (Array.isArray(notification)) {
            for (const update of notification) {
                performUpdate(update)
            }
        } else {
            performUpdate(notification)
        }
    }
}

export const WorkspaceContext = createContext<WorkspaceStore | null>(null)

export function useWorkspace() {
    const context = useContext(WorkspaceContext);
    if (!context) {
        throw new Error('useWorkspace must be used within a WorkspaceContext.Provider');
    }
    return context;
}


export type Entity = EntityRequestEntry | EntityRequest | EntityGroup |
    EntityScenario | EntityAuthorization | EntityCertificate | EntityProxy |
    EntityDataSet | EntityDefaults

export enum EntityTypeName {
    RequestEntry = 'RequestEntry',
    Request = 'Request',
    Group = 'RequestGroup',
    Scenario = 'Scenario',
    Authorization = 'Authorization',
    Certificate = 'Certificate',
    Proxy = 'Proxy',
    DataSet = 'DataSet',
    Defaults = 'Defaults',
    Parameters = 'Parameters',
}

export interface EntityRequestEntry extends RequestEntryInfo {
    entityTypeName: EntityTypeName.RequestEntry
}

export interface EntityRequest extends Request {
    entityTypeName: EntityTypeName.Request
}

export interface EntityGroup extends RequestGroup {
    entityTypeName: EntityTypeName.Group
}

export interface EntityScenario extends ScenarioPlain {
    entityTypeName: EntityTypeName.Scenario
}

export interface EntityDataSet extends DataSet {
    entityTypeName: EntityTypeName.DataSet
}

export interface EntityBasicAuthorization extends BasicAuthorization {
    entityTypeName: EntityTypeName.Authorization
}

export interface EntityOAuth2ClientAuthorization extends OAuth2ClientAuthorization {
    entityTypeName: EntityTypeName.Authorization
}

export interface EntityOAuth2PkceAuthorization extends OAuth2PkceAuthorization {
    entityTypeName: EntityTypeName.Authorization
}

export interface EntityApiKeyAuthorization extends ApiKeyAuthorization {
    entityTypeName: EntityTypeName.Authorization
}

export type EntityAuthorization = EntityBasicAuthorization | EntityOAuth2ClientAuthorization |
    EntityOAuth2PkceAuthorization | EntityApiKeyAuthorization

export interface EntityPkcs12Certificate extends Pkcs12Certificate {
    entityTypeName: EntityTypeName.Certificate
}

export interface EntityPkcs8PemCertificate extends Pkcs8PemCertificate {
    entityTypeName: EntityTypeName.Certificate
}

export interface EntityPemCertificate extends PemCertificate {
    entityTypeName: EntityTypeName.Certificate
}

export type EntityCertificate = EntityPkcs12Certificate | EntityPkcs8PemCertificate | EntityPemCertificate

export interface EntityProxy extends ProxyPlain {
    entityTypeName: EntityTypeName.Proxy
}

export interface EntityDataSet extends DataSet {
    entityTypeName: EntityTypeName.DataSet
}

export interface EntityDefaults extends WorkspaceDefaultParameters {
    entityTypeName: EntityTypeName.Defaults
}

export interface UpdatedNavigationEntry {
    id: string
    name: string
    entityType: EntityType
    validationState?: ValidationState
    executionState?: ExecutionState
    disabled: boolean
    parameterStore?: ParameterStore
    encrypted: boolean
}

export interface Session {
    /**
     * Session ID associated with the session
     */
    workspaceId: string
    /**
     * Track which request is active in the session, if any
     */
    activeEntity?: SessionEntity
    /**
     * Expanded item IDs
     */
    expandedItems?: string[]
    /**
     * Track which exec ctr is selected for each request or group
     */
    requestExecCtrs: { [requestOrGroupId: string]: number },
    /**
     * Current session mode (what is being displayed)
     */
    mode?: number,
    /**
     * Most recent help topic
     */
    helpTopic?: string
}

export interface WorkspaceInitialization {
    session: Session
    navigation: Navigation
    saveState: SessionSaveState
    privateLockStatus: ParameterLockStatus
    vaultLockStatus: ParameterLockStatus
    privateEnvVarSet: boolean
    vaultEnvVarSet: boolean
    executions: { [requestOrGroupId: string]: ExecutionEvent }
    defaults: WorkspaceDefaultParameters
    settings: EditableSettings
    error: string | undefined
    clipboardDataType: ClipboardDataType
}

export interface SessionSaveState {
    fileName: string
    directory: string
    displayName: string
    dirty: boolean
    editorCount: number
}

export type LockStatusUpdate = VaultLockStatusUpdate | PrivateLockStatusUpdate

export interface VaultLockStatusUpdate {
    store: 'Vault',
    status: ParameterLockStatus
}

export interface PrivateLockStatusUpdate {
    store: 'Private'
    status: ParameterLockStatus
}

export interface RequestEntryInfo {
    request?: Request
    group?: RequestGroup
}

export interface SessionEntity {
    entityType: EntityType,
    entityId: string
}

// UpdateResponse is exported from ../models/editable.ts

export interface OpenDataSetFileResponse {
    relativeFileName: string
    dataSetContent?: DataSetContent
}

export interface ImportDocumentResponse {
    id: string
    entityType: EntityType
    requestCount: number
}

export interface ActiveParameters {
    requestOrGroupId: string | null
    parameters: WorkspaceParameters
}

export type PasswordLockType = LockWithPassword | LockWithEnvVar | Unlock

export interface LockWithPassword {
    lock: 'Password'
    password: string
}

export interface LockWithEnvVar {
    lock: 'EnvVar'
}

export interface Unlock {
    lock: 'None'
}

export enum ResponseOrRequest {
    response = 1,
    request = 2
}

export enum RequestScriptMode {
    test = 1,
    setup = 2
}