import { createContext, useContext } from "react";
import { SshFileType } from "../models/workspace/ssh-file-type";
import { EditableSettings } from "../models/editable-settings";
import { OpenDataSetFileResponse } from "./workspace.context";
import { DataSourceType } from "@apicize/lib-typescript";

/**
 * File selected by the user (name excludes the directory)
 */
export interface OpenedFile {
    fileName: string
    data: Uint8Array
}

export class FileOperationsStore {
    public readonly newWorkbook: (openInNewWindow: boolean) => Promise<string>
    public readonly cloneWorkspace: () => Promise<string>
    public readonly openWorkbook: (openInNewWindow: boolean, fileName?: string, doUpdateSettings?: boolean) => Promise<string>
    public readonly saveWorkbook: () => Promise<void>
    public readonly saveWorkbookAs: () => Promise<void>
    public readonly openSshFile: (fileType: SshFileType) => Promise<string | null>
    public readonly openFile: () => Promise<OpenedFile | null>
    public readonly saveSettings: () => void
    public readonly retrieveHelpTopic: (showTopic: string) => Promise<string>
    public readonly selectWorkbookDirectory: () => Promise<string | null>
    public readonly generateDefaultSettings: () => Promise<EditableSettings>
    public readonly openDataSetFile: (dataSetId: string) => Promise<OpenDataSetFileResponse>
    public readonly openDataSetFileFrom: (dataSetId: string, sourceType: DataSourceType) => Promise<OpenDataSetFileResponse | null>
    public readonly saveDataSetAs: (dataSetId: string, sourceType: DataSourceType) => Promise<string | null>
    public readonly selectImportFile: () => Promise<string | null>

    constructor(callbacks: {
        onNewWorkbook: (openInNewWindow: boolean) => Promise<string>,
        onCloneWorkspace: () => Promise<string>,
        onOpenWorkbook: (openInNewWindow: boolean, fileName?: string, doUpdateSettings?: boolean) => Promise<string>,
        onSaveWorkbook: () => Promise<void>,
        onSaveWorkbookAs: () => Promise<void>,
        onOpenSshFile: (fileType: SshFileType) => Promise<string | null>,
        onOpenFile: () => Promise<OpenedFile | null>,
        onSaveSettings: () => void,
        onRetrieveHelpTopic: (showTopic: string) => Promise<string>,
        onSelectWorkbookDirectory: () => Promise<string | null>,
        onGenerateDefaultSettings: () => Promise<EditableSettings>,
        onOpenDataSetFile: (dataSetId: string) => Promise<OpenDataSetFileResponse>,
        onOpenDataSetFileFrom: (dataSetId: string, sourceType: DataSourceType) => Promise<OpenDataSetFileResponse | null>,
        onSaveDataSetAs: (dataSetId: string, sourceType: DataSourceType) => Promise<string | null>,
        onSelectImportFile: () => Promise<string | null>,
    }) {
        this.newWorkbook = callbacks.onNewWorkbook
        this.cloneWorkspace = callbacks.onCloneWorkspace
        this.openWorkbook = callbacks.onOpenWorkbook
        this.saveWorkbook = callbacks.onSaveWorkbook
        this.saveWorkbookAs = callbacks.onSaveWorkbookAs
        this.openSshFile = callbacks.onOpenSshFile
        this.openFile = callbacks.onOpenFile
        this.saveSettings = callbacks.onSaveSettings
        this.retrieveHelpTopic = callbacks.onRetrieveHelpTopic
        this.selectWorkbookDirectory = callbacks.onSelectWorkbookDirectory
        this.generateDefaultSettings = callbacks.onGenerateDefaultSettings
        this.openDataSetFile = callbacks.onOpenDataSetFile
        this.openDataSetFileFrom = callbacks.onOpenDataSetFileFrom
        this.saveDataSetAs = callbacks.onSaveDataSetAs
        this.selectImportFile = callbacks.onSelectImportFile
    }
}

export const FileOperationsContext = createContext<FileOperationsStore | null>(null)

export function useFileOperations() {
    const context = useContext(FileOperationsContext);
    if (!context) {
        throw new Error('useFileOperations must be used within a FileOperationsContext.Provider');
    }
    return context;
}

