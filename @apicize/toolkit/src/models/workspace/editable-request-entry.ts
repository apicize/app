import { Selection, ExecutionConcurrency, ExecutionResultSummary, ExecutionState, DEFAULT_SELECTION, NO_SELECTION } from "@apicize/lib-typescript"
import { Editable, EditableEntityContext } from "../editable"
import { action, computed, observable, runInAction } from "mobx"
import { ResultsPanel } from "../../contexts/workspace.context"
import { ExecutionEvent, ExecutionMenuItem, ExecutionResultViewState } from "./execution"
import { RequestExecution } from "../request-execution"
import { CodeGenLanguage } from "../code-generation"

export abstract class EditableRequestEntry extends Editable {
    @observable accessor disabled = false
    @observable accessor runs = 0
    @observable public accessor multiRunExecution = ExecutionConcurrency.Sequential

    @observable public accessor resultMenuItems: ExecutionMenuItem[] = []
    @observable public accessor selectedResultMenuItem: ExecutionMenuItem | null = null
    @observable public accessor isRunning: boolean = false
    @observable public accessor resultsPanel: ResultsPanel = 'Info'

    // Code generation: a cache of generated code keyed by
    // `${execCtr}:${language}:${includeSecrets}` so switching between
    // results/languages/options does not re-invoke the backend unnecessarily.
    // The selected language and include-secrets option are workspace-wide (see
    // WorkspaceStore), not stored per entry.
    @observable public accessor codeGenPending: boolean = false
    @observable public accessor codeGenError: string | null = null
    private codeGenCache = observable.map<string, string>()

    @observable accessor selectedScenario: Selection = DEFAULT_SELECTION
    @observable accessor selectedAuthorization: Selection = DEFAULT_SELECTION
    @observable accessor selectedCertificate: Selection = DEFAULT_SELECTION
    @observable accessor selectedDataSet: Selection = NO_SELECTION
    @observable accessor selectedProxy: Selection = DEFAULT_SELECTION

    @observable public accessor hideSuccess = false
    @observable public accessor hideFailure = false
    @observable public accessor hideError = false

    private summaries = new Map<number, ExecutionResultSummary>

    constructor(
        id: string,
        name: string,
        workspace: EditableEntityContext,
        executionResultViewState: ExecutionResultViewState,
        requestExecution: RequestExecution
    ) {
        super(id, name, workspace)

        this.hideSuccess = executionResultViewState.hideSuccess
        this.hideFailure = executionResultViewState.hideFailure
        this.hideError = executionResultViewState.hideError

        this.applyExecution(requestExecution)

        if (executionResultViewState.execCtr !== undefined) {
            const m = requestExecution.menu.find(m => m.execCtr === executionResultViewState.execCtr)
            if (m) {
                this.selectedResultMenuItem = m
            }
        }
    }

    @action
    public changeExecCtr(execCtr: number) {
        const match = this.resultMenuItems.find(m => m.execCtr === execCtr)
        if (!match) {
            throw new Error(`Invalid execCtr: ${execCtr}`)
        }

        this.workspace.updateExecutionDetail(execCtr)
        this.selectedResultMenuItem = match
        this.updateExecutionResulltViewState()
    }

    @action
    public startExecution() {
        this.isRunning = true
    }

    @action
    public setResultsPanel(value: ResultsPanel) {
        this.resultsPanel = value
    }

    private codeGenKey(execCtr: number, language: CodeGenLanguage, includeSecrets: boolean): string {
        return `${execCtr}:${language}:${includeSecrets}`
    }

    /** Returns the cached generated code for the execution/language/option, if available */
    public getGeneratedCode(execCtr: number, language: CodeGenLanguage, includeSecrets: boolean): string | undefined {
        return this.codeGenCache.get(this.codeGenKey(execCtr, language, includeSecrets))
    }

    /**
     * Ensure generated code for the given execution/language/option is available,
     * fetching it from the backend and caching the result if not already cached.
     */
    @action
    public loadGeneratedCode(execCtr: number, language: CodeGenLanguage, includeSecrets: boolean) {
        if (language === CodeGenLanguage.None) {
            return
        }
        this.codeGenError = null
        const key = this.codeGenKey(execCtr, language, includeSecrets)
        if (this.codeGenCache.has(key)) {
            return
        }
        this.codeGenPending = true
        this.codeGenError = null
        this.workspace.generateCode(execCtr, language, includeSecrets)
            .then(code => runInAction(() => {
                this.codeGenCache.set(key, code)
                this.codeGenPending = false
            }))
            .catch(e => runInAction(() => {
                this.codeGenError = `${e}`
                this.codeGenPending = false
            }))
    }

    applyExecution(execution: RequestExecution) {
        this.isRunning = execution.executionState === ExecutionState.running

        // Generated code is tied to specific execution results; invalidate the
        // cache whenever the execution results are (re)applied.
        this.codeGenCache.clear()
        this.codeGenError = null
        this.codeGenPending = false

        if (execution.menu.length < 1) {
            this.selectedResultMenuItem = null
            this.resultMenuItems = []
            this.summaries = new Map()
            return
        }

        let newSelected: ExecutionMenuItem | undefined
        if (this.selectedResultMenuItem) {
            const current = this.selectedResultMenuItem
            if (this.resultMenuItems.length === execution.menu.length) {
                newSelected = execution.menu.find(m =>
                    m.executingRequestOrGroupId === current.executingRequestOrGroupId
                    && m.executingOffset === current.executingOffset
                )
            }
        }
        if (!newSelected) {
            newSelected = execution.menu[0]
        }

        this.resultMenuItems = execution.menu
        this.summaries = new Map(Object.entries(execution.activeSummaries).map(
            ([id, s]) => [parseInt(id), s]
        ))
        this.selectedResultMenuItem = newSelected
    }

    @action
    public processExecutionEvent(event: ExecutionEvent) {
        const eventType = event.eventType
        switch (eventType) {
            case 'start':
                this.isRunning = true
                break
            case 'cancel':
                this.isRunning = false
                break
            case 'complete':
            case 'reset':
                this.applyExecution(event)
                this.isRunning = (event.executionState as ExecutionState & ExecutionState.testStarted) == ExecutionState.testStarted
                break
            case 'testStarted':
                break
            case 'testEnded':
                break
            default:
                throw new Error(`Unhandled event type: ${eventType satisfies never}`)
        }
    }

    @action
    public stopExecution() {
        this.isRunning = false
    }

    @computed
    public get hasExecutions(): boolean {
        for (const menuItem of this.resultMenuItems.values()) {
            if (menuItem.executingRequestOrGroupId === this.id) {
                return true
            }
        }
        return false
    }

    public getSummary(execCtr: number): ExecutionResultSummary {
        const summary = this.summaries.get(execCtr)
        if (!summary) {
            throw new Error(`Invalid retrieving summary result counter: ${execCtr}`)
        }
        return summary
    }

    public getSelectedSummaries(): Map<number, ExecutionResultSummary> {
        if (!this.selectedResultMenuItem) {
            throw new Error('No selected execution summary')
        }
        return this.summaries
    }

    private updateExecutionResulltViewState() {
        this.workspace.updateExecutionResultViewState(this.id, {
            hideSuccess: this.hideSuccess,
            hideFailure: this.hideFailure,
            hideError: this.hideError,
            execCtr: this.selectedResultMenuItem?.execCtr,
        })
    }

    @action toggleSuccess() {
        this.hideSuccess = !this.hideSuccess
        this.updateExecutionResulltViewState()
    }

    @action toggleFailure() {
        this.hideFailure = !this.hideFailure
        this.updateExecutionResulltViewState()
    }

    @action toggleError() {
        this.hideError = !this.hideError
        this.updateExecutionResulltViewState()
    }

    // Computed values for performance optimization
    @computed get hasResults(): boolean {
        return this.resultMenuItems.length > 0
    }

    @computed get visibleResults(): ExecutionMenuItem[] {
        if (!this.hideSuccess && !this.hideFailure && !this.hideError) {
            return this.resultMenuItems
        }

        return this.resultMenuItems.filter(item => {
            const state = item.executionState
            // If hideSuccess is true and the item is only success, filter it out
            if (this.hideSuccess && state === ExecutionState.success) {
                return false
            }
            // If hideFailure is true and the item is only failure, filter it out
            if (this.hideFailure && state === ExecutionState.failure) {
                return false
            }
            // If hideError is true and the item is only error, filter it out
            if (this.hideError && state === ExecutionState.error) {
                return false
            }
            return true
        })
    }

    @computed get currentResultIndex(): number {
        if (!this.selectedResultMenuItem) {
            return -1
        }
        return this.resultMenuItems.findIndex(
            item => item.execCtr === this.selectedResultMenuItem?.execCtr
        )
    }

    @computed get hasSelectedResult(): boolean {
        return this.selectedResultMenuItem !== null
    }

    @computed get resultCount(): number {
        return this.resultMenuItems.length
    }
}
