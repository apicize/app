use apicize_lib::{
    ApicizeError, Authorization, Certificate, DataSet, DataSourceType, ExecutionReportFormat,
    ExecutionResultBuilder, ExecutionResultDetail, ExecutionResultSuccess, ExecutionResultSummary,
    ExecutionState, Identifiable, IndexedEntities, NameValuePair, PERSIST_PRIVATE, PERSIST_VAULT,
    PERSIST_WORKBOOK, ParameterLockStatus, ParameterStore, Parameters, Proxy, Request, RequestBody,
    RequestEntry, RequestGroup, SaveWorkspaceParameters, Scenario, SelectedParameters, Selection,
    StoredRequestEntry, Validated, ValidationState, WorkbookDefaultParameters, Workspace,
    authorization::AuthorizationPlain, certificate::CertificatePlain,
    editing::indexed_entities::IndexedEntityPosition, identifiable::CloneIdentifiable,
    workspace::InvalidSelections,
};
use file_type::FileType;
use indexmap::IndexMap;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::ser::PrettyFormatter;
use serde_repr::{Deserialize_repr, Serialize_repr};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    env,
    fmt::Display,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

use crate::{
    clipboard::{ClipboardData, ClipboardDataType},
    error::ApicizeAppError,
    import::DocumentImport,
    navigation::{
        Navigation, NavigationRequestEntry, UpdateWithNavigationResponse, UpdatedNavigationEntry,
    },
    sessions::{Session, SessionSaveState},
    settings::ApicizeSettings,
    updates::{
        AuthorizationUpdate, AuthorizationUpdateType, CertificateUpdate, CertificateUpdateType,
        DataSetUpdate, DefaultsUpdate, EntityUpdate, ProxyUpdate, RequestGroupUpdate,
        RequestUpdate, ScenarioUpdate,
    },
};

pub const DEFAULT_SELECTION_ID: &str = "\tDEFAULT\t";

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", untagged)]
pub enum RequestEntryInfo {
    Request { request: Request },
    Group { group: RequestGroup },
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RequestBodyInfo {
    /// Request ID
    pub id: String,
    /// Request body
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<RequestBody>,
    /// Mime type of the body
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_mime_type: Option<String>,
    /// Length of body content (in bytes)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_length: Option<usize>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BodyMimeInfo {
    /// Mime type of the body
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_length: Option<usize>,
}

pub struct WorkspaceInfo {
    /// True if workspace has been modified since last open/save
    pub dirty: bool,
    /// True if user should be warned on public credentials or certificates
    pub warn_on_workspace_creds: bool,
    /// File name to save worksapce to, empty if new
    pub file_name: String,
    /// Directory workspace is saved to
    pub directory: String,
    /// Display name for workspace, empty if new
    pub display_name: String,
    /// Actual workspace
    pub workspace: Workspace,
    /// Activation tree
    pub navigation: Navigation,
    /// Execution results
    pub execution_results: ExecutionResultBuilder,
    /// Execution information
    pub executions: FxHashMap<String, RequestExecution>,
    /// Active data set content
    pub data_set_content: FxHashMap<String, DataSetContent>,
    /// Execution counters for tracking active requests
    pub execution_counters: ExecutionCounters,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSaveStatus {
    /// True if workspace has been modified since last open/save
    pub dirty: bool,
    /// True if user should be warned on public credentials or certificates
    pub warn_on_workspace_creds: bool,
    /// True if there are any invalid entities
    pub any_invalid: bool,
    /// File name
    pub file_name: String,
    /// Display name
    pub display_name: String,
    /// Directory workbook is saved to
    pub directory: String,
}

pub struct Workspaces {
    pub workspaces: FxHashMap<String, WorkspaceInfo>,
    pub vault_env_var_set: bool,
    pub private_env_var_set: bool,
    pub vault_password: Option<String>,
}

impl Default for Workspaces {
    fn default() -> Self {
        Self {
            workspaces: Default::default(),
            vault_env_var_set: !env::var("APICIZE_VAULT_PWD").unwrap_or_default().is_empty(),
            private_env_var_set: !env::var("APICIZE_PRIVATE_PWD")
                .unwrap_or_default()
                .is_empty(),
            vault_password: None,
        }
    }
}

impl Workspaces {
    pub fn trace_all_workspaces(&self) {
        println!("   Workspaces:");
        for (id, info) in &self.workspaces {
            println!(
                "      ID: {}, Name: {}, Path: {}",
                id,
                if info.display_name.is_empty() {
                    "(Unnamed)"
                } else {
                    &info.display_name
                },
                if info.file_name.is_empty() {
                    "(Unsaved)"
                } else {
                    &info.file_name
                }
            );
        }
    }

    pub fn get_body_type(body: &RequestBody) -> String {
        match body {
            RequestBody::Text { .. } => "text/plain".to_string(),
            RequestBody::JSON { .. } => "application/json".to_string(),
            RequestBody::XML { .. } => "application/xml".to_string(),
            RequestBody::GraphQL { .. } => "application/json".to_string(),
            RequestBody::Form { .. } => "application/x-www-form-urlencoded".to_string(),
            // Content-Type (with boundary) is generated when dispatching, and a
            // Content-Type header set by the user would be sent in addition to it
            RequestBody::MultipartForm { .. } => String::new(),
            RequestBody::Raw { data } => FileType::from_bytes(data)
                .media_types()
                .first()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "application/octet-stream".to_string()),
        }
    }

    pub fn get_body_length(body: &RequestBody) -> usize {
        match body {
            RequestBody::Text { data } => data.len(),
            RequestBody::JSON { data } => data.len(),
            RequestBody::XML { data } => data.len(),
            RequestBody::GraphQL { data } => data.to_json().to_string().len(),
            RequestBody::Form { data } => data.len(),
            RequestBody::MultipartForm { data } => data.len(),
            RequestBody::Raw { data } => data.len(),
        }
    }

    /// Add workspace, return workspace ID and display name
    pub fn add_workspace(
        &mut self,
        workspace: Workspace,
        file_name: &str,
        is_new: bool,
    ) -> OpenWorkspaceResult {
        let workspace_id = Uuid::new_v4().to_string();

        let navigation = Navigation::new(&workspace, &FxHashMap::default());

        let directory: String;
        let display_name: String;

        if file_name.is_empty() {
            directory = String::default();
            display_name = String::default();
        } else {
            let path_buf = PathBuf::from(&file_name);
            directory = path_buf.parent().unwrap().to_string_lossy().to_string();
            display_name = path_buf.file_stem().unwrap().to_string_lossy().to_string();
        }

        let any_public_auths = workspace
            .authorizations
            .child_ids
            .get("W")
            .is_some_and(|c| !c.is_empty());

        let any_public_certs = workspace
            .certificates
            .child_ids
            .get("W")
            .is_some_and(|c| !c.is_empty());

        self.workspaces.insert(
            workspace_id.clone(),
            WorkspaceInfo {
                dirty: false,
                warn_on_workspace_creds: !(any_public_auths || any_public_certs),
                workspace,
                navigation,
                execution_results: ExecutionResultBuilder::default(),
                executions: FxHashMap::default(),
                file_name: file_name.to_string(),
                directory: directory.to_string(),
                display_name: display_name.to_string(),
                data_set_content: FxHashMap::default(),
                execution_counters: Arc::new(Mutex::new(HashMap::new())),
                // request_body_mime_types: HashMap::default(),
            },
        );

        if is_new {
            let request = Request {
                name: "New Request".to_string(),
                ..Default::default()
            };

            let info = self.workspaces.get_mut(&workspace_id).unwrap();

            info.navigation.requests.push(NavigationRequestEntry {
                id: request.id.clone(),
                name: request.name.clone(),
                children: None,
                validation_state: ValidationState::empty(),
                execution_state: ExecutionState::empty(),
                disabled: false,
            });

            info.workspace
                .requests
                .add_entity(RequestEntry::Request(request), None, None)
                .unwrap();
        }

        OpenWorkspaceResult {
            workspace_id,
            display_name,
            directory,
            error: None,
        }
    }

    pub fn remove_workspace(&mut self, workspace_id: &str) {
        // log::trace!("Removing workspace {}", &workspace_id);
        self.workspaces.remove(workspace_id);
    }

    pub fn find_workspace_by_filename(
        &self,
        file_name: &str,
        skip_workspace_id: Option<&String>,
    ) -> Vec<String> {
        self.workspaces
            .iter()
            .filter_map(|(id, w)| {
                if Some(id) == skip_workspace_id {
                    None
                } else {
                    match w.file_name == file_name {
                        true => Some(id.clone()),
                        false => None,
                    }
                }
            })
            .collect()
    }

    pub fn get_workspace_info(
        &self,
        workspace_id: &str,
    ) -> Result<&WorkspaceInfo, ApicizeAppError> {
        match self.workspaces.get(workspace_id) {
            Some(w) => Ok(w),
            None => Err(ApicizeAppError::InvalidWorkspace(workspace_id.into())),
        }
    }

    pub fn get_workspace_info_mut(
        &mut self,
        workspace_id: &str,
    ) -> Result<&mut WorkspaceInfo, ApicizeAppError> {
        match self.workspaces.get_mut(workspace_id) {
            Some(w) => Ok(w),
            None => Err(ApicizeAppError::InvalidWorkspace(workspace_id.into())),
        }
    }

    pub fn get_workspace(&self, workspace_id: &str) -> Result<&Workspace, ApicizeAppError> {
        match self.workspaces.get(workspace_id) {
            Some(w) => Ok(&w.workspace),
            None => Err(ApicizeAppError::InvalidWorkspace(workspace_id.into())),
        }
    }

    pub fn get_navigation(&self, workspace_id: &str) -> Result<&Navigation, ApicizeAppError> {
        match self.workspaces.get(workspace_id) {
            Some(w) => Ok(&w.navigation),
            None => Err(ApicizeAppError::InvalidWorkspace(workspace_id.into())),
        }
    }

    pub fn get_dirty(&self, workspace_id: &str) -> Result<bool, ApicizeAppError> {
        match self.workspaces.get(workspace_id) {
            Some(info) => Ok(info.dirty),
            None => Err(ApicizeAppError::InvalidWorkspace(workspace_id.into())),
        }
    }

    pub fn get_workspace_mut(
        &mut self,
        workspace_id: &str,
    ) -> Result<&mut Workspace, ApicizeAppError> {
        match self.workspaces.get_mut(workspace_id) {
            Some(w) => Ok(&mut w.workspace),
            None => Err(ApicizeAppError::InvalidWorkspace(workspace_id.into())),
        }
    }

    pub fn set_parameters_password(
        &mut self,
        workspace_id: &str,
        workbook_path: Option<PathBuf>,
        parameter_store: ParameterStore,
        lock_type: PasswordLockType,
    ) -> Result<(), ApicizeAppError> {
        let updated_password = {
            let workspace = self.get_workspace_mut(workspace_id)?;
            let workspace_is_saved = workbook_path.is_some();

            // Return the current value of the specified env var (if set)
            let get_env_var = |name: &str| {
                let pw = env::var(name).unwrap_or_default();
                if pw.is_empty() {
                    Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                        description: "{name} is not defined".to_string(),
                    }))
                } else {
                    Ok(pw)
                }
            };

            let (old_password, old_status) = match parameter_store {
                ParameterStore::Vault => {
                    if workspace.vault_lock_status.is_locked() {
                        Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                            description: "Vault password cannot be changed while encrypted"
                                .to_string(),
                        }))
                    } else {
                        let old_password = workspace.vault_password.clone();
                        let old_status = workspace.vault_lock_status;

                        let (new_password, new_status) = match lock_type {
                            PasswordLockType::Password { password } => Ok::<_, ApicizeAppError>((
                                Some(password),
                                ParameterLockStatus::UnlockedWithPassword,
                            )),
                            PasswordLockType::EnvVar => Ok((
                                Some(get_env_var("APICIZE_VAULT_PWD")?),
                                ParameterLockStatus::UnlockedWithEnvVar,
                            )),
                            PasswordLockType::None => {
                                Ok((None, ParameterLockStatus::UnlockedNoPassword))
                            }
                        }?;

                        workspace.vault_password = new_password;
                        workspace.vault_lock_status = new_status;
                        Ok((old_password, old_status))
                    }
                }
                ParameterStore::Private => {
                    if workspace.private_lock_status.is_locked() {
                        Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                            description:
                                "Private parameter store password cannot be changed while encrypted"
                                    .to_string(),
                        }))
                    } else {
                        let old_password = workspace.private_password.clone();
                        let old_status = workspace.private_lock_status;

                        let (new_password, new_status) = match lock_type {
                            PasswordLockType::Password { password } => Ok::<_, ApicizeAppError>((
                                Some(password),
                                ParameterLockStatus::UnlockedWithPassword,
                            )),
                            PasswordLockType::EnvVar => Ok((
                                Some(get_env_var("APICIZE_PRIVATE_PWD")?),
                                ParameterLockStatus::UnlockedWithEnvVar,
                            )),
                            PasswordLockType::None => {
                                Ok((None, ParameterLockStatus::UnlockedNoPassword))
                            }
                        }?;
                        workspace.private_password = new_password;
                        workspace.private_lock_status = new_status;
                        Ok((old_password, old_status))
                    }
                }
            }?;

            let result = workspace.save(&SaveWorkspaceParameters {
                workbook_path,
                include_workbook: false,
                include_private: parameter_store == ParameterStore::Private && workspace_is_saved,
                include_vault: parameter_store == ParameterStore::Vault,
            });

            match result {
                Ok(_) => match parameter_store {
                    ParameterStore::Vault => Ok(workspace.vault_password.clone()),
                    ParameterStore::Private => Ok(None),
                },
                Err(err) => {
                    match parameter_store {
                        ParameterStore::Vault => {
                            workspace.vault_password = old_password;
                            workspace.vault_lock_status = old_status;
                        }
                        ParameterStore::Private => {
                            workspace.private_password = old_password;
                            workspace.private_lock_status = old_status;
                        }
                    }
                    Err(ApicizeAppError::ApicizeError(err))
                }
            }
        }?;

        // Save the Vault password for subsequent opens
        if parameter_store == ParameterStore::Vault {
            self.vault_password = updated_password;
        }

        Ok(())
    }

    pub fn decrypt_parameters(
        &mut self,
        workspace_id: &str,
        store: ParameterStore,
        password: &str,
    ) -> Result<Parameters, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let workspace = &mut info.workspace;
        let parameters = workspace.decrypt_parameters(store, password)?;
        Ok(parameters)
    }

    pub fn get_execution(
        &mut self,
        workspace_id: &str,
        request_or_group_id: &str,
    ) -> Result<RequestExecution, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        Ok(info.get_execution_mut(request_or_group_id).clone())
    }

    pub fn get_execution_result(
        &self,
        workspace_id: &str,
        exec_ctr: usize,
    ) -> Result<ExecutionResultDetail, ApicizeAppError> {
        self.get_workspace_info(workspace_id)?
            .execution_results
            .get_detail(&exec_ctr)
            .cloned()
            .map_err(ApicizeAppError::ApicizeError)
    }

    pub fn get_request_entry(
        &self,
        workspace_id: &str,
        request_id: &str,
    ) -> Result<RequestEntryInfo, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.requests.entities.get(request_id) {
            Some(entry) => match entry {
                RequestEntry::Request(request) => {
                    // Remove the body, it will be returned separately
                    // to keep the request size smaller for everything else
                    let mut request = request.clone();
                    request.body = None;
                    Ok(RequestEntryInfo::Request { request })
                }
                RequestEntry::Group(group) => Ok(RequestEntryInfo::Group {
                    group: group.clone(),
                }),
            },
            None => Err(ApicizeAppError::InvalidRequest(request_id.into())),
        }
    }

    pub fn get_request_body(
        &mut self,
        workspace_id: &str,
        request_id: &str,
    ) -> Result<RequestBodyInfo, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        match info.workspace.requests.entities.get(request_id) {
            Some(RequestEntry::Request(request)) => {
                let (body_mime_type, body_length) = if let Some(body) = &request.body {
                    let body_type = Workspaces::get_body_type(body);
                    let body_length = Workspaces::get_body_length(body);
                    (Some(body_type), Some(body_length))
                } else {
                    (None, None)
                };
                Ok(RequestBodyInfo {
                    id: request_id.to_string(),
                    body: request.body.clone(),
                    body_mime_type,
                    body_length,
                })
            }
            _ => Err(ApicizeAppError::InvalidRequest(request_id.into())),
        }
    }

    pub fn add_request(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let request = match clone_from_id {
            Some(other_id) => match info.workspace.requests.entities.get(other_id) {
                Some(RequestEntry::Request(request)) => {
                    request.clone_as_new(Self::create_copy_name(request.get_name()))
                }
                _ => return Err(ApicizeAppError::InvalidRequest(other_id.into())),
            },
            None => Request::default(),
        };
        Self::perform_add_request(info, relative_to, relative_position, request)
    }

    pub fn add_request_group(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;

        let group = match clone_from_id {
            Some(other_id) => match info.workspace.requests.entities.get(other_id) {
                Some(RequestEntry::Group(group)) => {
                    group.clone_as_new(Self::create_copy_name(group.get_name()))
                }
                _ => return Err(ApicizeAppError::InvalidGroup(other_id.into())),
            },
            None => RequestGroup::default(),
        };

        Self::perform_add_group(
            info,
            relative_to,
            relative_position,
            clone_from_id,
            None,
            group,
        )
    }

    pub fn clone_request_entry(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        stored_entry: StoredRequestEntry,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let entry = RequestEntry::from(stored_entry);
        match entry {
            RequestEntry::Request(request) => {
                let new_request = request.clone_as_new(request.get_title());
                Self::perform_add_request(info, relative_to, relative_position, new_request)
            }
            RequestEntry::Group(group) => {
                let orig_id = group.id.clone();
                let clone_from_id = Some(orig_id.as_str());
                let new_group = group.clone_as_new(group.get_title());
                let source = IndexedEntities::<RequestEntry>::new(&[RequestEntry::Group(group)]);

                Self::perform_add_group(
                    info,
                    relative_to,
                    relative_position,
                    clone_from_id,
                    Some(&source),
                    new_group,
                )
            }
        }
    }

    /// Add entries generated from an imported document, scenario and authorizations are
    /// added to the workbook, returns the ID and type of the entity to make active
    pub fn import_document(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        import: DocumentImport,
    ) -> Result<(String, EntityType), ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let scenario_id = match import.scenario {
            Some(scenario) => Some(Self::perform_add_scenario(
                info,
                Some(PERSIST_WORKBOOK),
                Some(IndexedEntityPosition::Under),
                scenario,
            )?),
            None => None,
        };
        for authorization in import.authorizations {
            Self::perform_add_authorization(
                info,
                Some(PERSIST_WORKBOOK),
                Some(IndexedEntityPosition::Under),
                authorization,
            )?;
        }
        match (import.group, scenario_id) {
            (Some(group), _) => Ok((
                self.clone_request_entry(workspace_id, relative_to, relative_position, group)?,
                EntityType::Group,
            )),
            (None, Some(scenario_id)) => Ok((scenario_id, EntityType::Scenario)),
            (None, None) => Err(ApicizeAppError::InvalidImport(
                "document does not contain anything to import".to_string(),
            )),
        }
    }

    fn perform_add_request(
        info: &mut WorkspaceInfo,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        request: Request,
    ) -> Result<String, ApicizeAppError> {
        info.dirty = true;
        let id = request.id.clone();
        info.workspace.requests.add_entity(
            RequestEntry::Request(request),
            relative_to,
            relative_position,
        )?;
        info.workspace.validate_selections();
        Ok(id)
    }

    fn perform_add_group(
        info: &mut WorkspaceInfo,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
        source_requests: Option<&IndexedEntities<RequestEntry>>,
        group: RequestGroup,
    ) -> Result<String, ApicizeAppError> {
        info.dirty = true;
        let id = group.id.clone();
        info.workspace.requests.add_entity(
            RequestEntry::Group(group),
            relative_to,
            relative_position,
        )?;

        let source = source_requests.unwrap_or(&info.workspace.requests);

        if let Some(other_id) = clone_from_id {
            // Pre-calculate approximate size by counting descendant nodes
            let estimated_size = Self::count_descendant_nodes(source, other_id);

            // Pre-allocate collections with estimated capacity
            let mut cloned_group_ids = FxHashMap::<String, String>::with_capacity_and_hasher(
                estimated_size / 2,
                Default::default(),
            );
            cloned_group_ids.insert(other_id.to_string(), id.to_string());

            let mut new_entries = Vec::<RequestEntry>::with_capacity(estimated_size);
            let mut new_child_mappings = FxHashMap::<String, Vec<String>>::with_capacity_and_hasher(
                estimated_size / 2,
                Default::default(),
            );

            // Use a single pass to collect all entries that need cloning
            let mut to_process = VecDeque::with_capacity(estimated_size);
            to_process.push_back(other_id.to_string());

            let mut processed = HashSet::<String>::with_capacity(estimated_size);

            while let Some(parent_id) = to_process.pop_front() {
                if !processed.insert(parent_id.clone()) {
                    continue; // Already processed
                }

                if let Some(child_ids) = source.child_ids.get(&parent_id) {
                    let new_group_id = cloned_group_ids
                        .get(&parent_id)
                        .expect("Parent group ID should exist in cloned_group_ids")
                        .clone();

                    // Pre-allocate child vector with known size
                    let mut new_group_child_ids = Vec::with_capacity(child_ids.len());

                    for child_id in child_ids {
                        if let Some(child) = source.get(child_id) {
                            let cloned_child = child.clone_as_new(child.get_title().to_owned());
                            let cloned_child_id = cloned_child.get_id().to_string();
                            let is_group = matches!(&cloned_child, RequestEntry::Group(_));

                            new_group_child_ids.push(cloned_child_id.clone());
                            new_entries.push(cloned_child);

                            if is_group {
                                cloned_group_ids.insert(child_id.to_string(), cloned_child_id);
                                to_process.push_back(child_id.clone());
                            }
                        }
                    }

                    new_child_mappings.insert(new_group_id, new_group_child_ids);
                }
            }

            // Batch insert new entries - more efficient than individual inserts
            info.workspace.requests.entities.reserve(new_entries.len());
            for entry in new_entries {
                info.workspace
                    .requests
                    .entities
                    .insert(entry.get_id().to_string(), entry);
            }

            // Batch insert child mappings and update parent reverse index
            info.workspace
                .requests
                .child_ids
                .reserve(new_child_mappings.len());
            for (parent_id, children) in &new_child_mappings {
                for child_id in children {
                    info.workspace
                        .requests
                        .parent_ids
                        .insert(child_id.clone(), parent_id.clone());
                }
            }
            info.workspace.requests.child_ids.extend(new_child_mappings);
        }
        info.workspace.validate_selections();
        Ok(id)
    }

    pub fn delete_request_entry(
        &mut self,
        workspace_id: &str,
        request_or_group_id: &str,
    ) -> Result<Option<InvalidSelections>, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;
        info.workspace.requests.remove_entity(request_or_group_id)?;
        info.executions.remove(request_or_group_id);
        info.navigation
            .delete_navigation_entity(request_or_group_id, EntityType::RequestEntry);
        Ok(None)
    }

    pub fn move_request_entry(
        &mut self,
        workspace_id: &str,
        request_or_group_id: &str,
        relative_to: &str,
        relative_position: IndexedEntityPosition,
    ) -> Result<bool, ApicizeAppError> {
        let workspace = self.get_workspace_mut(workspace_id)?;
        Ok(workspace
            .requests
            .move_entity(request_or_group_id, relative_to, relative_position)?)
    }

    pub fn update_request(
        &mut self,
        workspace_id: &str,
        update: &RequestUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        let id = update.id.to_string();

        let request = match info.workspace.requests.entities.get_mut(&id) {
            Some(RequestEntry::Request(request)) => request,
            _ => {
                return Err(ApicizeAppError::InvalidRequest(id));
            }
        };

        if let Some(name) = &update.name {
            request.name = name.to_string();
            request.validate_name();
        }

        if let Some(disabled) = &update.disabled {
            request.disabled = *disabled;
        }

        if let Some(key) = &update.key {
            request.key = if key.trim().is_empty() {
                None
            } else {
                Some(key.to_string())
            };
        }

        if let Some(url) = &update.url {
            request.url = url.to_string();
            request.validate_url();
        }

        if let Some(method) = &update.method {
            request.method = Some(method.clone());
        }

        if let Some(runs) = &update.runs {
            request.runs = *runs;
        }

        if let Some(multi_run_execution) = &update.multi_run_execution {
            request.multi_run_execution = multi_run_execution.clone();
        }

        if let Some(timeout) = &update.timeout {
            request.timeout = if *timeout > 0 { Some(*timeout) } else { None };
        }

        if let Some(keep_alive) = &update.keep_alive {
            request.keep_alive = *keep_alive;
        }

        if let Some(accept_invalid_certs) = &update.accept_invalid_certs {
            request.accept_invalid_certs = *accept_invalid_certs;
        }

        if let Some(number_of_redirects) = &update.number_of_redirects {
            request.number_of_redirects = *number_of_redirects;
        }

        if let Some(query_string_params) = &update.query_string_params {
            request.query_string_params = if query_string_params.is_empty() {
                None
            } else {
                Some(query_string_params.clone())
            };
        }

        if let Some(headers) = &update.headers {
            request.headers = if headers.is_empty() {
                None
            } else {
                Some(headers.clone())
            };
        }

        if let Some(setup) = &update.setup {
            request.setup = if setup.is_empty() {
                None
            } else {
                Some(setup.clone())
            };
        }

        if let Some(test) = &update.test {
            request.test = if test.is_empty() {
                None
            } else {
                Some(test.clone())
            };
        }

        if let Some(selected_scenario) = &update.selected_scenario {
            request.selected_scenario = selected_scenario.clone();
        }

        if let Some(selected_authorization) = &update.selected_authorization {
            request.selected_authorization = selected_authorization.clone();
        }

        if let Some(selected_certificate) = &update.selected_certificate {
            request.selected_certificate = selected_certificate.clone();
        }

        if let Some(selected_proxy) = &update.selected_proxy {
            request.selected_proxy = selected_proxy.clone();
        }

        if let Some(selected_data_set) = &update.selected_data {
            request.selected_data = selected_data_set.clone();
        }

        if let Some(validation_warnings) = &update.validation_warnings {
            request.set_validation_warnings(if validation_warnings.is_empty() {
                None
            } else {
                Some(validation_warnings.clone())
            });
        };

        let updated_name = request.get_title();
        let updated_validation_state = request.validation_state;
        let updated_validation_warnings = request.validation_warnings.clone();
        let updated_validation_errors = request.validation_errors.clone();
        let execution_state = if let Some(execution) = info.executions.get(&id) {
            execution.execution_state
        } else {
            ExecutionState::empty()
        };
        let updated_disabled = request.disabled;

        let response = UpdateWithNavigationResponse {
            navigation: info.check_request_navigation_update(
                &id,
                &updated_name,
                updated_validation_state,
                execution_state,
                updated_disabled,
            )?,
            validation_warnings: updated_validation_warnings.clone(),
            validation_errors: updated_validation_errors.clone(),
        };

        Ok(response)
    }

    pub fn update_group(
        &mut self,
        workspace_id: &str,
        update: &RequestGroupUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        let id = update.id.to_string();

        let group = match info.workspace.requests.entities.get_mut(&id) {
            Some(RequestEntry::Group(group)) => group,
            _ => {
                return Err(ApicizeAppError::InvalidGroup(id));
            }
        };

        if let Some(name) = &update.name {
            group.name = name.to_string();
            group.validate_name();
        }

        if let Some(disabled) = &update.disabled {
            group.disabled = *disabled;
        }

        if let Some(key) = &update.key {
            group.key = if key.trim().is_empty() {
                None
            } else {
                Some(key.to_string())
            };
        }

        if let Some(runs) = &update.runs {
            group.runs = *runs;
        }

        if let Some(multi_run_execution) = &update.multi_run_execution {
            group.multi_run_execution = multi_run_execution.clone();
        }

        if let Some(execution) = &update.execution {
            group.execution = execution.clone();
        }

        if let Some(setup) = &update.setup {
            group.setup = if setup.is_empty() {
                None
            } else {
                Some(setup.clone())
            };
        }

        if let Some(selected_scenario) = &update.selected_scenario {
            group.selected_scenario = selected_scenario.clone();
        }

        if let Some(selected_authorization) = &update.selected_authorization {
            group.selected_authorization = selected_authorization.clone();
        }

        if let Some(selected_certificate) = &update.selected_certificate {
            group.selected_certificate = selected_certificate.clone();
        }

        if let Some(selected_proxy) = &update.selected_proxy {
            group.selected_proxy = selected_proxy.clone();
        }

        if let Some(selected_data_set) = &update.selected_data {
            group.selected_data = selected_data_set.clone();
        }

        if let Some(validation_warnings) = &update.validation_warnings {
            group.set_validation_warnings(if validation_warnings.is_empty() {
                None
            } else {
                Some(validation_warnings.clone())
            });
        };

        let updated_name = group.get_title();
        let updated_validation_state = group.validation_state;
        let updated_validation_warnings = group.validation_warnings.clone();
        let updated_validation_errors = group.validation_errors.clone();
        let execution_state = if let Some(execution) = info.executions.get(&id) {
            execution.execution_state
        } else {
            ExecutionState::empty()
        };
        let updated_disabled = group.disabled;

        let response = UpdateWithNavigationResponse {
            navigation: info.check_request_navigation_update(
                &id,
                &updated_name,
                updated_validation_state,
                execution_state,
                updated_disabled,
            )?,
            validation_warnings: updated_validation_warnings.clone(),
            validation_errors: updated_validation_errors.clone(),
        };

        Ok(response)
    }

    pub fn get_request_title(
        &self,
        workspace_id: &str,
        request_id: &str,
    ) -> Result<String, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.requests.entities.get(request_id) {
            Some(entry) => Ok(entry.get_title()),
            None => Err(ApicizeAppError::InvalidRequest(request_id.into())),
        }
    }

    pub fn get_request_active_authorization(
        &self,
        workspace_id: &str,
        request_id: &str,
    ) -> Result<Option<Authorization>, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;

        let mut result: Option<Authorization> = None;
        let mut id_to_check = request_id.to_string();

        while let Some(entry) = workspace.requests.entities.get(&id_to_check) {
            let auth = entry.selected_authorization();

            if !auth.is_default() {
                if auth.id == Selection::NO_SELECTION_ID {
                    result = None;
                    break;
                } else {
                    match workspace.authorizations.get(&auth.id) {
                        Some(a) => {
                            result = Some(a.clone());
                        }
                        None => {
                            return Err(ApicizeAppError::InvalidAuthorization(auth.id.to_owned()));
                        }
                    }
                }
            }

            match Self::get_request_parent_id(entry.get_id(), workspace) {
                Some(parent_id) => {
                    id_to_check = parent_id.to_string();
                }
                None => {
                    break;
                }
            }
        }

        if result.is_none() {
            let selection = &workspace.defaults.selected_authorization;
            if !selection.is_default_or_none() {
                match workspace.authorizations.get(selection.id.as_str()) {
                    Some(auth) => {
                        result = Some(auth.clone());
                    }
                    None => {
                        return Err(ApicizeAppError::InvalidAuthorization(
                            selection.id.to_owned(),
                        ));
                    }
                }
            }
        }

        Ok(result)
    }

    /// Return a list of entity and navigation update notifications to reflect changes
    /// in available selections (scenarios, authorizations, etc.)
    pub fn generate_request_selection_update(
        &self,
        workspace_id: &str,
        request_or_group_id: &str,
    ) -> Result<(EntityUpdate, UpdatedNavigationEntry), ApicizeAppError> {
        let info = self.get_workspace_info(workspace_id)?;
        let workspace = &info.workspace;

        let Some(request_or_group) = workspace.requests.entities.get(request_or_group_id) else {
            return Err(ApicizeAppError::InvalidRequest(
                request_or_group_id.to_string(),
            ));
        };

        let execution_state = if let Some(execution) = info.executions.get(request_or_group_id) {
            execution.execution_state
        } else {
            ExecutionState::empty()
        };

        match request_or_group {
            RequestEntry::Request(request) => {
                let notification = EntityUpdate::Request(RequestUpdate::from_selections(request));
                let navigation = UpdatedNavigationEntry {
                    id: request.id.to_string(),
                    name: request.get_title(),
                    entity_type: EntityType::RequestEntry,
                    validation_state: request.validation_state,
                    execution_state,
                    disabled: request.disabled,
                    encrypted: false,
                    parameter_store: None,
                };

                Ok((notification, navigation))
            }
            RequestEntry::Group(group) => {
                let notification =
                    EntityUpdate::RequestGroup(RequestGroupUpdate::from_selections(group));
                let navigation = UpdatedNavigationEntry {
                    id: group.id.to_string(),
                    name: group.get_title(),
                    entity_type: EntityType::RequestEntry,
                    validation_state: group.validation_state,
                    execution_state,
                    disabled: group.disabled,
                    encrypted: false,
                    parameter_store: None,
                };

                Ok((notification, navigation))
            }
        }
    }

    /// Return a list of entity and navigation update notifications to reflect changes
    /// in available selections (scenarios, authorizations, etc.)
    pub fn generate_authorization_selection_update(
        &self,
        workspace_id: &str,
        authorization_id: &str,
    ) -> Result<(EntityUpdate, UpdatedNavigationEntry), ApicizeAppError> {
        let info = self.get_workspace_info(workspace_id)?;
        let workspace = &info.workspace;

        match workspace.authorizations.entities.get(authorization_id) {
            Some(Authorization::Cipher(_cipher)) => {
                Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                    description: "Encyrpted authorizations may not be edited".to_string(),
                }))
            }
            None => Err(ApicizeAppError::InvalidAuthorization(
                authorization_id.to_string(),
            )),
            Some(Authorization::Plain(auth)) => {
                if let AuthorizationPlain::OAuth2Client {
                    id,
                    selected_certificate,
                    selected_proxy,
                    ..
                } = auth.as_ref()
                {
                    let parameter_store = if workspace
                        .authorizations
                        .child_ids
                        .get(PERSIST_VAULT)
                        .is_some_and(|a| a.contains(id))
                    {
                        Some(ParameterStore::Vault)
                    } else if workspace
                        .authorizations
                        .child_ids
                        .get(PERSIST_PRIVATE)
                        .is_some_and(|a| a.contains(id))
                    {
                        Some(ParameterStore::Private)
                    } else {
                        None
                    };

                    Ok((
                        EntityUpdate::Authorization(AuthorizationUpdate::from_selections(
                            id,
                            selected_certificate,
                            selected_proxy,
                        )),
                        UpdatedNavigationEntry {
                            id: id.to_string(),
                            name: auth.get_title(),
                            entity_type: EntityType::Authorization,
                            validation_state: auth.get_validation_state(),
                            execution_state: ExecutionState::empty(),
                            disabled: false,
                            encrypted: false,
                            parameter_store,
                        },
                    ))
                } else {
                    Err(ApicizeAppError::InvalidAuthorization(format!(
                        "Authorization {authorization_id} is not an OAuth2 authorization"
                    )))
                }
            }
        }
    }

    /// Update request body and return reference to request info so it can be resent
    pub fn update_request_body(
        &mut self,
        workspace_id: &str,
        body_info: &RequestBodyInfo,
    ) -> Result<(), ApicizeAppError> {
        match self.workspaces.get_mut(workspace_id) {
            Some(info) => {
                info.dirty = true;
                let id = &body_info.id;
                if let Some(RequestEntry::Request(existing_request)) =
                    info.workspace.requests.entities.get_mut(id)
                {
                    match &body_info.body {
                        Some(body) => {
                            // let mime_type = Workspaces::get_body_type(body);
                            // info.request_body_mime_types.insert(id.clone(), mime_type);
                            existing_request.body = Some(body.clone());
                        }
                        None => {
                            // info.request_body_mime_types.remove(id);
                            existing_request.body = None;
                        }
                    }
                    Ok(())
                } else {
                    Err(ApicizeAppError::InvalidRequest(body_info.id.clone()))
                }
            }
            None => Err(ApicizeAppError::InvalidWorkspace(workspace_id.into())),
        }
    }

    /// Locate specified ID and return its type, if it exists
    pub fn get_entity_type(
        &self,
        workspace_id: &str,
        entity_id: &str,
    ) -> Result<Option<EntityType>, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        if workspace.requests.entities.contains_key(entity_id) {
            Ok(Some(EntityType::RequestEntry))
        } else if workspace.scenarios.entities.contains_key(entity_id) {
            Ok(Some(EntityType::Scenario))
        } else if workspace.authorizations.entities.contains_key(entity_id) {
            Ok(Some(EntityType::Authorization))
        } else if workspace.certificates.entities.contains_key(entity_id) {
            Ok(Some(EntityType::Certificate))
        } else if workspace.proxies.entities.contains_key(entity_id) {
            Ok(Some(EntityType::Proxy))
        } else {
            Ok(None)
        }
    }

    /// Return a list of any IDs that are parents to the specified ID
    pub fn find_parent_ids(
        &self,
        workspace_id: &str,
        entity_type: EntityType,
        entity_id: &str,
    ) -> Result<Vec<String>, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;

        let child_id_assigments = match entity_type {
            EntityType::RequestEntry => &workspace.requests.child_ids,
            EntityType::Request => &workspace.requests.child_ids,
            EntityType::Group => &workspace.requests.child_ids,
            EntityType::Scenario => &workspace.scenarios.child_ids,
            EntityType::Authorization => &workspace.authorizations.child_ids,
            EntityType::Certificate => &workspace.certificates.child_ids,
            EntityType::Proxy => &workspace.proxies.child_ids,
            EntityType::DataSet => &workspace.data.child_ids,
            _ => {
                return Err(ApicizeAppError::InvalidOperation(format!(
                    "Invalid list type {entity_type}",
                )));
            }
        };

        let mut results = vec![];
        let mut check_id: Option<&str> = Some(entity_id);

        while let Some(id) = check_id {
            if let Some(assignment) = child_id_assigments
                .iter()
                .find(|(_, child_ids)| child_ids.iter().any(|child_id| *child_id == id))
            {
                results.push(assignment.0.to_string());
                check_id = Some(assignment.0);
            } else {
                check_id = None;
            }
        }

        Ok(results)
    }

    /// Return a list of all group and descendant group IDs
    pub fn list_request_and_group_with_children(
        &self,
        workspace_id: &str,
        request_or_group_id: &str,
    ) -> Result<HashSet<String>, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        let mut results = HashSet::<String>::new();

        let mut to_process = vec![request_or_group_id.to_string()];

        while let Some(id) = to_process.pop() {
            if let Some(child_ids) = workspace.requests.child_ids.get(&id) {
                for child_id in child_ids {
                    if !results.contains(child_id) {
                        to_process.push(child_id.to_string());
                    }
                }
            }
            results.insert(id);
        }

        Ok(results)
    }

    /// Return a list of all group and descendant group IDs
    pub fn list_descendent_groups(
        &self,
        workspace_id: &str,
        group_id: &str,
    ) -> Result<Vec<String>, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        let mut results = Vec::<String>::new();

        let mut to_process = vec![group_id.to_string()];
        let mut processed = HashSet::<String>::new();

        while let Some(id) = to_process.pop() {
            if processed.contains(&id) {
                continue;
            }
            if let Some(child_ids) = workspace.requests.child_ids.get(&id) {
                results.push(id.clone());
                to_process.extend(child_ids.to_vec());
            }
            processed.insert(id);
        }

        Ok(results)
    }

    pub fn get_scenario(
        &self,
        workspace_id: &str,
        scenario_id: &str,
    ) -> Result<&Scenario, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.scenarios.entities.get(scenario_id) {
            Some(s) => Ok(s),
            None => Err(ApicizeAppError::InvalidScenario(scenario_id.into())),
        }
    }

    pub fn get_scenario_title(
        &self,
        workspace_id: &str,
        scenario_id: &str,
    ) -> Result<String, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.scenarios.entities.get(scenario_id) {
            Some(entry) => Ok(entry.get_title()),
            None => Err(ApicizeAppError::InvalidRequest(scenario_id.into())),
        }
    }

    pub fn add_scenario(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let scenario = match clone_from_id {
            Some(other_id) => match info.workspace.scenarios.get(other_id) {
                Some(other) => other.clone_as_new(Self::create_copy_name(&other.get_title())),
                None => return Err(ApicizeAppError::InvalidScenario(other_id.to_owned())),
            },
            None => Scenario::default(),
        };
        Self::perform_add_scenario(info, relative_to, relative_position, scenario)
    }

    pub fn clone_scenario(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        scenario: Scenario,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        Self::perform_add_scenario(
            info,
            relative_to,
            relative_position,
            scenario.clone_as_new(scenario.get_title()),
        )
    }

    fn perform_add_scenario(
        info: &mut WorkspaceInfo,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        scenario: Scenario,
    ) -> Result<String, ApicizeAppError> {
        info.dirty = true;
        let id = scenario.get_id().to_string();
        info.workspace
            .scenarios
            .add_entity(scenario, relative_to, relative_position)?;
        Ok(id)
    }

    pub fn delete_scenario(
        &mut self,
        workspace_id: &str,
        scenario_id: &str,
    ) -> Result<Option<InvalidSelections>, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;
        info.workspace.scenarios.remove_entity(scenario_id)?;
        info.navigation
            .delete_navigation_entity(scenario_id, EntityType::Scenario);
        Ok(info.workspace.validate_selections())
    }

    pub fn move_scenario(
        &mut self,
        workspace_id: &str,
        scenario_id: &str,
        relative_to: &str,
        relative_position: IndexedEntityPosition,
    ) -> Result<bool, ApicizeAppError> {
        let workspace = self.get_workspace_mut(workspace_id)?;
        Ok(workspace
            .scenarios
            .move_entity(scenario_id, relative_to, relative_position)?)
    }

    pub fn update_scenario(
        &mut self,
        workspace_id: &str,
        update: &ScenarioUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        let id = update.id.to_string();

        let scenario = match info.workspace.scenarios.entities.get_mut(&id) {
            Some(Scenario::Plain(scenario)) => scenario.as_mut(),
            Some(Scenario::Cipher(_cipher)) => {
                return Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                    description: "Encrypted scenarios cannot be updated".to_string(),
                }));
            }
            None => {
                return Err(ApicizeAppError::InvalidScenario(id));
            }
        };

        if let Some(name) = &update.name {
            scenario.name = name.to_string();
            scenario.validate_name();
        }

        if let Some(variables) = &update.variables {
            scenario.variables = if variables.is_empty() {
                None
            } else {
                Some(variables.clone())
            };
            scenario.validate_variables();
        }

        let updated_name = scenario.get_title();
        let updated_validation_state = scenario.validation_state;
        let updated_validation_warnings = scenario.validation_warnings.clone();
        let updated_validation_errors = scenario.validation_errors.clone();

        let response = UpdateWithNavigationResponse {
            navigation: info.check_parameter_navigation_update(
                &id,
                &updated_name,
                updated_validation_state,
                EntityType::Scenario,
            ),
            validation_warnings: updated_validation_warnings.clone(),
            validation_errors: updated_validation_errors.clone(),
        };

        // Update request entry selections
        for request_entry in info.workspace.requests.entities.values_mut() {
            let scenario = request_entry.selected_scenario_as_mut();
            if scenario.id == id {
                scenario.name = updated_name.clone();
            }
        }

        // Update workspace default entry selection
        let scenario = info.workspace.defaults.selected_scenario_as_mut();
        if scenario.id == id {
            scenario.name = updated_name;
        }

        Ok(response)
    }

    pub fn get_authorization(
        &self,
        workspace_id: &str,
        authorization_id: &str,
    ) -> Result<Authorization, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.authorizations.entities.get(authorization_id) {
            Some(a) => Ok(a.clone()),
            None => Err(ApicizeAppError::InvalidAuthorization(
                authorization_id.into(),
            )),
        }
    }

    pub fn get_authorization_title(
        &self,
        workspace_id: &str,
        authorization_id: &str,
    ) -> Result<String, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.authorizations.entities.get(authorization_id) {
            Some(entry) => Ok(entry.get_title()),
            None => Err(ApicizeAppError::InvalidRequest(authorization_id.into())),
        }
    }

    pub fn add_authorization(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let authorization = match clone_from_id {
            Some(other_id) => match info.workspace.authorizations.get(other_id) {
                Some(other) => other.clone_as_new(Self::create_copy_name(other.get_name())),
                None => return Err(ApicizeAppError::InvalidAuthorization(other_id.to_owned())),
            },
            None => Authorization::default(),
        };
        Self::perform_add_authorization(info, relative_to, relative_position, authorization)
    }

    pub fn clone_authorization(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        authorization: Authorization,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        Self::perform_add_authorization(
            info,
            relative_to,
            relative_position,
            authorization.clone_as_new(authorization.get_title()),
        )
    }

    fn perform_add_authorization(
        info: &mut WorkspaceInfo,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        authorization: Authorization,
    ) -> Result<String, ApicizeAppError> {
        info.dirty = true;
        let id = authorization.get_id().to_string();
        info.workspace
            .authorizations
            .add_entity(authorization, relative_to, relative_position)?;
        info.workspace.validate_selections();
        Ok(id)
    }

    pub fn delete_authorization(
        &mut self,
        workspace_id: &str,
        authorization_id: &str,
    ) -> Result<Option<InvalidSelections>, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;
        info.workspace
            .authorizations
            .remove_entity(authorization_id)?;
        info.navigation
            .delete_navigation_entity(authorization_id, EntityType::Authorization);
        Ok(info.workspace.validate_selections())
    }

    pub fn move_authorization(
        &mut self,
        workspace_id: &str,
        authorization_id: &str,
        relative_to: &str,
        relative_position: IndexedEntityPosition,
    ) -> Result<bool, ApicizeAppError> {
        let workspace = self.get_workspace_mut(workspace_id)?;
        Ok(workspace.authorizations.move_entity(
            authorization_id,
            relative_to,
            relative_position,
        )?)
    }

    pub fn update_authorization(
        &mut self,
        workspace_id: &str,
        update: &AuthorizationUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        let mut auth = match info.workspace.authorizations.entities.get_mut(&update.id) {
            Some(Authorization::Cipher(_cipher)) => {
                return Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                    description: "Unable to edit encrypted authorization".to_string(),
                }));
            }
            Some(Authorization::Plain(auth)) => auth.as_mut(),
            None => {
                return Err(ApicizeAppError::InvalidAuthorization(update.id.to_string()));
            }
        };

        // Make sure that we haven't switched authorization types
        match update.auth_type {
            Some(AuthorizationUpdateType::Basic) => {
                match &mut auth {
                    AuthorizationPlain::Basic { .. } => {}
                    _ => {
                        *auth = AuthorizationPlain::Basic {
                            id: update.id.to_string(),
                            name: auth.get_name().to_string(),
                            username: Default::default(),
                            password: Default::default(),
                            validation_state: ValidationState::empty(),
                            validation_warnings: None,
                            validation_errors: None,
                        };
                    }
                };
            }
            Some(AuthorizationUpdateType::OAuth2Client) => match auth {
                AuthorizationPlain::OAuth2Client { .. } => {}
                _ => {
                    *auth = AuthorizationPlain::OAuth2Client {
                        id: update.id.to_string(),
                        name: auth.get_name().to_string(),
                        access_token_url: Default::default(),
                        client_id: Default::default(),
                        client_secret: Default::default(),
                        audience: Default::default(),
                        scope: Default::default(),
                        selected_certificate: Selection::new_none(),
                        selected_proxy: Selection::new_none(),
                        send_credentials_in_body: Default::default(),
                        use_cert_and_proxy_for_key_validation: None,
                        validation_state: ValidationState::empty(),
                        validation_warnings: None,
                        validation_errors: None,
                    };
                }
            },
            Some(AuthorizationUpdateType::OAuth2Pkce) => match auth {
                AuthorizationPlain::OAuth2Pkce { .. } => {}
                _ => {
                    *auth = AuthorizationPlain::OAuth2Pkce {
                        id: update.id.to_string(),
                        name: auth.get_name().to_string(),
                        authorize_url: Default::default(),
                        access_token_url: Default::default(),
                        client_id: Default::default(),
                        scope: Default::default(),
                        token: Default::default(),
                        refresh_token: Default::default(),
                        expiration: Default::default(),
                        send_credentials_in_body: Default::default(),
                        validation_state: ValidationState::empty(),
                        validation_warnings: None,
                        validation_errors: None,
                    };
                }
            },
            Some(AuthorizationUpdateType::ApiKey) => match auth {
                AuthorizationPlain::ApiKey { .. } => {}
                _ => {
                    *auth = AuthorizationPlain::ApiKey {
                        id: update.id.to_string(),
                        name: auth.get_name().to_string(),
                        header: Default::default(),
                        value: Default::default(),
                        validation_state: ValidationState::empty(),
                        validation_warnings: None,
                        validation_errors: None,
                    };
                }
            },
            None => {}
        }

        if let Some(updated_name) = &update.name {
            match auth {
                AuthorizationPlain::Basic { name, .. } => {
                    *name = updated_name.to_string();
                }
                AuthorizationPlain::OAuth2Client { name, .. } => {
                    *name = updated_name.to_string();
                }
                AuthorizationPlain::OAuth2Pkce { name, .. } => {
                    *name = updated_name.to_string();
                }
                AuthorizationPlain::ApiKey { name, .. } => {
                    *name = updated_name.to_string();
                }
            }
            auth.validate_name();
        }

        if let Some(updated_username) = &update.username
            && let AuthorizationPlain::Basic { username, .. } = auth
        {
            *username = updated_username.to_string();
        }

        if let Some(updated_password) = &update.password
            && let AuthorizationPlain::Basic { password, .. } = auth
        {
            *password = updated_password.to_string();
        }

        if let Some(updated_header) = &update.header
            && let AuthorizationPlain::ApiKey { header, .. } = auth
        {
            *header = updated_header.to_string();
        }

        if let Some(updated_value) = &update.value
            && let AuthorizationPlain::ApiKey { value, .. } = auth
        {
            *value = updated_value.to_string();
        }

        if let Some(updated_access_tokeen_url) = &update.access_token_url {
            match auth {
                AuthorizationPlain::OAuth2Client {
                    access_token_url, ..
                } => {
                    *access_token_url = updated_access_tokeen_url.to_string();
                }
                AuthorizationPlain::OAuth2Pkce {
                    access_token_url, ..
                } => {
                    *access_token_url = updated_access_tokeen_url.to_string();
                }
                _ => {}
            }
        }

        if let Some(updated_authorize_url) = &update.authorize_url
            && let AuthorizationPlain::OAuth2Pkce { authorize_url, .. } = auth
        {
            *authorize_url = updated_authorize_url.to_string();
        }

        if let Some(updated_client_id) = &update.client_id {
            match auth {
                AuthorizationPlain::OAuth2Client { client_id, .. } => {
                    *client_id = updated_client_id.to_string();
                }
                AuthorizationPlain::OAuth2Pkce { client_id, .. } => {
                    *client_id = updated_client_id.to_string();
                }
                _ => {}
            }
        }

        if let Some(updated_client_secret) = &update.client_secret
            && let AuthorizationPlain::OAuth2Client { client_secret, .. } = auth
        {
            *client_secret = updated_client_secret.to_string();
        }

        if let Some(updated_audience) = &update.audience
            && let AuthorizationPlain::OAuth2Client { audience, .. } = auth
        {
            *audience = updated_audience.to_string();
        }

        if let Some(updated_scope) = &update.scope {
            match auth {
                AuthorizationPlain::OAuth2Client { scope, .. } => {
                    *scope = updated_scope.to_string();
                }
                AuthorizationPlain::OAuth2Pkce { scope, .. } => {
                    *scope = updated_scope.to_string();
                }
                _ => {}
            }
        }

        if let Some(updated_selected_certificate) = &update.selected_certificate
            && let AuthorizationPlain::OAuth2Client {
                selected_certificate,
                ..
            } = auth
        {
            *selected_certificate = updated_selected_certificate.clone();
        }

        if let Some(updated_selected_proxy) = &update.selected_proxy
            && let AuthorizationPlain::OAuth2Client { selected_proxy, .. } = auth
        {
            *selected_proxy = updated_selected_proxy.clone();
        }

        if let Some(updated_send_credentials_in_body) = &update.send_credentials_in_body {
            match auth {
                AuthorizationPlain::OAuth2Client {
                    send_credentials_in_body,
                    ..
                } => {
                    *send_credentials_in_body = *updated_send_credentials_in_body;
                }
                AuthorizationPlain::OAuth2Pkce {
                    send_credentials_in_body,
                    ..
                } => {
                    *send_credentials_in_body = *updated_send_credentials_in_body;
                }
                _ => {}
            }
        }

        if let Some(updated_use_cert_and_proxy) = &update.use_cert_and_proxy_for_key_validation
            && let AuthorizationPlain::OAuth2Client {
                use_cert_and_proxy_for_key_validation,
                ..
            } = auth
        {
            // Only persist when set to true
            *use_cert_and_proxy_for_key_validation = updated_use_cert_and_proxy.filter(|v| *v);
        }

        if let Some(validation_warnings) = &update.validation_warnings {
            auth.set_validation_warnings(if validation_warnings.is_empty() {
                None
            } else {
                Some(validation_warnings.clone())
            });
        };

        let updated_name = auth.get_title();
        let updated_validation_state = auth.get_validation_state();
        let updated_validation_warnings = auth.get_validation_warnings().clone();
        let updated_validation_errors = auth.get_validation_errors().clone();

        let response = UpdateWithNavigationResponse {
            navigation: info.check_parameter_navigation_update(
                &update.id,
                &updated_name,
                updated_validation_state,
                EntityType::Authorization,
            ),
            validation_warnings: updated_validation_warnings.clone(),
            validation_errors: updated_validation_errors.clone(),
        };

        // Update request entry selections
        for request_entry in info.workspace.requests.entities.values_mut() {
            let auth = request_entry.selected_authorization_as_mut();
            if auth.id == update.id {
                auth.name = updated_name.clone();
            }
        }

        // Update workspace default entry selection
        let auth = info.workspace.defaults.selected_authorization_as_mut();
        if auth.id == update.id {
            auth.name = updated_name;
        }

        Ok(response)
    }

    /// List authorizations that are stored in the public or private workbook files
    pub fn list_workbook_authorization_ids(
        &mut self,
        workspace_id: &str,
    ) -> Result<Vec<String>, ApicizeAppError> {
        let info = self.get_workspace_info(workspace_id)?;
        let ids = info
            .navigation
            .authorizations
            .public
            .iter()
            .map(|auth| auth.id.clone())
            .chain(
                info.navigation
                    .authorizations
                    .private
                    .iter()
                    .map(|auth| auth.id.clone()),
            )
            .collect::<Vec<String>>();
        Ok(ids)
    }

    pub fn get_certificate(
        &self,
        workspace_id: &str,
        certificate_id: &str,
    ) -> Result<Certificate, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.certificates.entities.get(certificate_id) {
            Some(c) => Ok(c.clone()),
            None => Err(ApicizeAppError::InvalidCertificate(certificate_id.into())),
        }
    }

    pub fn get_certificate_title(
        &self,
        workspace_id: &str,
        certificate_id: &str,
    ) -> Result<String, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.certificates.entities.get(certificate_id) {
            Some(entry) => Ok(entry.get_title()),
            None => Err(ApicizeAppError::InvalidRequest(certificate_id.into())),
        }
    }

    pub fn add_certificate(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let certificate = match clone_from_id {
            Some(other_id) => match info.workspace.certificates.get(other_id) {
                Some(other) => other.clone_as_new(Self::create_copy_name(&other.get_title())),
                None => return Err(ApicizeAppError::InvalidCertificate(other_id.to_owned())),
            },
            None => Certificate::default(),
        };
        Self::perform_add_certificate(info, relative_to, relative_position, certificate)
    }

    pub fn clone_certificate(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        certificate: Certificate,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        Self::perform_add_certificate(
            info,
            relative_to,
            relative_position,
            certificate.clone_as_new(certificate.get_title()),
        )
    }

    fn perform_add_certificate(
        info: &mut WorkspaceInfo,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        certificate: Certificate,
    ) -> Result<String, ApicizeAppError> {
        info.dirty = true;
        let id = certificate.get_id().to_string();
        info.workspace
            .certificates
            .add_entity(certificate, relative_to, relative_position)?;
        Ok(id)
    }

    pub fn delete_certificate(
        &mut self,
        workspace_id: &str,
        certificate_id: &str,
    ) -> Result<Option<InvalidSelections>, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;
        info.workspace.certificates.remove_entity(certificate_id)?;
        info.navigation
            .delete_navigation_entity(certificate_id, EntityType::Certificate);
        Ok(info.workspace.validate_selections())
    }

    pub fn move_certificate(
        &mut self,
        workspace_id: &str,
        certificate_id: &str,
        relative_to: &str,
        relative_position: IndexedEntityPosition,
    ) -> Result<bool, ApicizeAppError> {
        let workspace = self.get_workspace_mut(workspace_id)?;
        Ok(workspace
            .certificates
            .move_entity(certificate_id, relative_to, relative_position)?)
    }

    pub fn update_certificate(
        &mut self,
        workspace_id: &str,
        update: &CertificateUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        let mut cert = match info.workspace.certificates.entities.get_mut(&update.id) {
            Some(Certificate::Cipher(_cipher)) => {
                return Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                    description: "Unable to edit encrypted certificate".to_string(),
                }));
            }
            Some(Certificate::Plain(cert)) => cert.as_mut(),
            None => {
                return Err(ApicizeAppError::InvalidCertificate(update.id.to_string()));
            }
        };

        // Handle switching certificate types before applying other values
        match update.cert_type {
            Some(CertificateUpdateType::PKCS12) => {
                match &mut cert {
                    CertificatePlain::PKCS12 { .. } => {}
                    _ => {
                        *cert = CertificatePlain::PKCS12 {
                            id: update.id.to_string(),
                            name: cert.get_name().to_string(),
                            pfx: vec![],
                            password: None,
                            validation_state: ValidationState::empty(),
                            validation_warnings: None,
                            validation_errors: None,
                        };
                    }
                };
            }
            Some(CertificateUpdateType::PKCS8PEM) => match cert {
                CertificatePlain::PKCS8PEM { .. } => {}
                _ => {
                    *cert = CertificatePlain::PKCS8PEM {
                        id: update.id.to_string(),
                        name: cert.get_name().to_string(),
                        pem: vec![],
                        key: vec![],
                        validation_state: ValidationState::empty(),
                        validation_warnings: None,
                        validation_errors: None,
                    };
                }
            },
            Some(CertificateUpdateType::PEM) => match cert {
                CertificatePlain::PEM { .. } => {}
                _ => {
                    *cert = CertificatePlain::PEM {
                        id: update.id.to_string(),
                        name: cert.get_name().to_string(),
                        pem: vec![],
                        validation_state: ValidationState::empty(),
                        validation_warnings: None,
                        validation_errors: None,
                    };
                }
            },
            None => {}
        }

        if let Some(updated_name) = &update.name {
            match cert {
                CertificatePlain::PKCS12 { name, .. } => {
                    *name = updated_name.to_string();
                }
                CertificatePlain::PKCS8PEM { name, .. } => {
                    *name = updated_name.to_string();
                }
                CertificatePlain::PEM { name, .. } => {
                    *name = updated_name.to_string();
                }
            }
            cert.validate_name();
        }

        if let Some(updated_pfx) = &update.pfx
            && let CertificatePlain::PKCS12 { pfx, .. } = cert
        {
            *pfx = updated_pfx.to_vec();
        }

        if let Some(updated_password) = &update.password
            && let CertificatePlain::PKCS12 { password, .. } = cert
        {
            *password = updated_password.clone();
        }

        if let Some(updated_pem) = &update.pem {
            match cert {
                CertificatePlain::PKCS8PEM { pem, .. } => {
                    *pem = updated_pem.to_vec();
                }
                CertificatePlain::PEM { pem, .. } => {
                    *pem = updated_pem.to_vec();
                }
                _ => {}
            }
        }

        if let Some(updated_key) = &update.key
            && let CertificatePlain::PKCS8PEM { key, .. } = cert
        {
            *key = updated_key.to_vec();
        }

        let updated_name = cert.get_title();
        let updated_validation_state = cert.get_validation_state();
        let updated_validation_warnings = cert.get_validation_warnings().clone();
        let updated_validation_errors = cert.get_validation_errors().clone();

        let response = UpdateWithNavigationResponse {
            navigation: info.check_parameter_navigation_update(
                &update.id,
                &updated_name,
                updated_validation_state,
                EntityType::Certificate,
            ),
            validation_warnings: updated_validation_warnings.clone(),
            validation_errors: updated_validation_errors.clone(),
        };

        // Update request entry selections
        for request_entry in info.workspace.requests.entities.values_mut() {
            let cert = request_entry.selected_certificate_as_mut();
            if cert.id == update.id {
                cert.name = updated_name.clone();
            }
        }

        // Update workspace default entry selection
        let cert = info.workspace.defaults.selected_certificate_as_mut();
        if cert.id == update.id {
            cert.name = updated_name;
        }

        Ok(response)
    }

    pub fn get_proxy(&self, workspace_id: &str, proxy_id: &str) -> Result<&Proxy, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.proxies.entities.get(proxy_id) {
            Some(p) => Ok(p),
            None => Err(ApicizeAppError::InvalidCertificate(proxy_id.into())),
        }
    }

    pub fn get_proxy_title(
        &self,
        workspace_id: &str,
        proxy_id: &str,
    ) -> Result<String, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.proxies.entities.get(proxy_id) {
            Some(entry) => Ok(entry.get_title()),
            None => Err(ApicizeAppError::InvalidRequest(proxy_id.into())),
        }
    }

    pub fn add_proxy(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        let proxy = match clone_from_id {
            Some(other_id) => match info.workspace.proxies.get(other_id) {
                Some(other) => other.clone_as_new(Self::create_copy_name(other.get_name())),
                None => return Err(ApicizeAppError::InvalidProxy(other_id.to_owned())),
            },
            None => Proxy::default(),
        };
        Self::perform_add_proxy(info, relative_to, relative_position, proxy)
    }

    pub fn clone_proxy(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        proxy: Proxy,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        Self::perform_add_proxy(
            info,
            relative_to,
            relative_position,
            proxy.clone_as_new(proxy.get_title()),
        )
    }

    fn perform_add_proxy(
        info: &mut WorkspaceInfo,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        proxy: Proxy,
    ) -> Result<String, ApicizeAppError> {
        info.dirty = true;
        let id = proxy.get_id().to_string();
        info.workspace
            .proxies
            .add_entity(proxy, relative_to, relative_position)?;
        Ok(id)
    }

    pub fn delete_proxy(
        &mut self,
        workspace_id: &str,
        proxy_id: &str,
    ) -> Result<Option<InvalidSelections>, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;
        info.workspace.proxies.remove_entity(proxy_id)?;
        info.navigation
            .delete_navigation_entity(proxy_id, EntityType::Proxy);
        Ok(info.workspace.validate_selections())
    }

    pub fn move_proxy(
        &mut self,
        workspace_id: &str,
        proxy_id: &str,
        relative_to: &str,
        relative_position: IndexedEntityPosition,
    ) -> Result<bool, ApicizeAppError> {
        let workspace = self.get_workspace_mut(workspace_id)?;
        let result = workspace
            .proxies
            .move_entity(proxy_id, relative_to, relative_position)?;
        Ok(result)
    }

    pub fn update_proxy(
        &mut self,
        workspace_id: &str,
        update: &ProxyUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        let proxy = match info.workspace.proxies.entities.get_mut(&update.id) {
            Some(Proxy::Cipher(_cipher)) => {
                return Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                    description: "Unable to edit encrypted proxy".to_string(),
                }));
            }
            Some(Proxy::Plain(proxy)) => proxy.as_mut(),
            None => {
                return Err(ApicizeAppError::InvalidProxy(update.id.to_string()));
            }
        };

        if let Some(name) = &update.name {
            proxy.name = name.to_string();
            proxy.validate_name();
        }

        if let Some(url) = &update.url {
            proxy.url = url.to_string();
            proxy.validate_url();
        }

        let updated_name = proxy.get_title();
        let updated_validation_state = proxy.validation_state;
        let updated_validation_warnings = proxy.validation_warnings.clone();
        let updated_validation_errors = proxy.validation_errors.clone();

        let response = UpdateWithNavigationResponse {
            navigation: info.check_parameter_navigation_update(
                &update.id,
                &updated_name,
                updated_validation_state,
                EntityType::Proxy,
            ),
            validation_warnings: updated_validation_warnings.clone(),
            validation_errors: updated_validation_errors.clone(),
        };

        // Update request entry selections
        for request_entry in info.workspace.requests.entities.values_mut() {
            let proxy = request_entry.selected_proxy_as_mut();
            if proxy.id == update.id {
                proxy.name = updated_name.clone();
            }
        }

        // Update workspace default entry selection
        let proxy = info.workspace.defaults.selected_proxy_as_mut();
        if proxy.id == update.id {
            proxy.name = updated_name;
        }

        Ok(response)
    }

    pub fn get_defaults(
        &self,
        workspace_id: &str,
    ) -> Result<WorkbookDefaultParameters, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        Ok(workspace.defaults.clone())
    }

    pub fn update_defaults(
        &mut self,
        workspace_id: &str,
        update: &DefaultsUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        if let Some(selected_scenario) = &update.selected_scenario {
            info.workspace.defaults.selected_scenario = selected_scenario.clone();
        }

        if let Some(selected_authorization) = &update.selected_authorization {
            info.workspace.defaults.selected_authorization = selected_authorization.clone();
        }

        if let Some(selected_certificate) = &update.selected_certificate {
            info.workspace.defaults.selected_certificate = selected_certificate.clone();
        }

        if let Some(selected_proxy) = &update.selected_proxy {
            info.workspace.defaults.selected_proxy = selected_proxy.clone();
        }

        if let Some(selected_data_set) = &update.selected_data {
            info.workspace.defaults.selected_data = selected_data_set.clone();
        }

        let old_validation_state = info.workspace.defaults.validation_state;
        if let Some(validation_warnings) = &update.validation_warnings {
            info.workspace
                .defaults
                .set_validation_warnings(Some(validation_warnings.clone()));
        };

        info.workspace.validate_selections();

        let validation_warnings = info.workspace.defaults.validation_warnings.clone();
        let validation_errors = info.workspace.defaults.validation_errors.clone();
        let updated_validation_state = info.workspace.defaults.validation_state;

        let response = UpdateWithNavigationResponse {
            navigation: if updated_validation_state != old_validation_state {
                Some(UpdatedNavigationEntry {
                    id: info.navigation.defaults.id.clone(),
                    name: info.navigation.defaults.name.clone(),
                    entity_type: EntityType::Defaults,
                    validation_state: updated_validation_state,
                    execution_state: ExecutionState::empty(),
                    disabled: false,
                    encrypted: false,
                    parameter_store: None,
                })
            } else {
                None
            },
            validation_warnings,
            validation_errors,
        };

        Ok(response)
    }

    fn insert_default_selection(selection: &Option<Selection>, results: &mut Vec<Selection>) {
        results.insert(
            0,
            Selection {
                id: Selection::DEFAULT_SELECTION_ID.to_string(),
                name: match selection {
                    Some(s) => {
                        if s.id == Selection::NO_SELECTION_ID {
                            "Default (None Configured)".to_string()
                        } else {
                            format!("Default ({})", s.name)
                        }
                    }
                    None => "Default (None Configured)".to_string(),
                },
            },
        );
    }

    /// Find the parent ID for the specified request
    fn get_request_parent_id(request_id: &str, workspace: &Workspace) -> Option<String> {
        let request_id_as_string = request_id.to_string();
        workspace
            .requests
            .child_ids
            .iter()
            .find_map(|(parent_id, child_ids)| {
                if child_ids.contains(&request_id_as_string) {
                    Some(parent_id.to_owned())
                } else {
                    None
                }
            })
    }

    /// Count descendant nodes for capacity estimation
    fn count_descendant_nodes(requests: &IndexedEntities<RequestEntry>, root_id: &str) -> usize {
        let mut count = 0;
        let mut to_count = VecDeque::new();
        to_count.push_back(root_id);
        let mut visited = HashSet::new();

        while let Some(id) = to_count.pop_front() {
            if !visited.insert(id) {
                continue;
            }

            if let Some(child_ids) = requests.child_ids.get(id) {
                count += child_ids.len();
                for child_id in child_ids {
                    to_count.push_back(child_id);
                }
            }
        }

        // Return at least 4 to ensure some pre-allocation benefit
        count.max(4)
    }

    /// Create a copy name with pre-allocated capacity
    fn create_copy_name(original_name: &str) -> String {
        let mut copy_name = String::with_capacity(original_name.len() + 7); // " (Copy)"
        copy_name.push_str(original_name);
        copy_name.push_str(" (Copy)");
        copy_name
    }

    pub fn add_data_set(
        &mut self,
        workspace_id: &str,
        relative_to: Option<&str>,
        relative_position: Option<IndexedEntityPosition>,
        clone_from_id: Option<&str>,
    ) -> Result<String, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;
        let data_set = match clone_from_id {
            Some(other_id) => match info.workspace.data.get(other_id) {
                Some(other) => {
                    let clone = other.clone_as_new(Self::create_copy_name(&other.name));
                    if let Some(existing_content) = info.data_set_content.get(&other.id) {
                        info.data_set_content
                            .insert(clone.id.to_string(), existing_content.clone());
                    }
                    clone
                }
                None => return Err(ApicizeAppError::InvalidDataSet(other_id.to_owned())),
            },
            None => DataSet::default(),
        };
        let id = data_set.id.clone();
        info.workspace
            .data
            .add_entity(data_set, relative_to, relative_position)?;
        Ok(id)
    }

    pub fn delete_data_set(
        &mut self,
        workspace_id: &str,
        data_set_id: &str,
    ) -> Result<Option<InvalidSelections>, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;
        info.workspace.data.remove_entity(data_set_id)?;
        info.data_set_content.remove(data_set_id);
        info.navigation
            .delete_navigation_entity(data_set_id, EntityType::DataSet);
        Ok(info.workspace.validate_selections())
    }

    pub fn move_data_set(
        &mut self,
        workspace_id: &str,
        data_set_id: &str,
        relative_to: &str,
        relative_position: IndexedEntityPosition,
    ) -> Result<bool, ApicizeAppError> {
        let workspace = self.get_workspace_mut(workspace_id)?;
        Ok(workspace
            .data
            .move_entity(data_set_id, relative_to, relative_position)?)
    }

    pub fn update_data_set(
        &mut self,
        workspace_id: &str,
        update: &DataSetUpdate,
    ) -> Result<UpdateWithNavigationResponse, ApicizeAppError> {
        let info = self.get_workspace_info_mut(workspace_id)?;
        info.dirty = true;

        let id = update.id.to_string();

        let data_set = match info.workspace.data.entities.get_mut(&id) {
            Some(data_set) => data_set,
            None => {
                return Err(ApicizeAppError::InvalidDataSet(id));
            }
        };

        let content = match info.data_set_content.get_mut(&id) {
            Some(content) => content,
            None => {
                let content = DataSetContent::default();
                info.data_set_content.insert(id.clone(), content);
                info.data_set_content.get_mut(&id).unwrap()
            }
        };

        if let Some(name) = &update.name {
            data_set.name = name.to_string();
            data_set.validate_name();
        }

        if let Some(source_type) = &update.source_type {
            info.dirty = true;
            data_set.source_type = source_type.clone();
            data_set.validate_source();
        }

        let data_set_is_file = data_set.source_type != DataSourceType::JSON;

        if let Some(source_file_name) = &update.source_file_name
            && data_set_is_file
        {
            info.dirty = true;
            content.dirty = true;
            data_set.source = source_file_name.to_string();
            data_set.validate_source();
        }

        if let Some(source_text) = &update.source_text
            && data_set.source_type != DataSourceType::FileCSV
        {
            info.dirty = true;
            if !data_set_is_file {
                data_set.source = source_text.to_string();
            }
            content.dirty = true;
            content.source_text = Some(source_text.to_string());
        }

        if let Some(csv_columns) = &update.csv_columns {
            content.csv_columns = Some(csv_columns.clone());
            content.dirty = true;
        }

        if let Some(csv_rows) = &update.csv_rows {
            content.csv_rows = Some(csv_rows.clone());
            content.dirty = true;
        }

        let updated_name = data_set.get_title();
        let updated_validation_state = data_set.validation_state;
        let updated_validation_warnings = data_set.validation_warnings.clone();
        let updated_validation_errors = data_set.validation_errors.clone();

        let response = UpdateWithNavigationResponse {
            navigation: info.check_parameter_navigation_update(
                &id,
                &updated_name,
                updated_validation_state,
                EntityType::DataSet,
            ),
            validation_warnings: updated_validation_warnings.clone(),
            validation_errors: updated_validation_errors.clone(),
        };

        // Update request entry selections
        for request_entry in info.workspace.requests.entities.values_mut() {
            let data = request_entry.selected_data_as_mut();
            if data.id == id {
                data.name = updated_name.clone();
            }
        }

        // Update workspace default entry selection
        let data = info.workspace.defaults.selected_data_as_mut();
        if data.id == id {
            data.name = updated_name;
        }

        Ok(response)
    }

    /// Load data contetn from file, return content and, if applicable, updated navigation entry
    pub fn load_data_set_from_file(
        &mut self,
        workspace_id: &str,
        data_set_id: &str,
        absolute_file_name: &PathBuf,
        relative_file_name: &str,
    ) -> Result<OpenDataSetFileResponse, ApicizeAppError> {
        let mut data_set = self.get_data_set(workspace_id, data_set_id)?;
        let info = self.get_workspace_info_mut(workspace_id)?;

        let data_set_content = if data_set.source_type == DataSourceType::FileCSV {
            match csv::ReaderBuilder::new().from_path(absolute_file_name) {
                Ok(mut rdr) => {
                    let mut has_id = false;
                    let mut columns: Vec<String> = rdr
                        .headers()?
                        .iter()
                        .map(|h| {
                            if h == "_id" {
                                has_id = true;
                            }
                            h.to_owned()
                        })
                        .collect();

                    if !has_id {
                        columns.push("_id".to_string());
                    }

                    match rdr
                        .records()
                        .map(|result| {
                            result.map(|mut record| {
                                record.push_field(&Uuid::new_v4().to_string());
                                columns
                                    .iter()
                                    .zip(record.iter())
                                    .map(|(h, v)| (h.clone(), v.to_owned()))
                                    .collect()
                            })
                        })
                        .collect()
                    {
                        Ok(rows) => {
                            data_set.source_error = None;
                            Some(DataSetContent {
                                csv_columns: Some(columns),
                                csv_rows: Some(rows),
                                source_text: None,
                                dirty: false,
                            })
                        }
                        Err(err) => {
                            data_set.source_error = Some(err.to_string());
                            None
                        }
                    }
                }
                Err(err) => {
                    data_set.source_error = Some(err.to_string());
                    None
                }
            }
        } else {
            let data = fs::read_to_string(absolute_file_name)?;
            Some(DataSetContent {
                csv_columns: None,
                csv_rows: None,
                source_text: Some(data),
                dirty: false,
            })
        };

        // Cache file content for external file data sets
        if let Some(content) = &data_set_content
            && data_set.source_type != DataSourceType::JSON
        {
            info.data_set_content
                .insert(data_set_id.to_string(), content.clone());
        }

        let source_changed = if data_set.source_type == DataSourceType::JSON {
            false
        } else {
            data_set.source != relative_file_name
        };

        if source_changed {
            data_set.source = relative_file_name.to_string();
        }

        data_set.perform_validation();

        Ok(OpenDataSetFileResponse {
            relative_file_name: relative_file_name.to_string(),
            data_set_content,
            validation_errors: data_set.validation_errors.clone(),
        })
    }

    /// Return a list of all external data elements
    pub fn list_data(&self, workspace_id: &str) -> Result<Vec<DataSet>, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        Ok(workspace
            .data
            .entities
            .values()
            .cloned()
            .collect::<Vec<DataSet>>())
    }

    /// Return specified external data element
    pub fn get_data_set(
        &self,
        workspace_id: &str,
        data_id: &str,
    ) -> Result<DataSet, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.data.get(data_id) {
            Some(data) => Ok(data.clone()),
            None => Err(ApicizeAppError::InvalidDataSet(data_id.into())),
        }
    }

    pub fn get_data_title(
        &self,
        workspace_id: &str,
        data_id: &str,
    ) -> Result<String, ApicizeAppError> {
        let workspace = self.get_workspace(workspace_id)?;
        match workspace.data.get(data_id) {
            Some(entry) => Ok(entry.get_title()),
            None => Err(ApicizeAppError::InvalidRequest(data_id.into())),
        }
    }

    /// Build a list of parameters, optionally including the default selections
    /// for a specified request
    pub fn list_parameters(
        &self,
        workspace_id: &str,
        active_request_id: Option<&str>,
    ) -> Result<WorkspaceParameters, ApicizeAppError> {
        let info = self.get_workspace_info(workspace_id)?;

        let mut scenarios = info.navigation.scenarios.generate_selection_list();
        let mut authorizations = info.navigation.authorizations.generate_selection_list();
        let mut certificates = info.navigation.certificates.generate_selection_list();
        let mut proxies = info.navigation.proxies.generate_selection_list();
        let mut data: Vec<Selection> = vec![Selection::new_none()];
        data.extend(info.navigation.data_sets.iter().map(|d| Selection {
            id: d.id.clone(),
            name: d.name.clone(),
        }));

        if let Some(request_id) = active_request_id {
            let mut default_scenario: Option<Selection> = None;
            let mut default_authorization: Option<Selection> = None;
            let mut default_certificate: Option<Selection> = None;
            let mut default_proxy: Option<Selection> = None;
            let mut default_data: Option<Selection> = None;

            let mut id = request_id.to_string();
            let mut is_self = true;

            loop {
                match info.workspace.requests.entities.get(&id) {
                    Some(request) => {
                        if is_self {
                            is_self = false;
                        } else {
                            if default_scenario.is_none() {
                                let scenario = request.selected_scenario();
                                if !scenario.is_default() {
                                    default_scenario = Some(
                                        if let Some(m) =
                                            scenarios.iter().find(|s| s.id == scenario.id)
                                        {
                                            m.clone()
                                        } else {
                                            scenario.clone()
                                        },
                                    );
                                }
                            }

                            if default_authorization.is_none() {
                                let auth = request.selected_authorization();
                                if !auth.is_default() {
                                    default_authorization = Some(
                                        if let Some(m) =
                                            authorizations.iter().find(|s| s.id == auth.id)
                                        {
                                            m.clone()
                                        } else {
                                            auth.clone()
                                        },
                                    );
                                }
                            }

                            if default_certificate.is_none() {
                                let cert = request.selected_certificate();
                                if !cert.is_default() {
                                    default_certificate = Some(
                                        if let Some(m) =
                                            certificates.iter().find(|s| s.id == cert.id)
                                        {
                                            m.clone()
                                        } else {
                                            cert.clone()
                                        },
                                    );
                                }
                            }

                            if default_proxy.is_none() {
                                let proxy = request.selected_proxy();
                                if !proxy.is_default() {
                                    default_proxy = Some(
                                        if let Some(m) = proxies.iter().find(|s| s.id == proxy.id) {
                                            m.clone()
                                        } else {
                                            proxy.clone()
                                        },
                                    );
                                }
                            }

                            if default_data.is_none() {
                                let d = request.selected_data();
                                if !d.is_default() {
                                    default_data =
                                        Some(if let Some(m) = data.iter().find(|s| s.id == d.id) {
                                            m.clone()
                                        } else {
                                            d.clone()
                                        });
                                }
                            }
                        }
                    }
                    None => return Err(ApicizeAppError::InvalidRequest(id.to_string())),
                }

                // If we have assigned all then exit loop
                if default_scenario.is_some()
                    && default_authorization.is_some()
                    && default_certificate.is_some()
                    && default_proxy.is_some()
                    && default_data.is_some()
                {
                    break;
                }

                // Get the next parent ID, if there is one
                match Self::get_request_parent_id(&id, &info.workspace) {
                    Some(parent_id) => id = parent_id,
                    None => {
                        break;
                    }
                }
            }

            if default_scenario.is_none()
                && let Some(m) = scenarios
                    .iter()
                    .find(|s| s.id == info.workspace.defaults.selected_scenario.id)
            {
                default_scenario = Some(m.clone());
            }
            if default_authorization.is_none()
                && let Some(m) = authorizations
                    .iter()
                    .find(|s| s.id == info.workspace.defaults.selected_authorization.id)
            {
                default_authorization = Some(m.clone());
            }
            if default_certificate.is_none()
                && let Some(m) = certificates
                    .iter()
                    .find(|s| s.id == info.workspace.defaults.selected_certificate.id)
            {
                default_certificate = Some(m.clone());
            }
            if default_proxy.is_none()
                && let Some(m) = proxies
                    .iter()
                    .find(|s| s.id == info.workspace.defaults.selected_proxy.id)
            {
                default_proxy = Some(m.clone());
            }
            if default_data.is_none()
                && let Some(m) = data
                    .iter()
                    .find(|s| s.id == info.workspace.defaults.selected_data.id)
            {
                default_data = Some(m.clone());
            }
            Self::insert_default_selection(&default_scenario, &mut scenarios);
            Self::insert_default_selection(&default_authorization, &mut authorizations);
            Self::insert_default_selection(&default_certificate, &mut certificates);
            Self::insert_default_selection(&default_proxy, &mut proxies);
            Self::insert_default_selection(&default_data, &mut data);
        }

        Ok(WorkspaceParameters {
            scenarios,
            authorizations,
            certificates,
            proxies,
            data,
        })
    }
}

/// Move any query string parameters included in request URLs to the requests'
/// query string parameters (appended after any existing parameters),
/// returning updates for each request that was changed
pub fn move_url_query_params(workspace: &mut Workspace) -> Vec<EntityUpdate> {
    let mut updates = Vec::new();
    for entry in workspace.requests.entities.values_mut() {
        if let RequestEntry::Request(request) = entry
            && move_request_url_query_params(request)
        {
            updates.push(EntityUpdate::Request(
                RequestUpdate::from_url_and_query_string_params(request),
            ));
        }
    }
    updates
}

/// Move query string parameters from the request URL, returning true if the request was changed
fn move_request_url_query_params(request: &mut Request) -> bool {
    let Some(idx_query) = request.url.find('?') else {
        return false;
    };

    let after_query = &request.url[idx_query + 1..];
    let (query, fragment) = match after_query.find('#') {
        Some(idx_fragment) => after_query.split_at(idx_fragment),
        None => (after_query, ""),
    };

    let Ok(url_params) = serde_urlencoded::from_str::<Vec<(String, String)>>(query) else {
        return false;
    };

    let params = request.query_string_params.get_or_insert_with(Vec::new);
    for (name, value) in url_params {
        params.push(NameValuePair {
            name,
            value,
            disabled: None,
        });
    }
    if params.is_empty() {
        request.query_string_params = None;
    }

    request.url = format!("{}{}", &request.url[..idx_query], fragment);
    true
}

impl WorkspaceInfo {
    /// Check parameter and returns update to navigation if required
    pub fn check_parameter_navigation_update(
        &mut self,
        id: &str,
        updated_name: &str,
        updated_validation_state: ValidationState,
        entity_type: EntityType,
    ) -> Option<UpdatedNavigationEntry> {
        let entry = if entity_type == EntityType::DataSet {
            self.navigation.data_sets.iter_mut().find(|e| e.id == id)
        } else {
            let section = match entity_type {
                EntityType::Scenario => &mut self.navigation.scenarios,
                EntityType::Authorization => &mut self.navigation.authorizations,
                EntityType::Certificate => &mut self.navigation.certificates,
                EntityType::Proxy => &mut self.navigation.proxies,
                _ => {
                    return None;
                }
            };

            let mut entry = section.public.iter_mut().find(|e| e.id == id);
            if entry.is_none() {
                entry = section.private.iter_mut().find(|e| e.id == id);
            }
            if entry.is_none() {
                entry = section.vault.iter_mut().find(|e| e.id == id);
            }
            entry
        };

        if let Some(entry) = entry {
            let requires_update =
                entry.name != updated_name || entry.validation_state != updated_validation_state;

            if requires_update {
                entry.name = updated_name.to_string();
                entry.validation_state = updated_validation_state;

                // e.execution_state = execution_state.clone();
                Some(UpdatedNavigationEntry {
                    id: id.to_string(),
                    name: updated_name.to_string(),
                    entity_type,
                    validation_state: updated_validation_state,
                    execution_state: entry.execution_state,
                    disabled: false,
                    encrypted: entry.encrypted,
                    parameter_store: entry.parameter_store,
                })
            } else {
                None
            }
        } else {
            None
        }
    }

    fn append_results(
        workspace: &Workspace,
        request_or_group_id: &str,
        results: &mut HashSet<String>,
    ) {
        if let Some(entry) = workspace.requests.entities.get(request_or_group_id) {
            let data = entry.selected_data();
            if data.is_none() {
                return;
            }
            if data.is_default() {
                match workspace.requests.parent_ids.get(request_or_group_id) {
                    Some(parent_id) => Self::append_results(workspace, parent_id, results),
                    None => {
                        if !workspace.defaults.selected_data.is_default_or_none() {
                            results.insert(workspace.defaults.selected_data.id.to_string());
                        }
                    }
                }
            } else {
                results.insert(data.id.to_string());
            }
        }
    }

    /// Return a list of any Data Sets used by the specified request or decendants
    pub fn get_request_data_set_ids(
        &self,
        request_or_group_id: &str,
    ) -> Result<HashSet<String>, ApicizeAppError> {
        let mut results = HashSet::<String>::new();
        Self::append_results(&self.workspace, request_or_group_id, &mut results);
        if let Some(child_ids) = self.workspace.requests.child_ids.get(request_or_group_id) {
            for child_id in child_ids {
                Self::append_results(&self.workspace, child_id, &mut results);
            }
        }
        Ok(results)
    }

    /// Build a request execution struct
    pub fn rebuild_request_execution(
        &mut self,
        request_or_group_id: &str,
    ) -> Result<RequestExecution, ApicizeAppError> {
        let menu = self.build_result_menu_items(request_or_group_id)?;
        let mut execution_state = ExecutionState::empty();
        let active_summaries = self
            .execution_results
            .get_summaries(request_or_group_id, true)
            .values()
            .flatten()
            .map(|s| {
                let result_state = match s.success {
                    ExecutionResultSuccess::Success => ExecutionState::SUCCESS,
                    ExecutionResultSuccess::Failure => ExecutionState::FAILURE,
                    ExecutionResultSuccess::Error => ExecutionState::ERROR,
                };
                execution_state |= result_state;
                (s.exec_ctr, (*s).to_owned())
            })
            .collect::<IndexMap<usize, ExecutionResultSummary>>();

        let execution = RequestExecution {
            menu,
            execution_state,
            active_summaries,
        };
        self.executions
            .insert(request_or_group_id.to_string(), execution.clone());
        Ok(execution)
    }

    /// Update execution state for the specified set of requests/groups
    pub fn update_execution_state(
        &mut self,
        executing_request_or_group_id: &str,
        request_or_group_ids: impl Iterator<Item = impl AsRef<str>>,
    ) {
        let executing_request_ids = self
            .executions
            .iter()
            .filter_map(|(request_or_group_id, exec)| {
                if exec.execution_state == ExecutionState::RUNNING
                    && request_or_group_id != executing_request_or_group_id
                {
                    Some(request_or_group_id.to_string())
                } else {
                    None
                }
            })
            .collect::<HashSet<String>>();

        request_or_group_ids.for_each(|request_id| {
            let request_id = request_id.as_ref();
            let execution_menu = self.build_result_menu_items(request_id).unwrap();

            let mut execution_state = ExecutionState::empty();

            let active_summaries = self
                .execution_results
                .get_summaries(request_id, true)
                .values()
                .flatten()
                .map(|s| {
                    let result_state = match s.success {
                        ExecutionResultSuccess::Success => ExecutionState::SUCCESS,
                        ExecutionResultSuccess::Failure => ExecutionState::FAILURE,
                        ExecutionResultSuccess::Error => ExecutionState::ERROR,
                    };
                    execution_state |= result_state;
                    (s.exec_ctr, (*s).to_owned())
                })
                .collect::<IndexMap<usize, ExecutionResultSummary>>();

            if executing_request_ids.contains(request_id)
                && request_id != executing_request_or_group_id
            {
                execution_state |= ExecutionState::RUNNING;
            }

            if let Some(nav) = self.get_navigation_mut(request_id) {
                nav.execution_state = execution_state;
            }

            let execution = self.get_execution_mut(request_id);

            execution.menu = execution_menu;
            execution.execution_state = execution_state;
            execution.active_summaries = active_summaries;
        });
    }

    /// Check request navigation name and returns update to navigation if required    
    pub fn check_request_navigation_update(
        &mut self,
        id: &str,
        updated_name: &str,
        updated_validation_state: ValidationState,
        updated_execution_state: ExecutionState,
        updated_disabled: bool,
    ) -> Result<Option<UpdatedNavigationEntry>, ApicizeAppError> {
        Self::check_request_navigation_update_int(
            id,
            updated_name,
            updated_validation_state,
            updated_execution_state,
            updated_disabled,
            &mut self.navigation.requests,
        )
    }

    /// Check request navigation name and returns update to navigation if required
    fn check_request_navigation_update_int(
        id: &str,
        updated_name: &str,
        updated_validation_state: ValidationState,
        updated_execution_state: ExecutionState,
        updated_disabled: bool,
        entries: &mut Vec<NavigationRequestEntry>,
    ) -> Result<Option<UpdatedNavigationEntry>, ApicizeAppError> {
        for entry in entries {
            if id == entry.id {
                let requires_update = entry.name != updated_name
                    || entry.validation_state != updated_validation_state
                    || entry.execution_state != updated_execution_state
                    || entry.disabled != updated_disabled;

                return if requires_update {
                    entry.name = updated_name.to_string();
                    entry.validation_state = updated_validation_state;
                    entry.execution_state = updated_execution_state;
                    entry.disabled = updated_disabled;
                    Ok(Some(UpdatedNavigationEntry {
                        id: id.to_string(),
                        name: updated_name.to_string(),
                        entity_type: EntityType::RequestEntry,
                        validation_state: updated_validation_state,
                        execution_state: updated_execution_state,
                        disabled: entry.disabled,
                        encrypted: false,
                        parameter_store: None,
                    }))
                } else {
                    Ok(None)
                };
            }

            if let Some(children) = &mut entry.children {
                let result = Self::check_request_navigation_update_int(
                    id,
                    updated_name,
                    updated_validation_state,
                    updated_execution_state,
                    updated_disabled,
                    children,
                )?;
                if result.is_some() {
                    return Ok(result);
                }
            }
        }
        Ok(None)
    }

    pub fn check_for_conflicting_data_set_file(
        &self,
        file_name: &str,
        skip_data_set_id: &str,
    ) -> Result<(), ApicizeAppError> {
        self.workspace
            .data
            .entities
            .iter()
            .find_map(|(id, data_set)| {
                if id != skip_data_set_id
                    && data_set.source_type != DataSourceType::JSON
                    && data_set.source == file_name
                {
                    Some(Err(ApicizeAppError::InvalidOperation(format!(
                        "Data set {} already usess {}",
                        data_set.get_title(),
                        file_name,
                    ))))
                } else {
                    None
                }
            })
            .unwrap_or(Ok(()))
    }

    pub fn get_clipboard_payload(
        &self,
        payload_request: ClipboardPayloadRequest,
        indent: usize,
    ) -> Result<Option<PersistableData>, ApicizeAppError> {
        let get_request = |request_id: &str| {
            let request_entry = self
                .workspace
                .requests
                .entities
                .get(request_id)
                .ok_or(ApicizeAppError::InvalidRequest(request_id.to_string()))?;
            if let RequestEntry::Request(request) = request_entry {
                Ok(request)
            } else {
                Err(ApicizeAppError::InvalidRequest(request_id.to_string()))
            }
        };

        let get_group = |group_id: &str| {
            let request_entry = self
                .workspace
                .requests
                .entities
                .get(group_id)
                .ok_or(ApicizeAppError::InvalidRequest(group_id.to_string()))?;
            if let RequestEntry::Group(group) = request_entry {
                Ok(group)
            } else {
                Err(ApicizeAppError::InvalidGroup(group_id.to_string()))
            }
        };

        let get_request_entry_recursive =
            |request_id: &str| -> Result<RequestEntry, ApicizeAppError> {
                fn recurse(
                    request_id: &str,
                    entities: &std::collections::HashMap<String, RequestEntry>,
                    child_ids: &std::collections::HashMap<String, Vec<String>>,
                ) -> Result<RequestEntry, ApicizeAppError> {
                    let entry = entities
                        .get(request_id)
                        .ok_or(ApicizeAppError::InvalidRequest(request_id.to_string()))?;
                    let mut result = entry.clone();
                    if let RequestEntry::Group(group) = &mut result {
                        group.children = if let Some(ids) = child_ids.get(request_id)
                            && !ids.is_empty()
                        {
                            Some(
                                ids.iter()
                                    .map(|child_id| recurse(child_id, entities, child_ids))
                                    .collect::<Result<Vec<RequestEntry>, ApicizeAppError>>()?,
                            )
                        } else {
                            None
                        };
                    }
                    Ok(result)
                }
                recurse(
                    request_id,
                    &self.workspace.requests.entities,
                    &self.workspace.requests.child_ids,
                )
            };

        let get_execution_summaries =
            |exec_ctr: &usize| self.execution_results.get_result_summaries(exec_ctr);
        let get_request_execution_detail = |exec_ctr: &usize| {
            let result = self.execution_results.get_detail(exec_ctr)?;
            if let ExecutionResultDetail::Request(detail) = result {
                Ok(detail)
            } else {
                Err(ApicizeAppError::InvalidExecution(*exec_ctr))
            }
        };

        fn describe_multipart_form(
            data: &HashMap<String, apicize_lib::ApicizeMultipartFormValue>,
        ) -> String {
            data.iter()
                .map(|(name, value)| match value {
                    apicize_lib::ApicizeMultipartFormValue::Text(text) => {
                        format!("{name} = {text}")
                    }
                    apicize_lib::ApicizeMultipartFormValue::File {
                        file_name,
                        content_type,
                        size,
                    } => format!("{name} = [File: {file_name}, {content_type}, {size} bytes]"),
                })
                .collect::<Vec<String>>()
                .join("\n")
        }

        fn body_to_raw(
            body: Option<&apicize_lib::ApicizeBody>,
        ) -> Result<Option<PersistableData>, ApicizeAppError> {
            let Some(body) = body else {
                return Ok(None);
            };
            match body {
                apicize_lib::ApicizeBody::Text { text } => {
                    Ok(Some(PersistableData::Text(text.to_string())))
                }
                apicize_lib::ApicizeBody::JSON { text, .. } => {
                    Ok(Some(PersistableData::Text(text.to_string())))
                }
                apicize_lib::ApicizeBody::XML { text, .. } => {
                    Ok(Some(PersistableData::Text(text.to_string())))
                }
                apicize_lib::ApicizeBody::Form { text, .. } => {
                    Ok(Some(PersistableData::Text(text.to_string())))
                }
                apicize_lib::ApicizeBody::MultipartForm { data } => {
                    Ok(Some(PersistableData::Text(describe_multipart_form(data))))
                }
                apicize_lib::ApicizeBody::Binary { data } => {
                    Ok(Some(PersistableData::Binary(data.clone())))
                }
            }
        }

        fn body_to_preview(
            body: Option<&apicize_lib::ApicizeBody>,
            indent: usize,
        ) -> Result<Option<PersistableData>, ApicizeAppError> {
            let Some(body) = body else {
                return Ok(None);
            };
            match body {
                apicize_lib::ApicizeBody::Text { text } => {
                    Ok(Some(PersistableData::Text(text.to_string())))
                }
                apicize_lib::ApicizeBody::JSON { data, .. } => {
                    let mut buf = Vec::new();
                    let spacer = " ".repeat(indent);
                    let formatter = PrettyFormatter::with_indent(spacer.as_bytes());
                    let mut serializer =
                        serde_json::Serializer::with_formatter(&mut buf, formatter);
                    data.serialize(&mut serializer)?;
                    Ok(Some(PersistableData::Text(String::from_utf8(buf)?)))
                }
                apicize_lib::ApicizeBody::XML { data, .. } => {
                    Ok(Some(PersistableData::Text(serde_xml_rs::to_string(&data)?)))
                }
                apicize_lib::ApicizeBody::Form { data, .. } => Ok(Some(PersistableData::Text(
                    data.iter()
                        .map(|(name, value)| format!("{name} = {value}"))
                        .collect::<Vec<String>>()
                        .join("\n"),
                ))),
                apicize_lib::ApicizeBody::MultipartForm { data } => {
                    Ok(Some(PersistableData::Text(describe_multipart_form(data))))
                }
                apicize_lib::ApicizeBody::Binary { data } => {
                    Ok(Some(PersistableData::Binary(data.clone())))
                }
            }
        }

        match payload_request {
            ClipboardPayloadRequest::Request { request_id } => {
                let entry = get_request_entry_recursive(&request_id)?;
                let data = ClipboardData::RequestEntry {
                    entry: Box::new(StoredRequestEntry::from(entry)),
                };
                Ok(Some(PersistableData::Text(serde_json::to_string(&data)?)))
            }
            ClipboardPayloadRequest::Scenario { scenario_id } => {
                let data = ClipboardData::Scenario {
                    scenario: Box::new(
                        self.workspace
                            .scenarios
                            .entities
                            .get(&scenario_id)
                            .ok_or(ApicizeAppError::InvalidScenario(scenario_id))?
                            .clone(),
                    ),
                };
                Ok(Some(PersistableData::Text(serde_json::to_string(&data)?)))
            }
            ClipboardPayloadRequest::Authorization { authorization_id } => {
                let data = ClipboardData::Authorization {
                    authorization: Box::new(
                        self.workspace
                            .authorizations
                            .entities
                            .get(&authorization_id)
                            .ok_or(ApicizeAppError::InvalidAuthorization(authorization_id))?
                            .clone(),
                    ),
                };

                Ok(Some(PersistableData::Text(serde_json::to_string(&data)?)))
            }
            ClipboardPayloadRequest::Certificate { certificate_id } => {
                let data = ClipboardData::Certificate {
                    certificate: Box::new(
                        self.workspace
                            .certificates
                            .entities
                            .get(&certificate_id)
                            .ok_or(ApicizeAppError::InvalidCertificate(certificate_id))?
                            .clone(),
                    ),
                };

                Ok(Some(PersistableData::Text(serde_json::to_string(&data)?)))
            }
            ClipboardPayloadRequest::Proxy { proxy_id } => {
                let data = ClipboardData::Proxy {
                    proxy: Box::new(
                        self.workspace
                            .proxies
                            .entities
                            .get(&proxy_id)
                            .ok_or(ApicizeAppError::InvalidProxy(proxy_id))?
                            .clone(),
                    ),
                };

                Ok(Some(PersistableData::Text(serde_json::to_string(&data)?)))
            }
            ClipboardPayloadRequest::RequestBody { request_id } => {
                if let Some(body) = &get_request(&request_id)?.body {
                    match body {
                        RequestBody::Text { data } => {
                            Ok(Some(PersistableData::Text(data.to_string())))
                        }
                        RequestBody::JSON { data } => {
                            Ok(Some(PersistableData::Text(data.to_string())))
                        }
                        RequestBody::XML { data } => {
                            Ok(Some(PersistableData::Text(data.to_string())))
                        }
                        RequestBody::GraphQL { data } => {
                            Ok(Some(PersistableData::Text(data.to_json().to_string())))
                        }
                        RequestBody::Form { data } => Ok(Some(PersistableData::Text(
                            serde_urlencoded::to_string(
                                data.iter()
                                    .map(|d| (d.name.to_string(), d.value.to_string()))
                                    .collect::<(String, String)>(),
                            )
                            .map_err(|err| ApicizeAppError::ClipboardError(err.to_string()))?
                            .to_owned(),
                        ))),
                        RequestBody::MultipartForm { data } => {
                            Ok(Some(PersistableData::Text(serde_json::to_string(data)?)))
                        }
                        RequestBody::Raw { data } => {
                            Ok(Some(PersistableData::Binary(data.clone())))
                        }
                    }
                } else {
                    Ok(None)
                }
            }
            ClipboardPayloadRequest::RequestTest { request_id } => {
                let request = get_request(&request_id)?;
                if let Some(test) = &request.test
                    && !test.is_empty()
                {
                    Ok(Some(PersistableData::Text(test.to_string())))
                } else {
                    Ok(None)
                }
            }
            ClipboardPayloadRequest::RequestSetup { request_id } => {
                let request = get_request(&request_id)?;
                if let Some(setup) = &request.setup
                    && !setup.is_empty()
                {
                    Ok(Some(PersistableData::Text(setup.to_string())))
                } else {
                    Ok(None)
                }
            }
            ClipboardPayloadRequest::GroupSetup { group_id } => {
                let group = get_group(&group_id)?;
                if let Some(setup) = &group.setup
                    && !setup.is_empty()
                {
                    Ok(Some(PersistableData::Text(setup.to_string())))
                } else {
                    Ok(None)
                }
            }
            ClipboardPayloadRequest::ResponseSummaryJson { exec_ctr } => {
                match Workspace::generate_report(
                    &exec_ctr,
                    &get_execution_summaries(&exec_ctr),
                    ExecutionReportFormat::JSON,
                ) {
                    Ok(data) => Ok(Some(PersistableData::Text(data))),
                    Err(err) => Err(ApicizeAppError::ApicizeError(err)),
                }
            }
            ClipboardPayloadRequest::ResponseSummaryCsv { exec_ctr } => {
                match Workspace::generate_report(
                    &exec_ctr,
                    &get_execution_summaries(&exec_ctr),
                    ExecutionReportFormat::CSV,
                ) {
                    Ok(data) => Ok(Some(PersistableData::Text(data))),
                    Err(err) => Err(ApicizeAppError::ApicizeError(err)),
                }
            }
            ClipboardPayloadRequest::ResponseBodyRaw { exec_ctr } => {
                let detail = get_request_execution_detail(&exec_ctr)?;
                body_to_raw(
                    detail
                        .test_context
                        .response
                        .as_ref()
                        .and_then(|r| r.body.as_ref()),
                )
            }
            ClipboardPayloadRequest::ResponseBodyPreview { exec_ctr } => {
                let detail = get_request_execution_detail(&exec_ctr)?;
                body_to_preview(
                    detail
                        .test_context
                        .response
                        .as_ref()
                        .and_then(|r| r.body.as_ref()),
                    indent,
                )
            }
            ClipboardPayloadRequest::ResultRequestBodyRaw { exec_ctr } => {
                let detail = get_request_execution_detail(&exec_ctr)?;
                body_to_raw(
                    detail
                        .test_context
                        .request
                        .as_ref()
                        .and_then(|r| r.body.as_ref()),
                )
            }
            ClipboardPayloadRequest::ResultRequestBodyPreview { exec_ctr } => {
                let detail = get_request_execution_detail(&exec_ctr)?;
                body_to_preview(
                    detail
                        .test_context
                        .request
                        .as_ref()
                        .and_then(|r| r.body.as_ref()),
                    indent,
                )
            }
            ClipboardPayloadRequest::ResponseDetail { exec_ctr } => {
                let detail: ExecutionResultDetail =
                    self.execution_results.get_detail(&exec_ctr)?.clone();
                Ok(Some(PersistableData::Text(serde_json::to_string_pretty(
                    &detail,
                )?)))
            }
        }
    }

    pub fn get_execution_mut(&mut self, request_or_group_id: &str) -> &mut RequestExecution {
        // Use entry API to get or insert and return mutable reference
        self.executions
            .entry(request_or_group_id.to_string())
            .or_insert_with(|| RequestExecution {
                menu: vec![],
                execution_state: ExecutionState::empty(),
                active_summaries: IndexMap::default(),
            })
    }

    fn perform_delete_executions(
        &mut self,
        request_or_group_id: &str,
        include_children: bool,
        deleted_ids: &mut Vec<String>,
    ) {
        if include_children
            && let Some(child_ids) = &self
                .workspace
                .requests
                .child_ids
                .get(request_or_group_id)
                .map(|ids| ids.iter().map(|id| id.to_string()).collect::<Vec<String>>())
        {
            for child_id in child_ids {
                self.delete_executions(child_id, include_children);
            }
        }

        if self.executions.contains_key(request_or_group_id) {
            self.executions.remove(request_or_group_id);
            deleted_ids.push(request_or_group_id.to_string());
        }
        deleted_ids.extend(
            self.execution_results
                .delete_indexed_request_results(request_or_group_id),
        );
    }

    /// Clear executions of request/group (including children), return IDs of executions cleared
    pub fn delete_executions(
        &mut self,
        request_or_group_id: &str,
        include_children: bool,
    ) -> Vec<String> {
        let mut deleted_ids = Vec::<String>::new();

        self.perform_delete_executions(request_or_group_id, include_children, &mut deleted_ids);
        deleted_ids
    }

    fn get_navigation_int<'a>(
        request_or_group_id: &str,
        entries: &'a Vec<NavigationRequestEntry>,
    ) -> Option<&'a NavigationRequestEntry> {
        for entry in entries {
            if entry.id == request_or_group_id {
                return Some(entry);
            }
            if let Some(children) = &entry.children {
                return WorkspaceInfo::get_navigation_int(request_or_group_id, children);
            }
        }
        None
    }

    pub fn get_navigation<'a>(
        &'a self,
        request_or_group_id: &str,
    ) -> Option<&'a NavigationRequestEntry> {
        WorkspaceInfo::get_navigation_int(request_or_group_id, &self.navigation.requests)
    }

    fn get_navigation_int_mut<'a>(
        request_or_group_id: &str,
        entries: &'a mut Vec<NavigationRequestEntry>,
    ) -> Option<&'a mut NavigationRequestEntry> {
        for entry in entries {
            if entry.id == request_or_group_id {
                return Some(entry);
            }
            if let Some(children) = &mut entry.children {
                let result = WorkspaceInfo::get_navigation_int_mut(request_or_group_id, children);
                if result.is_some() {
                    return result;
                }
            }
        }
        None
    }

    pub fn get_navigation_mut<'a>(
        &'a mut self,
        request_or_group_id: &str,
    ) -> Option<&'a mut NavigationRequestEntry> {
        WorkspaceInfo::get_navigation_int_mut(request_or_group_id, &mut self.navigation.requests)
    }

    fn gather_execution_states(
        exec_ctr: usize,
        parent_state: Option<ExecutionState>,
        summaries: &Vec<&ExecutionResultSummary>,
        states: &mut HashMap<usize, ExecutionState>,
    ) {
        if let Some(summary) = summaries.iter().find(|s| s.exec_ctr == exec_ctr) {
            let mut new_execution_state = match &summary.success {
                ExecutionResultSuccess::Success => ExecutionState::SUCCESS,
                ExecutionResultSuccess::Failure => ExecutionState::FAILURE,
                ExecutionResultSuccess::Error => ExecutionState::ERROR,
            };

            if let Some(state) = parent_state {
                new_execution_state |= state;
            }

            if let Some(state) = states.get(&exec_ctr) {
                new_execution_state |= state.to_owned();
            }

            states.insert(exec_ctr.to_owned(), new_execution_state);

            if let Some(parent_ctr) = &summary.parent_exec_ctr {
                WorkspaceInfo::gather_execution_states(
                    parent_ctr.to_owned(),
                    Some(new_execution_state),
                    summaries,
                    states,
                );
            }
        }
    }

    /// Build a request's menu items based upon the result
    pub fn build_result_menu_items(
        &self,
        request_or_group_id: &str,
    ) -> Result<Vec<ExecutionMenuItem>, ApicizeAppError> {
        // let request = self
        //     .workspace
        //     .requests
        //     .get(request_or_group_id)
        //     .ok_or_else(|| ApicizeAppError::InvalidRequest(request_or_group_id.to_string()))?;

        // let name = result.get_title();
        let result_summaries = self
            .execution_results
            .get_summaries(request_or_group_id, true);

        let mut results = Vec::<ExecutionMenuItem>::default();
        let mut prev_exec_ctr: Option<usize> = None;
        for (executing_request_or_group_id, summaries) in result_summaries {
            let mut executing_offset: usize = 0;
            if let Some(first) = summaries.first() {
                let level_offset = if executing_request_or_group_id == request_or_group_id {
                    0
                } else {
                    first.level
                };

                let mut execution_states =
                    HashMap::<usize, ExecutionState>::with_capacity(summaries.len());

                for exec_ctr in summaries.iter().map(|s| s.exec_ctr) {
                    WorkspaceInfo::gather_execution_states(
                        exec_ctr,
                        None,
                        &summaries,
                        &mut execution_states,
                    );
                }

                let all_exec_ctrs = summaries
                    .iter()
                    .map(|s| s.exec_ctr)
                    .collect::<HashSet<usize>>();
                for summary in &summaries {
                    let (parent_exec_ctr, suffix) = if let Some(pec) = &summary.parent_exec_ctr {
                        if all_exec_ctrs.contains(pec) {
                            (Some(*pec), None)
                        } else if let Ok((parent, _)) = self.execution_results.get_result(pec) {
                            let mut suffixes = Vec::<String>::with_capacity(2);
                            if let Some(run_number) = parent.run_number
                                && let Some(run_count) = parent.run_count
                            {
                                suffixes.push(format!("Run {run_number} of {run_count}"));
                            }
                            if let Some(row_number) = parent.row_number
                                && let Some(row_count) = parent.row_count
                            {
                                suffixes.push(format!("Row {row_number} of {row_count}"));
                            }

                            (
                                None,
                                if suffixes.is_empty() {
                                    None
                                } else {
                                    Some(suffixes.join(", "))
                                },
                            )
                        } else {
                            (None, None)
                        }
                    } else {
                        (None, None)
                    };

                    results.push(ExecutionMenuItem {
                        name: if let Some(suffix) = suffix {
                            format!("{} ({})", summary.name, suffix)
                        } else {
                            summary.name.clone()
                        },
                        level: summary.level - level_offset,
                        executing_name: if executing_request_or_group_id == request_or_group_id {
                            None
                        } else {
                            self.workspace
                                .requests
                                .get(&executing_request_or_group_id)
                                .map(|r| r.get_title())
                        },
                        execution_state: execution_states
                            .get(&summary.exec_ctr)
                            .unwrap_or(&ExecutionState::ERROR)
                            .to_owned(),
                        executing_request_or_group_id: executing_request_or_group_id.clone(),
                        executing_offset,
                        exec_ctr: summary.exec_ctr,
                        next_exec_ctr: None,
                        prev_exec_ctr,
                        parent_exec_ctr,
                    });

                    executing_offset += 1;
                    prev_exec_ctr = Some(summary.exec_ctr);
                }
            }
        }

        if results.len() > 1 {
            for i in 0..results.len() {
                if let Some(next_exec_ctr) = results.get(i + 1).map(|r| r.exec_ctr) {
                    let here = results.get_mut(i).unwrap();
                    here.next_exec_ctr = Some(next_exec_ctr);
                }
            }
        }
        Ok(results)
    }
}

#[derive(Serialize_repr, Deserialize_repr, Copy, Clone, PartialEq, Debug)]
#[repr(u8)]
pub enum EntityType {
    RequestEntry = 1,
    Request = 2,
    Group = 3,
    Scenario = 6,
    Authorization = 7,
    Certificate = 8,
    Proxy = 9,
    DataSet = 10,
    Defaults = 11,
}

impl EntityType {
    fn as_str(&self) -> &'static str {
        match self {
            EntityType::RequestEntry => "RequestEntry",
            EntityType::Request => "Request",
            EntityType::Group => "Group",
            EntityType::Scenario => "Scenario",
            EntityType::Authorization => "Authorization",
            EntityType::Certificate => "Certificate",
            EntityType::Proxy => "Proxy",
            EntityType::DataSet => "Data",
            EntityType::Defaults => "Defaults",
        }
    }
}

impl Display for EntityType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[derive(Serialize, Deserialize, PartialEq, Clone)]
#[serde(tag = "entityTypeName")]
pub enum Entity {
    RequestEntry(RequestEntryInfo),
    Request(Request),
    Group(RequestGroup),
    Scenario(Scenario),
    Authorization(Authorization),
    Certificate(Certificate),
    Proxy(Proxy),
    DataSet(DataSet),
    Defaults(WorkbookDefaultParameters),
}

#[derive(Serialize, Deserialize, PartialEq, Clone)]
pub struct WorkspaceParameters {
    pub scenarios: Vec<Selection>,
    pub authorizations: Vec<Selection>,
    pub certificates: Vec<Selection>,
    pub proxies: Vec<Selection>,
    pub data: Vec<Selection>,
}

pub struct OpenWorkspaceResult {
    pub workspace_id: String,
    pub directory: String,
    pub display_name: String,
    pub error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "payloadType")]
pub enum ClipboardPayloadRequest {
    #[serde(rename_all = "camelCase")]
    Request { request_id: String },
    #[serde(rename_all = "camelCase")]
    Scenario { scenario_id: String },
    #[serde(rename_all = "camelCase")]
    Authorization { authorization_id: String },
    #[serde(rename_all = "camelCase")]
    Certificate { certificate_id: String },
    #[serde(rename_all = "camelCase")]
    Proxy { proxy_id: String },
    #[serde(rename_all = "camelCase")]
    RequestBody { request_id: String },
    #[serde(rename_all = "camelCase")]
    RequestTest { request_id: String },
    #[serde(rename_all = "camelCase")]
    RequestSetup { request_id: String },
    #[serde(rename_all = "camelCase")]
    GroupSetup { group_id: String },
    #[serde(rename_all = "camelCase")]
    ResponseSummaryJson { exec_ctr: usize },
    #[serde(rename_all = "camelCase")]
    ResponseSummaryCsv { exec_ctr: usize },
    #[serde(rename_all = "camelCase")]
    ResponseBodyRaw { exec_ctr: usize },
    #[serde(rename_all = "camelCase")]
    ResponseBodyPreview { exec_ctr: usize },
    #[serde(rename_all = "camelCase")]
    ResultRequestBodyRaw { exec_ctr: usize },
    #[serde(rename_all = "camelCase")]
    ResultRequestBodyPreview { exec_ctr: usize },
    #[serde(rename_all = "camelCase")]
    ResponseDetail { exec_ctr: usize },
}

/// Describe data to read and write from clipboard or file
pub enum PersistableData {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionMenuItem {
    pub name: String,
    pub level: usize,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub executing_name: Option<String>,
    pub execution_state: ExecutionState,

    pub executing_request_or_group_id: String,
    pub executing_offset: usize,
    pub exec_ctr: usize,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_exec_ctr: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prev_exec_ctr: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_exec_ctr: Option<usize>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestExecution {
    pub menu: Vec<ExecutionMenuItem>,
    pub execution_state: ExecutionState,
    pub active_summaries: IndexMap<usize, ExecutionResultSummary>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "eventType")]
/// Structure to report execution results to application
pub enum ExecutionEvent {
    #[serde(rename_all = "camelCase")]
    Start { execution_state: ExecutionState },
    #[serde(rename_all = "camelCase")]
    Cancel { execution_state: ExecutionState },
    #[serde(rename_all = "camelCase")]
    Complete(RequestExecution),
    #[serde(rename_all = "camelCase")]
    Reset(RequestExecution),
    #[serde(rename_all = "camelCase")]
    TestStarted { execution_state: ExecutionState },
    #[serde(rename_all = "camelCase")]
    TestEnded { execution_state: ExecutionState },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// Structure of information required to launch an Apicize workspace
pub struct WorkspaceInitialization {
    /// Workspace session
    pub session: Session,
    /// Navigation
    pub navigation: Navigation,
    /// State information for saving the workbook
    pub save_state: SessionSaveState,
    /// Indicates the Vault file's password protection status
    pub private_lock_status: ParameterLockStatus,
    /// Indicates the Vault file's password protection status
    pub vault_lock_status: ParameterLockStatus,
    /// Indicates that an environment variable to set Private store passwords exists
    pub private_env_var_set: bool,
    /// Indicates that an environment variable to set the Vault password exists
    pub vault_env_var_set: bool,
    /// Execution information cached client-side
    pub executions: FxHashMap<String, ExecutionEvent>,
    /// Workbook default parameters
    pub defaults: WorkbookDefaultParameters,
    /// Application settings
    pub settings: ApicizeSettings,
    /// Message to display to user if something wrong happened during startup   
    pub error: Option<String>,
    /// Type of data currently available in the clipboard
    pub clipboard_data_type: ClipboardDataType,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(into = "u8", try_from = "u8")]
#[repr(u8)]
pub enum WorkspaceMode {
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

impl From<WorkspaceMode> for u8 {
    fn from(mode: WorkspaceMode) -> u8 {
        mode as u8
    }
}

impl TryFrom<u8> for WorkspaceMode {
    type Error = String;

    fn try_from(val: u8) -> Result<Self, Self::Error> {
        match val {
            0 => Ok(WorkspaceMode::Normal),
            1 => Ok(WorkspaceMode::Help),
            2 => Ok(WorkspaceMode::Settings),
            // 3 => Ok(WorkspaceMode::Defaults),
            // Warnings,
            4 => Ok(WorkspaceMode::Console),
            5 => Ok(WorkspaceMode::RequestList),
            6 => Ok(WorkspaceMode::ScenarioList),
            7 => Ok(WorkspaceMode::AuthorizationList),
            8 => Ok(WorkspaceMode::CertificateList),
            9 => Ok(WorkspaceMode::ProxyList),
            10 => Ok(WorkspaceMode::DataSetList),
            _ => Err(format!("Invalid WorkspaceMode value: {}", val)),
        }
    }
}

/// Working status of data set
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DataSetContent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csv_columns: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csv_rows: Option<Vec<HashMap<String, String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
    pub dirty: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDataSetFileResponse {
    pub relative_file_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_set_content: Option<DataSetContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_errors: Option<HashMap<String, String>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum EncryptionFile {
    Private,
    Vault,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "lock")]
pub enum PasswordLockType {
    Password { password: String },
    EnvVar,
    None,
}

pub type ExecutionCounters = Arc<Mutex<HashMap<String, usize>>>;

#[derive(PartialEq)]
pub enum ExecutionCounterResult {
    None,
    EmitStart,
    EmitEnd,
}

/// Increment the execution counters, returns whether to emit
/// a start or end event
pub fn increment_counters(
    counters: &ExecutionCounters,
    request_or_group_id: &str,
    count: i32,
) -> ExecutionCounterResult {
    let is_positive = count >= 0;
    let count: usize = count.abs().try_into().unwrap();
    let mut counters = counters.lock().unwrap();
    let mut result: ExecutionCounterResult = ExecutionCounterResult::None;
    if let Some(c) = counters.get_mut(request_or_group_id) {
        if is_positive {
            if *c == 0 && count > 0 {
                result = ExecutionCounterResult::EmitStart;
            }
            *c = c.saturating_add(count);
        } else {
            *c = c.saturating_sub(count);
            if *c == 0 {
                result = ExecutionCounterResult::EmitEnd;
            }
        }
    } else {
        if count > 0 {
            result = ExecutionCounterResult::EmitStart;
        }
        counters.insert(
            request_or_group_id.to_string(),
            if is_positive { count } else { 0 },
        );
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_with(url: &str, params: Option<Vec<(&str, &str)>>) -> Request {
        Request {
            url: url.to_string(),
            query_string_params: params.map(|p| {
                p.into_iter()
                    .map(|(name, value)| NameValuePair {
                        name: name.to_string(),
                        value: value.to_string(),
                        disabled: None,
                    })
                    .collect()
            }),
            ..Default::default()
        }
    }

    fn param_tuples(request: &Request) -> Option<Vec<(String, String)>> {
        request.query_string_params.as_ref().map(|p| {
            p.iter()
                .map(|nv| (nv.name.clone(), nv.value.clone()))
                .collect()
        })
    }

    #[test]
    fn url_without_query_is_unchanged() {
        let mut request = request_with("https://example.com/api", None);
        assert!(!move_request_url_query_params(&mut request));
        assert_eq!(request.url, "https://example.com/api");
        assert!(request.query_string_params.is_none());
    }

    #[test]
    fn query_params_are_moved_and_decoded() {
        let mut request = request_with("https://example.com/api?a=1&b=hello%20world&c", None);
        move_request_url_query_params(&mut request);
        assert_eq!(request.url, "https://example.com/api");
        assert_eq!(
            param_tuples(&request),
            Some(vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "hello world".to_string()),
                ("c".to_string(), "".to_string()),
            ])
        );
    }

    #[test]
    fn url_params_are_appended_to_existing_params() {
        let mut request = request_with("http://foo.com?a=2&b=3&b=4", Some(vec![("a", "1")]));
        move_request_url_query_params(&mut request);
        assert_eq!(request.url, "http://foo.com");
        assert_eq!(
            param_tuples(&request),
            Some(vec![
                ("a".to_string(), "1".to_string()),
                ("a".to_string(), "2".to_string()),
                ("b".to_string(), "3".to_string()),
                ("b".to_string(), "4".to_string()),
            ])
        );
    }

    #[test]
    fn fragment_is_retained() {
        let mut request = request_with("https://example.com/api?a=1#section", None);
        move_request_url_query_params(&mut request);
        assert_eq!(request.url, "https://example.com/api#section");
        assert_eq!(
            param_tuples(&request),
            Some(vec![("a".to_string(), "1".to_string())])
        );
    }

    #[test]
    fn empty_query_is_removed() {
        let mut request = request_with("https://example.com/api?", None);
        move_request_url_query_params(&mut request);
        assert_eq!(request.url, "https://example.com/api");
        assert!(request.query_string_params.is_none());
    }

    #[test]
    fn handlebars_are_preserved() {
        let mut request = request_with("{{baseUrl}}/api?id={{id}}", None);
        move_request_url_query_params(&mut request);
        assert_eq!(request.url, "{{baseUrl}}/api");
        assert_eq!(
            param_tuples(&request),
            Some(vec![("id".to_string(), "{{id}}".to_string())])
        );
    }
}
