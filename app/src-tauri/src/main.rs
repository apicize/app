// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod clipboard;
pub mod codegeneration;
pub mod dragdrop;
pub mod error;
pub mod import;
pub mod jwt;
pub mod navigation;
pub mod openapi;
pub mod pkce;
pub mod postman;
pub mod sessions;
pub mod settings;
pub mod trace;
pub mod updates;
pub mod workspaces;
use apicize_lib::{
    ApicizeError, ApicizeRunner, Authorization, CachedTokenInfo, Certificate, DataSet,
    DataSourceType, ExecutionProgress, ExecutionResultDetail, ExecutionState, Identifiable,
    IndexedEntities, OAuth2ClientCredentialParameters, OpenWorkbookOptions, PERSIST_PRIVATE,
    PERSIST_VAULT, ParameterLockStatus, ParameterStore, Parameters, PkceTokenResult, Proxy,
    RequestBody, RequestEntry, SaveWorkspaceParameters, Scenario, TestRunnerContext,
    TestRunnerContextInit, TokenResult, Validated, Workspace, authorization::AuthorizationPlain,
    build_absolute_file_name, clear_all_oauth2_tokens_from_cache, clear_oauth2_token_from_cache,
    editing::indexed_entities::IndexedEntityPosition, get_existing_absolute_file_name,
    get_oauth2_client_credentials, get_relative_file_name, retrieve_oauth2_token_from_cache,
    store_oauth2_token_in_cache,
};

use clipboard::{ClipboardData, ClipboardDataType, ClipboardState};
use codegeneration::{CodeGenLanguage, generate_code};
use dirs::home_dir;
use dragdrop::DroppedFile;
use error::ApicizeAppError;
use navigation::{Navigation, UpdateResponse, UpdatedNavigationEntry};
use pathdiff::diff_paths;
use pkce::{OAuth2PkceInfo, OAuth2PkceRequest, OAuth2PkceService};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use sessions::{ExecutionResultViewState, Session, SessionSaveState, Sessions};
use settings::{ApicizeSettings, ColorScheme, WindowGeometry};
use std::{
    collections::HashMap,
    env,
    fs::{self, create_dir_all, exists, remove_dir_all},
    io::{self, BufWriter},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock as StdRwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::async_runtime::RwLock;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, State, WebviewWindowBuilder, Wry};
use tokio_util::sync::CancellationToken;
use trace::{ReqwestEvent, ReqwestLogger};
use workspaces::{
    BodyMimeInfo, ClipboardPayloadRequest, Entity, EntityType, ExecutionEvent,
    OpenDataSetFileResponse, OpenWorkspaceResult, PersistableData, RequestBodyInfo,
    RequestEntryInfo, RequestExecution, WorkspaceInfo, WorkspaceInitialization, WorkspaceMode,
    WorkspaceParameters, WorkspaceSaveStatus, Workspaces,
};

use crate::{
    sessions::SessionEntity,
    updates::{
        AuthorizationUpdate, CertificateUpdate, DataSetUpdate, DefaultsUpdate, EntityUpdate,
        ProxyUpdate, RequestGroupUpdate, RequestUpdate, ScenarioUpdate,
    },
    workspaces::{DataSetContent, ExecutionCounterResult, PasswordLockType, increment_counters},
};

struct AuthState {
    pkce: Mutex<OAuth2PkceService>,
}

struct SettingsState {
    settings: RwLock<ApicizeSettings>,
}

struct WorkspacesState {
    pub workspaces: Arc<RwLock<Workspaces>>,
}

struct SessionsState {
    pub sessions: Arc<RwLock<Sessions>>,
}

static REQWEST_LOGGER: OnceLock<ReqwestLogger> = OnceLock::new();

/// Tracks the number of in-flight save operations so the shutdown handler
/// can wait for them to complete before allowing the process to exit.
static IN_FLIGHT_SAVES: AtomicUsize = AtomicUsize::new(0);

fn copy_files(source: &Path, destination: &Path) -> io::Result<()> {
    let exists = fs::exists(destination)?;
    if !exists {
        fs::create_dir_all(destination)?;
    }

    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let dest = destination.join(entry.file_name());
        if path.is_dir() {
            copy_files(path.as_path(), &dest)?;
        } else {
            fs::copy(path.as_path(), &dest)?;
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() {
    tauri::Builder::default()
        .setup(|app| {
            // When first loading, we either:
            // 1. Load the named workbook if passed in as an argument
            // 2. Load the last workbook file name if stored in settings
            // 3. Open a new workbook

            let mut load_workbook: Option<String> = None;

            let args: Vec<String> = env::args().collect();
            if args.len() > 1
                && let Some(file_argument) = args.get(1)
                && let Ok(true) = fs::exists(file_argument)
            {
                load_workbook = Some(file_argument.to_string());
            }

            let mut settings = if let Ok(loaded_settings) = ApicizeSettings::open() {
                if load_workbook.is_none() {
                    load_workbook = loaded_settings.data.last_workbook_file_name.clone()
                }

                loaded_settings.data
            } else {
                // If unable to load settings, try and put into place some sensible defaults
                generate_settings_defaults(app.handle().clone())?
            };

            // Copy demo files from resources if we do not have settings saved
            let is_new_install = settings.last_workbook_file_name.is_none();

            if is_new_install {
                // If we have not loaded a workbook before, copy the demo
                if let Some(workbook_directory) = &settings.workbook_directory
                    && let Ok(resources) = &app.path().resource_dir()
                {
                    let src_demo_directory = resources.join("help").join("demo");
                    let dest_demo_directory = Path::new(workbook_directory);

                    if let Err(err) = copy_files(&src_demo_directory, dest_demo_directory) {
                        eprintln!(
                            "Unable to copy demo files from {} to {}: {}",
                            src_demo_directory.to_string_lossy(),
                            dest_demo_directory.to_string_lossy(),
                            err
                        );
                    }

                    load_workbook = Some(
                        dest_demo_directory
                            .join("demo.apicize")
                            .as_os_str()
                            .to_string_lossy()
                            .to_string(),
                    );
                }
            }

            // Set up the workspace store with the initially loaded workspace
            let mut workspaces = Workspaces::default();
            let mut sessions = Sessions::default();

            // Initialize log hook to monitor Reqwest activity
            let reqwest_logger = REQWEST_LOGGER.get_or_init(|| {
                let handle = tokio::runtime::Handle::current();
                let _ = handle.enter();
                ReqwestLogger::new(app.handle().clone())
            });

            if let Err(e) = log::set_logger(reqwest_logger) {
                eprintln!("Unable to register ReqwestLogger as global logger: {e}");
            }

            log::set_max_level(log::LevelFilter::Trace);

            create_workspace(
                app.handle().clone(),
                &mut sessions,
                &mut workspaces,
                &mut settings,
                ClipboardDataType::None,
                load_workbook.map(OpenExisting::FileName),
                true,
                None,
                true,
            )
            .unwrap();

            // Set up sessions
            app.manage(SessionsState {
                sessions: Arc::new(RwLock::new(sessions)),
            });

            // Set up PKCE service
            let auth_state = AuthState {
                pkce: Mutex::new(OAuth2PkceService::new(app.handle().clone())),
            };

            if settings.pkce_listener_port > 0 {
                auth_state
                    .pkce
                    .lock()
                    .unwrap()
                    .activate_listener(settings.pkce_listener_port);
            }

            app.manage(auth_state);

            // Set up settings
            app.manage(SettingsState {
                settings: RwLock::new(settings),
            });

            // Set up workspaces
            app.manage(WorkspacesState {
                workspaces: Arc::new(RwLock::new(workspaces)),
            });

            app.manage(ClipboardState::new(app.handle().clone()));

            Ok(())
        })
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            tokio::task::block_in_place(|| {
                tauri::async_runtime::block_on(new_workspace(
                    app.clone(),
                    app.state::<SessionsState>(),
                    app.state::<WorkspacesState>(),
                    app.state::<SettingsState>(),
                    app.state::<ClipboardState>(),
                    None,
                    true,
                ))
            })
            .unwrap();
        }))
        // .plugin(tauri_plugin_window_state::Builder::default()
        //     .build())
        .invoke_handler(tauri::generate_handler![
            generate_settings_defaults,
            new_workspace,
            clone_workspace,
            open_workspace,
            save_workspace,
            close_workspace,
            set_parameters_password,
            decrypt_parameters,
            show_session,
            get_workspace_save_status,
            open_settings,
            save_settings,
            start_execution,
            cancel_execution,
            get_execution,
            clear_execution,
            get_execution_result,
            generate_request_code,
            get_execution_result_view_state,
            update_execution_result_view_state,
            store_token,
            clear_all_cached_authorizations,
            clear_cached_authorization,
            // get_environment_variables,
            is_release_mode,
            set_debug_window_size,
            get_request_body,
            update_request_body,
            update_request_body_from_clipboard,
            set_pkce_port,
            generate_authorization_info,
            // launch_pkce_window,
            retrieve_oauth2_client_token,
            open_log_window,
            show_log_window,
            get_cached_token_info,
            verify_token_signature,
            retrieve_oauth2_pkce_token,
            refresh_token,
            get,
            update_active_entity,
            update_expanded_items,
            update_mode,
            update_help_topic,
            get_title,
            get_dirty,
            get_request_active_authorization,
            get_data_set_content,
            list_parameters,
            add,
            update,
            delete,
            move_entity,
            list_logs,
            clear_logs,
            get_entity_type,
            find_descendant_groups,
            get_storage_information,
            open_data_set_file,
            open_data_set_file_from,
            save_data_set_file,
            copy_to_clipboard,
            copy_text_to_clipboard,
            save_payload_to_file,
            clipboard_get_file_data,
            clipboard_write_text,
            clipboard_read_text,
            clipboard_write_image,
            clipboard_read_image,
            clipboard_paste_data,
            import_document,
        ])
        .build(tauri::generate_context!())
        .expect("error building Apicize")
        .run(|app: &AppHandle, event| {
            match event {
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::CloseRequested { .. },
                    ..
                } if label == LOG_WINDOW_LABEL => {
                    save_log_window_geometry(app);
                }
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Destroyed,
                    ..
                } => {
                    if label != LOG_WINDOW_LABEL {
                        close_log_window_if_last(app, &label);
                    }
                    // Backstop for when the frontend's close_workspace call never reaches us
                    // (e.g. webview crashed or was torn down first); if the session was already
                    // released, there is nothing to do
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let sessions = app.state::<SessionsState>().sessions.clone();
                        let workspaces = app.state::<WorkspacesState>().workspaces.clone();
                        if sessions.read().await.get_session(&label).is_ok() {
                            let _ = release_session(&app, &sessions, &workspaces, &label).await;
                        }
                    });
                }
                tauri::RunEvent::ExitRequested { api, .. }
                    if IN_FLIGHT_SAVES.load(Ordering::SeqCst) > 0 =>
                {
                    // If saves are still in flight, defer exit
                    api.prevent_exit();
                }
                tauri::RunEvent::Exit => {
                    // Wait for any remaining in-flight saves before tearing down
                    let start = std::time::Instant::now();
                    let timeout = std::time::Duration::from_secs(5);
                    while IN_FLIGHT_SAVES.load(Ordering::SeqCst) > 0 && start.elapsed() < timeout {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }

                    let tokens = cancellation_tokens().read().unwrap();
                    for (_, token) in tokens.values().flatten() {
                        token.cancel();
                    }
                }
                _ => {}
            }
        });
}

fn format_window_title(display_name: &str, dirty: bool) -> String {
    let name_part = if display_name.is_empty() {
        "(New)"
    } else {
        display_name
    };
    let mut title = String::with_capacity(name_part.len() + 12); // Pre-allocate: " - Apicize *"

    title.push_str(name_part);
    title.push_str(" - Apicize");
    if dirty {
        title.push(' ');
        title.push('*');
    }

    title
}

#[tauri::command]
fn generate_settings_defaults(app: AppHandle) -> Result<ApicizeSettings, ApicizeAppError> {
    let workbook_directory = String::from(
        app.path()
            .document_dir()
            .unwrap()
            .join("apicize")
            .to_string_lossy(),
    );

    fs::create_dir_all(&workbook_directory)?;

    Ok(ApicizeSettings {
        workbook_directory: Some(workbook_directory),
        font_size: 12,
        navigation_font_size: 12,
        color_scheme: ColorScheme::Dark,
        editor_panels: String::from(""),
        last_workbook_file_name: None,
        recent_workbook_file_names: None,
        pkce_listener_port: 8080,
        always_hide_nav_tree: false,
        show_diagnostic_info: false,
        report_format: apicize_lib::ExecutionReportFormat::JSON,
        editor_indent_size: 3,
        editor_check_js_syntax: true,
        logs_in_window: false,
        log_window_geometry: None,
        editor_detect_existing_indent: true,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_workspace(
    app: AppHandle,
    sessions: &mut Sessions,
    workspaces: &mut Workspaces,
    settings: &mut ApicizeSettings,
    clipboard_data_type: ClipboardDataType,
    open_existing: Option<OpenExisting>,
    create_new_if_error: bool,
    current_session_id: Option<String>,
    open_in_new_session: bool,
) -> Result<String, ApicizeAppError> {
    let mut save_recent_file_name: Option<String> = None;
    let private_env_var_set = workspaces.private_env_var_set;
    let vault_env_var_set = workspaces.vault_env_var_set;

    // Find the existing workspace for the specified session or file, if there is one
    let mut existing_workspace_id = match &open_existing {
        Some(OpenExisting::FileName(file_name)) => {
            workspaces.workspaces.iter().find_map(|(id, info)| {
                if !info.file_name.is_empty() && file_name.eq(&info.file_name) {
                    Some(id.clone())
                } else {
                    None
                }
            })
        }
        Some(OpenExisting::SessionId(session_id)) => sessions
            .get_session(session_id)
            .ok()
            .map(|session| session.workspace_id.clone()),
        None => None,
    };

    // Workspace the current session is leaving, if it is being reassigned
    let previous_workspace_id = match &current_session_id {
        Some(id) if !open_in_new_session => sessions
            .get_session(id)
            .ok()
            .map(|session| session.workspace_id.clone()),
        _ => None,
    };

    // If this is an open workspace, and we are on the last session, then close the workspace
    // to clear any changes made *without* saving
    let session_to_clear = if let Some(current_session_id) = &current_session_id
        && !open_in_new_session
        && let Some(id) = &existing_workspace_id
    {
        let existing_sessions = sessions.get_workspace_session_ids(id);
        if existing_sessions.len() == 1 && current_session_id == existing_sessions.first().unwrap()
        {
            Some(id.clone())
        } else {
            None
        }
    } else {
        None
    };

    if let Some(id) = session_to_clear {
        workspaces.remove_workspace(&id);
        existing_workspace_id = None;
    }

    let workspace_result = match &open_existing {
        Some(OpenExisting::FileName(file_name)) => {
            if let Some(existing_workspace_id) = &existing_workspace_id {
                // If there is a workspace already open for this file, switch to that
                let workspace = workspaces.workspaces.get(existing_workspace_id).unwrap();
                save_recent_file_name = Some(file_name.clone());

                Ok(OpenWorkspaceResult {
                    workspace_id: existing_workspace_id.to_string(),
                    directory: workspace.directory.to_string(),
                    display_name: workspace.display_name.to_string(),
                    error: None,
                })
            } else {
                // If there is not a workspace already open for this file, open the file,
                // create a workspace and add a session
                let path = PathBuf::from(&file_name);
                let defaults = OpenWorkbookOptions {
                    override_default_scenario: Default::default(),
                    override_default_authorization: Default::default(),
                    override_default_certificate: Default::default(),
                    override_default_proxy: Default::default(),
                    override_data_seed: Default::default(),
                    private_password: Default::default(),
                    vault_password: workspaces.vault_password.clone(),
                };
                match Workspace::open(Some(&path), path.parent().unwrap(), defaults) {
                    Ok(workspace) => {
                        save_recent_file_name = Some(file_name.clone());
                        Ok(workspaces.add_workspace(workspace, file_name, false))
                    }
                    Err(err) => {
                        if create_new_if_error {
                            let mut result = workspaces.add_workspace(Workspace::new()?, "", true);
                            result.error = Some(format!("{err}"));
                            Ok(result)
                        } else {
                            Err(err)
                        }
                    }
                }
            }
        }
        Some(OpenExisting::SessionId(session_id)) => {
            let result = match &existing_workspace_id {
                Some(id) => workspaces
                    .workspaces
                    .get(id)
                    .map(|info| OpenWorkspaceResult {
                        workspace_id: id.to_string(),
                        directory: info.directory.to_string(),
                        display_name: info.display_name.to_string(),
                        error: None,
                    }),
                None => None,
            };
            result.ok_or(ApicizeError::Error {
                description: format!("Session {session_id} does not refer to a valid workspace"),
            })
        }
        None => Ok(workspaces.add_workspace(Workspace::new()?, "", true)),
    }?;

    // Update the recently accessed workbook list in settings
    if let Some(file_name) = save_recent_file_name
        && settings.update_recent_workbook_file_name(&file_name)
    {
        settings.save()?;
        app.emit("update_settings", settings.clone()).unwrap();
    }

    let trace_title: String;
    let new_session_id: String;
    {
        let info = workspaces.get_workspace_info_mut(&workspace_result.workspace_id)?;
        trace_title = {
            let session_name = match &current_session_id {
                Some(id) => id.as_str(),
                None => "new",
            };
            let mut title =
                String::with_capacity(32 + session_name.len() + info.display_name.len());
            title.push_str("Open (session: ");
            title.push_str(session_name);
            title.push_str(", workspace: ");
            title.push_str(&info.display_name);
            title.push(')');
            title
        };

        if let Some(active_session_id) = current_session_id.as_ref()
            && !open_in_new_session
        {
            new_session_id = active_session_id.clone();

            // If we are assigning the opened workspace to an existing session, send necessary info
            let session =
                sessions.change_workspace(active_session_id, &workspace_result.workspace_id)?;

            if let Some(id) = info.workspace.requests.top_level_ids.first() {
                match info.workspace.requests.entities.get(id) {
                    Some(RequestEntry::Request(request)) => {
                        session.active_entity = Some(SessionEntity {
                            entity_id: request.id.clone(),
                            entity_type: EntityType::Request,
                        });
                        session.expanded_items = Some(vec!["hdr-r".to_string()]);
                    }
                    Some(RequestEntry::Group(group)) => {
                        session.active_entity = Some(SessionEntity {
                            entity_id: group.id.clone(),
                            entity_type: EntityType::Group,
                        });
                        session.expanded_items =
                            Some(vec!["hdr-r".to_string(), format!("{}-{}", 3, group.id)]);
                    }
                    None => {
                        session.active_entity = None;
                        session.expanded_items = None;
                    }
                }
            }
            session.request_exec_ctrs.clear();
            session.execution_result_view_state.clear();
            session.mode = WorkspaceMode::Normal;
            session.help_topic = None;

            let window = app.get_webview_window(active_session_id).unwrap();
            window
                .set_title(format_window_title(&workspace_result.display_name, info.dirty).as_str())
                .unwrap();

            let init = WorkspaceInitialization {
                session: session.clone(),
                navigation: info.navigation.clone(),
                save_state: SessionSaveState {
                    file_name: info.file_name.clone(),
                    directory: info.directory.clone(),
                    display_name: info.display_name.clone(),
                    dirty: info.dirty,
                    editor_count: sessions
                        .get_workspace_session_ids(&workspace_result.workspace_id)
                        .len(),
                },
                private_lock_status: info.workspace.private_lock_status,
                vault_lock_status: info.workspace.vault_lock_status,
                private_env_var_set,
                vault_env_var_set,
                defaults: info.workspace.defaults.clone(),
                settings: settings.clone(),
                executions: info
                    .executions
                    .iter()
                    .filter_map(|(id, exec)| match exec.execution_state {
                        ExecutionState::RUNNING => Some((
                            id.to_string(),
                            ExecutionEvent::Start {
                                execution_state: ExecutionState::RUNNING,
                            },
                        )),
                        ExecutionState::ERROR => None,
                        _ => Some((
                            id.to_string(),
                            ExecutionEvent::Complete(RequestExecution {
                                menu: exec.menu.clone(),
                                execution_state: exec.execution_state,
                                active_summaries: exec.active_summaries.clone(),
                            }),
                        )),
                    })
                    .collect::<FxHashMap<String, ExecutionEvent>>(),
                error: None,
                clipboard_data_type,
            };

            app.emit_to(active_session_id, "initialize", init).unwrap();
        } else {
            let active_entity: Option<SessionEntity>;
            let expanded_items: Option<Vec<String>>;
            let mode: WorkspaceMode;
            let help_topic: Option<String>;

            if let Some(existing_session_id) = &current_session_id
                && let Ok(existing_session) = sessions.get_session(existing_session_id)
                && existing_session.workspace_id == workspace_result.workspace_id
            {
                // Match current session's display state
                active_entity = existing_session.active_entity.clone();
                expanded_items = existing_session.expanded_items.clone();
                mode = existing_session.mode;
                help_topic = existing_session.help_topic.clone();
                // existing_session.startup_state.mode = existing_session.mode;
            } else {
                if let Some(id) = info.workspace.requests.top_level_ids.first() {
                    match info.workspace.requests.entities.get(id) {
                        Some(RequestEntry::Request(request)) => {
                            active_entity = Some(SessionEntity {
                                entity_id: request.id.clone(),
                                entity_type: EntityType::Request,
                            });
                            expanded_items = Some(vec!["hdr-r".to_string()]);
                        }
                        Some(RequestEntry::Group(group)) => {
                            active_entity = Some(SessionEntity {
                                entity_id: group.id.clone(),
                                entity_type: EntityType::Group,
                            });
                            expanded_items =
                                Some(vec!["hdr-r".to_string(), format!("{}-{}", 3, group.id)]);
                        }
                        None => {
                            active_entity = None;
                            expanded_items = None;
                        }
                    };
                } else {
                    active_entity = None;
                    expanded_items = None;
                }
                mode = WorkspaceMode::Normal;
                help_topic = None;
            }

            let session = Session {
                workspace_id: workspace_result.workspace_id.clone(),
                active_entity,
                expanded_items,
                mode,
                help_topic,
                request_exec_ctrs: HashMap::default(),
                execution_result_view_state: HashMap::default(),
            };

            let init = WorkspaceInitialization {
                session: session.clone(),
                navigation: info.navigation.clone(),
                save_state: SessionSaveState {
                    file_name: info.file_name.clone(),
                    directory: info.directory.clone(),
                    display_name: info.display_name.clone(),
                    dirty: info.dirty,
                    // Include the session about to be added for this window
                    editor_count: sessions
                        .get_workspace_session_ids(&session.workspace_id)
                        .len()
                        + 1,
                },
                private_lock_status: info.workspace.private_lock_status,
                vault_lock_status: info.workspace.vault_lock_status,
                private_env_var_set,
                vault_env_var_set,
                defaults: info.workspace.defaults.clone(),
                settings: settings.clone(),
                executions: info
                    .executions
                    .iter()
                    .filter_map(|(id, exec)| match exec.execution_state {
                        ExecutionState::RUNNING => Some((
                            id.to_string(),
                            ExecutionEvent::Start {
                                execution_state: ExecutionState::RUNNING,
                            },
                        )),
                        ExecutionState::ERROR => None,
                        _ => Some((
                            id.to_string(),
                            ExecutionEvent::Complete(RequestExecution {
                                menu: exec.menu.clone(),
                                execution_state: exec.execution_state,
                                active_summaries: exec.active_summaries.clone(),
                            }),
                        )),
                    })
                    .collect::<FxHashMap<String, ExecutionEvent>>(),
                error: None,
                clipboard_data_type,
            };

            let init_data = serde_json::to_string(&init).unwrap();
            new_session_id = sessions.add_session(session);

            let webview_url = tauri::WebviewUrl::App("index.html".into());
            let release_mode = self::is_release_mode();

            let mut builder =
                tauri::WebviewWindowBuilder::new(&app, new_session_id.clone(), webview_url.clone())
                    .visible(!release_mode)
                    .prevent_overflow_with_margin(LogicalSize::new(64, 64))
                    .title(format_window_title(&workspace_result.display_name, info.dirty).as_str())
                    .initialization_script(format!("window.__INIT_DATA__= {init_data};"))
                    .initialization_script(
                        r#"
                        // Fix Tauri paste event bug: clipboardData.types is empty but data exists
                        document.addEventListener('paste', function(e) {
                            if (e.clipboardData && e.clipboardData.types.length === 0) {
                                const text = e.clipboardData.getData('text/plain');
                                if (text) {
                                    e.preventDefault();
                                    e.stopImmediatePropagation();
                                    const newEvent = new ClipboardEvent('paste', {
                                        bubbles: true,
                                        cancelable: true,
                                        clipboardData: new DataTransfer()
                                    });
                                    newEvent.clipboardData.setData('text/plain', text);
                                    e.target.dispatchEvent(newEvent);
                                }
                            }
                        }, true);
                    "#,
                    );

            builder = position_window_builder(&app, builder, &current_session_id);
            let window = builder.build().unwrap();
            if release_mode {
                window.hide().unwrap();
            }
        }
    }

    // We will remove any workspaces that no longer have active sessions
    let workspace_ids_to_remove = workspaces
        .workspaces
        .keys()
        .filter_map(|workspace_id| {
            if sessions.get_workspace_session_ids(workspace_id).is_empty() {
                Some(workspace_id.clone())
            } else {
                None
            }
        })
        .collect::<Vec<String>>();

    for workspace_id in workspace_ids_to_remove {
        workspaces.remove_workspace(workspace_id.as_str());
    }

    // Let other windows on the opened (and previous) workspace know the updated editor count
    for workspace_id in [
        Some(&workspace_result.workspace_id),
        previous_workspace_id.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(info) = workspaces.get_workspace_info(workspace_id) {
            dispatch_save_state(&app, sessions, workspace_id, info, false);
        }
    }

    println!("*** {trace_title} ***");
    workspaces.trace_all_workspaces();
    sessions.trace_all_sessions();

    Ok(new_session_id)
}

fn position_window_builder<'a>(
    app: &AppHandle,
    builder: WebviewWindowBuilder<'a, Wry, AppHandle>,
    session_id: &Option<String>,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    if let Some(id) = &session_id
        && let Some(w) = app.get_webview_window(id)
    {
        let factor = w.scale_factor().unwrap_or(1.0);

        let mut result: WebviewWindowBuilder<'a, Wry, AppHandle> = builder;
        // If opening from an existing session, position at a 64 pixel offset
        if let Ok(p) = w.outer_position() {
            result = result.position(f64::from(p.x + 64) / factor, f64::from(p.y + 64) / factor);
        }
        if let Ok(b) = w.is_maximized() {
            result = result.maximized(b);
        }
        if let Ok(s) = w.inner_size() {
            result = result.inner_size(f64::from(s.width) / factor, f64::from(s.height) / factor);
        }
        result = result.prevent_overflow();
        return result;
    }

    // If opening window without referencing existing session, open at 80% of monitor size
    // Wayland has no primary monitor, so fall back to the first available one
    let monitor = app.primary_monitor().ok().flatten().or_else(|| {
        app.available_monitors()
            .ok()
            .and_then(|m| m.into_iter().next())
    });
    // Monitor size is physical, inner_size expects logical
    let size: LogicalSize<f64> = if let Some(monitor) = monitor {
        let logical = monitor.size().to_logical::<f64>(monitor.scale_factor());
        LogicalSize::new(logical.width * 0.8, logical.height * 0.8)
    } else {
        LogicalSize::new(1200.0, 800.0)
    };

    builder
        .inner_size(size.width, size.height)
        .prevent_overflow()
        .center()
}

/// Window label for the standalone communication log window
const LOG_WINDOW_LABEL: &str = "apicize-logs";

/// Result of request to open the standalone communication log window
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum LogWindowStatus {
    /// Window was already open and has been focused
    Focused,
    /// Window is being created ("log_window_shown" is emitted once displayed)
    Created,
    /// Window is not open and was not created
    NotOpen,
}

/// Focus the standalone communication log window, creating it if it is not open and create is set
#[tauri::command]
async fn open_log_window(
    app: AppHandle,
    settings_state: State<'_, SettingsState>,
    session_id: String,
    create: bool,
) -> Result<LogWindowStatus, ApicizeAppError> {
    if let Some(w) = app.get_webview_window(LOG_WINDOW_LABEL) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(LogWindowStatus::Focused);
    }
    if !create {
        return Ok(LogWindowStatus::NotOpen);
    }

    let settings = settings_state.settings.read().await.clone();
    let init_data = serde_json::to_string(&settings)?;

    let mut builder = WebviewWindowBuilder::new(
        &app,
        LOG_WINDOW_LABEL,
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("Apicize Communication Logs")
    .visible(false)
    .min_inner_size(400.0, 300.0)
    .initialization_script(format!("window.__LOG_INIT_DATA__= {init_data};"));

    builder = match &settings.log_window_geometry {
        Some(g) => builder
            .position(g.x, g.y)
            .inner_size(g.width, g.height)
            .prevent_overflow(),
        None => {
            builder = builder.inner_size(1000.0, 700.0);
            // Offset from the window opening the log window, if available
            match app
                .get_webview_window(&session_id)
                .and_then(|w| Some((w.outer_position().ok()?, w.scale_factor().ok()?)))
            {
                Some((p, factor)) => builder
                    .position(f64::from(p.x + 64) / factor, f64::from(p.y + 64) / factor)
                    .prevent_overflow(),
                None => builder.center(),
            }
        }
    };

    builder
        .build()
        .map_err(|e| ApicizeAppError::InvalidOperation(e.to_string()))?;
    Ok(LogWindowStatus::Created)
}

/// Show the standalone communication log window once its content is ready
#[tauri::command]
fn show_log_window(app: AppHandle) {
    if let Some(w) = app.get_webview_window(LOG_WINDOW_LABEL) {
        let _ = w.show();
        let _ = w.set_focus();
    }
    let _ = app.emit("log_window_shown", ());
}

/// Store the standalone log window's position and size in settings
fn save_log_window_geometry(app: &AppHandle) {
    let Some(w) = app.get_webview_window(LOG_WINDOW_LABEL) else {
        return;
    };
    if w.is_minimized().unwrap_or(false) || w.is_maximized().unwrap_or(false) {
        return;
    }
    let (Ok(factor), Ok(position), Ok(size)) =
        (w.scale_factor(), w.outer_position(), w.inner_size())
    else {
        return;
    };
    let geometry = WindowGeometry {
        x: f64::from(position.x) / factor,
        y: f64::from(position.y) / factor,
        width: f64::from(size.width) / factor,
        height: f64::from(size.height) / factor,
    };
    // This runs on the main thread, which also drives async tasks, so it must not block
    let settings_state = app.state::<SettingsState>();
    match settings_state.settings.try_write() {
        Ok(mut settings) => store_log_window_geometry(&mut settings, geometry),
        Err(_) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let settings_state = app.state::<SettingsState>();
                let mut settings = settings_state.settings.write().await;
                store_log_window_geometry(&mut settings, geometry);
            });
        }
    }
}

fn store_log_window_geometry(settings: &mut ApicizeSettings, geometry: WindowGeometry) {
    if settings.log_window_geometry.as_ref() != Some(&geometry) {
        settings.log_window_geometry = Some(geometry);
        if let Err(err) = settings.save() {
            log::error!("Unable to save log window position: {err}");
        }
    }
}

/// Close the standalone log window if no workbook windows remain after the specified window is destroyed
fn close_log_window_if_last(app: &AppHandle, destroyed_label: &str) {
    let windows = app.webview_windows();
    let Some(log_window) = windows.get(LOG_WINDOW_LABEL) else {
        return;
    };
    let others_open = windows
        .keys()
        .any(|l| l != LOG_WINDOW_LABEL && l != destroyed_label && !l.starts_with("apicize-pkce-"));
    if !others_open {
        let _ = log_window.close();
    }
}

#[tauri::command]
fn show_session(app: AppHandle, session_id: String) {
    if let Some(w) = app.get_webview_window(&session_id) {
        w.show().unwrap();
        w.set_focus().unwrap();
        app.emit("session_opened", session_id).unwrap();
    }
}

#[tauri::command]
async fn new_workspace(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    settings_state: State<'_, SettingsState>,
    clipboard_state: State<'_, ClipboardState>,
    current_session_id: Option<String>,
    open_in_new_session: bool,
) -> Result<String, ApicizeAppError> {
    let sessions = &mut sessions_state.sessions.write().await;
    let workspaces = &mut workspaces_state.workspaces.write().await;
    let settings = &mut settings_state.settings.write().await;

    create_workspace(
        app,
        sessions,
        workspaces,
        settings,
        clipboard_state.inner().get_data_type(),
        None,
        true,
        current_session_id,
        open_in_new_session,
    )
}

#[tauri::command]
async fn clone_workspace(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    settings_state: State<'_, SettingsState>,
    clipboard_state: State<'_, ClipboardState>,
    current_session_id: String,
) -> Result<String, ApicizeAppError> {
    let sessions = &mut sessions_state.sessions.write().await;
    let workspaces = &mut workspaces_state.workspaces.write().await;
    let settings = &mut settings_state.settings.write().await;

    create_workspace(
        app,
        sessions,
        workspaces,
        settings,
        clipboard_state.inner().get_data_type(),
        Some(OpenExisting::SessionId(current_session_id.to_string())),
        false,
        Some(current_session_id),
        true,
    )
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn open_workspace(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    settings_state: State<'_, SettingsState>,
    clipboard_state: State<'_, ClipboardState>,
    file_name: String,
    session_id: Option<String>,
    open_in_new_session: bool,
) -> Result<String, ApicizeAppError> {
    let sessions = &mut sessions_state.sessions.write().await;
    let workspaces = &mut workspaces_state.workspaces.write().await;
    let settings = &mut settings_state.settings.write().await;

    create_workspace(
        app,
        sessions,
        workspaces,
        settings,
        clipboard_state.inner().get_data_type(),
        Some(OpenExisting::FileName(file_name)),
        false,
        session_id,
        open_in_new_session,
    )
}

#[tauri::command]
async fn save_workspace(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    settings_state: State<'_, SettingsState>,
    session_id: &str,
    file_name: Option<String>,
) -> Result<Vec<String>, ApicizeAppError> {
    IN_FLIGHT_SAVES.fetch_add(1, Ordering::SeqCst);
    let result = save_workspace_inner(
        app,
        sessions_state,
        workspaces_state,
        settings_state,
        session_id,
        file_name,
    )
    .await;
    IN_FLIGHT_SAVES.fetch_sub(1, Ordering::SeqCst);
    result
}

async fn save_workspace_inner(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    settings_state: State<'_, SettingsState>,
    session_id: &str,
    file_name: Option<String>,
) -> Result<Vec<String>, ApicizeAppError> {
    let sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session(session_id)?;

    if let Some(specified_file_name) = &file_name {
        let workspaces = workspaces_state.workspaces.read().await;
        let other_file_workspace_ids =
            workspaces.find_workspace_by_filename(specified_file_name, Some(&session.workspace_id));
        if !other_file_workspace_ids.is_empty() {
            return Err(ApicizeAppError::InvalidOperation(
                "A workspace is already open using that workbook name".to_string(),
            ));
        }
    }

    let mut workspaces = workspaces_state.workspaces.write().await;
    let info = workspaces.get_workspace_info_mut(&session.workspace_id)?;

    let mut save_as_file_name = if file_name.is_some() {
        file_name
    } else {
        Some(info.file_name.clone())
    };
    if save_as_file_name.as_ref().is_some_and(|n| n.is_empty()) {
        save_as_file_name = None;
    }

    let workbook_path = save_as_file_name.as_ref().map(PathBuf::from);
    let include_workbook = save_as_file_name.is_some();
    let include_private = include_workbook && !info.workspace.private_lock_status.is_locked();
    let include_vault = !info.workspace.vault_lock_status.is_locked();

    let save_params = SaveWorkspaceParameters {
        workbook_path,
        include_workbook,
        include_private,
        include_vault,
    };

    let url_updates = if save_params.include_workbook {
        workspaces::move_url_query_params(&mut info.workspace)
    } else {
        Vec::new()
    };
    info.workspace.save(&save_params)?;

    // Let sessions know about any query string parameters moved out of URLs; the IDs of
    // requests that were changed are returned to the saving session, and sent to the others
    let moved_request_ids = url_updates
        .iter()
        .filter_map(|u| match u {
            EntityUpdate::Request(r) => Some(r.id.clone()),
            _ => None,
        })
        .collect::<Vec<String>>();
    if !url_updates.is_empty() {
        for workspace_session_id in sessions.get_workspace_session_ids(&session.workspace_id) {
            app.emit_to(workspace_session_id, "update", &url_updates)
                .unwrap();
            if workspace_session_id != session_id {
                app.emit_to(
                    workspace_session_id,
                    "query_string_params_moved",
                    &moved_request_ids,
                )
                .unwrap();
            }
        }
    }

    if save_params.include_workbook
        && let Some(save_as) = &save_params.workbook_path
        && let Some(save_as_file_name) = &save_as_file_name
    {
        let mut settings = settings_state.settings.write().await;
        if settings.update_recent_workbook_file_name(save_as_file_name) {
            settings.save()?;
            app.emit("update_settings", settings.clone()).unwrap();
        }

        let data_path = std::path::absolute(save_as)?
            .parent()
            .ok_or(ApicizeAppError::InvalidOperation(
                "Unable to determine parent director".to_string(),
            ))?
            .to_path_buf();

        for data_set in info.workspace.data.entities.values() {
            let Some(content) = info.data_set_content.get_mut(&data_set.id) else {
                continue;
            };
            perform_save_data_set_file(data_set, content, &data_path, false)?;
        }

        info.dirty = false;
        info.warn_on_workspace_creds = false;
        info.file_name = save_as_file_name.clone();
        info.display_name = save_as
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        info.directory = data_path.to_string_lossy().to_string();

        dispatch_save_state(&app, &sessions, &session.workspace_id, info, false);
    }
    Ok(moved_request_ids)
}

fn perform_save_data_set_file(
    data_set: &DataSet,
    content: &mut DataSetContent,
    data_path: &Path,
    force_save: bool,
) -> Result<(), ApicizeAppError> {
    if !(force_save || content.dirty) {
        return Ok(());
    }

    if data_set.source_type != DataSourceType::JSON && data_set.source.is_empty() {
        return Err(ApicizeAppError::InvalidOperation(format!(
            "Data set \"{}\" must have a file name assigned before it can be saved",
            if data_set.name.is_empty() {
                "(Unnamed)"
            } else {
                &data_set.name
            }
        )));
    }

    match data_set.source_type {
        DataSourceType::JSON => {
            // Content is stored directy in workbook
            content.dirty = false;
        }
        DataSourceType::FileJSON => {
            // Write JSON content atomically to file
            let save_to_file = build_absolute_file_name(&data_set.source, data_path)?;
            apicize_lib::save_file_atomically(
                &save_to_file,
                match &content.source_text {
                    Some(txt) => txt,
                    None => "",
                },
            )?;
            content.dirty = false;
        }
        DataSourceType::FileCSV => {
            write_csv_data(
                &build_absolute_file_name(&data_set.source, data_path)?,
                &content.csv_columns,
                &content.csv_rows,
            )?;
            content.dirty = false;
        }
    }
    Ok(())
}

/// Write CSV data out to a file atomically.
///
/// Writes to a temporary file in the same directory, flushes, fsyncs, then
/// atomically renames over the target.
fn write_csv_data(
    file_name: &PathBuf,
    csv_columns: &Option<Vec<String>>,
    csv_rows: &Option<Vec<HashMap<String, String>>>,
) -> Result<(), ApicizeAppError> {
    let dir = file_name.parent().ok_or_else(|| {
        ApicizeAppError::InvalidOperation("Unable to determine parent directory".to_string())
    })?;

    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let buf_writer = BufWriter::new(tmp.as_file());
        let mut writer = csv::Writer::from_writer(buf_writer);

        if let (Some(columns), Some(rows)) = (csv_columns, csv_rows) {
            let columns_to_write = columns
                .iter()
                .filter(|c| *c != "_id")
                .cloned()
                .collect::<Vec<String>>();

            // Write header row
            writer.write_record(&columns_to_write)?;

            // Write data rows
            for row in rows {
                let record: Vec<&str> = columns_to_write
                    .iter()
                    .map(|col| row.get(col).map(|s| s.as_str()).unwrap_or(""))
                    .collect();
                writer.write_record(&record)?;
            }
        }

        let buf_writer = writer
            .into_inner()
            .map_err(|e| io::Error::other(e.to_string()))?;
        let file = buf_writer
            .into_inner()
            .map_err(|e| io::Error::other(e.to_string()))?;
        file.sync_all()?;
    }

    tmp.persist(file_name).map_err(|e| e.error)?;
    Ok(())
}

fn dispatch_save_state(
    app: &AppHandle,
    sessions: &Sessions,
    workspace_id: &str,
    info: &WorkspaceInfo,
    include_navigation: bool,
) {
    if let Some(session_ids) = get_workspace_sessions(workspace_id, sessions, None) {
        let state = SessionSaveState {
            file_name: info.file_name.clone(),
            directory: info.directory.clone(),
            display_name: info.display_name.clone(),
            dirty: info.dirty,
            editor_count: sessions.get_workspace_session_ids(workspace_id).len(),
        };

        for session_id in session_ids {
            app.emit_to(session_id, "save_state", &state).unwrap();
            if include_navigation {
                app.emit_to(session_id, "navigation", &info.navigation)
                    .unwrap();
            }
            if let Some(w) = app.get_webview_window(session_id) {
                w.set_title(format_window_title(&info.display_name, info.dirty).as_str())
                    .unwrap();
            }
        }
    }
}

#[tauri::command]
async fn close_workspace(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
) -> Result<(), ApicizeAppError> {
    release_session(
        &app,
        &sessions_state.sessions,
        &workspaces_state.workspaces,
        session_id,
    )
    .await
}

/// Remove the session, and its workspace if no other sessions are using it
async fn release_session(
    app: &AppHandle,
    sessions_lock: &RwLock<Sessions>,
    workspaces_lock: &RwLock<Workspaces>,
    session_id: &str,
) -> Result<(), ApicizeAppError> {
    let mut sessions = sessions_lock.write().await;
    let session = sessions.get_session(session_id)?;
    let workspace_id = session.workspace_id.clone();

    sessions.remove_session(session_id)?;

    let trace_title: String;
    {
        let workspaces = workspaces_lock.read().await;
        let info = workspaces.get_workspace_info(&workspace_id)?;
        trace_title = {
            let mut title = String::with_capacity(32 + session_id.len() + info.display_name.len());
            title.push_str("Close (session: ");
            title.push_str(session_id);
            title.push_str(", workspace: ");
            title.push_str(&info.display_name);
            title.push(')');
            title
        };
        dispatch_save_state(app, &sessions, &workspace_id, info, false);
    }
    {
        let mut workspaces = workspaces_lock.write().await;
        let editor_count = sessions.get_workspace_session_ids(&workspace_id).len();
        if editor_count == 0 {
            let workbook_auth_ids = workspaces.list_workbook_authorization_ids(&workspace_id)?;
            for auth_id in workbook_auth_ids {
                clear_cached_authorization(auth_id).await;
            }
            workspaces.remove_workspace(&workspace_id);
        }
        println!("*** {trace_title} ***");
        workspaces.trace_all_workspaces();
        sessions.trace_all_sessions();
    }

    Ok(())
}

#[tauri::command]
async fn set_parameters_password(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    parameter_store: ParameterStore,
    lock_type: PasswordLockType,
) -> Result<(), ApicizeAppError> {
    let sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session(session_id)?;
    let workspace_id = session.workspace_id.as_str();

    let mut workspaces = workspaces_state.workspaces.write().await;
    let workbook_path = {
        let info = workspaces.get_workspace_info_mut(workspace_id)?;
        if info.file_name.is_empty() {
            None
        } else {
            Some(PathBuf::from(&info.file_name))
        }
    };

    workspaces.set_parameters_password(workspace_id, workbook_path, parameter_store, lock_type)?;

    let workspace = workspaces.get_workspace(workspace_id)?;
    if parameter_store == ParameterStore::Vault {
        app.emit(
            "lock_status",
            LockStatusUpdate::Vault {
                status: workspace.vault_lock_status,
            },
        )
        .unwrap();
    } else {
        // Broadcast workspace decrypt event only to the same workspace sessions
        let workspace_session_ids = sessions.get_workspace_session_ids(workspace_id);
        for workspace_session_id in &workspace_session_ids {
            app.emit_to(
                workspace_session_id,
                "lock_status",
                LockStatusUpdate::Private {
                    status: workspace.private_lock_status,
                },
            )
            .unwrap();
        }
    }

    Ok(())
}

#[tauri::command]
async fn decrypt_parameters(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    parameter_store: ParameterStore,
    password: &str,
) -> Result<(), ApicizeAppError> {
    let sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session(session_id)?;
    let workspace_id = session.workspace_id.as_str();

    let mut workspaces = workspaces_state.workspaces.write().await;
    let parameters = workspaces.decrypt_parameters(workspace_id, parameter_store, password)?;
    let info = workspaces.get_workspace_info_mut(workspace_id)?;

    let workspace_session_ids = sessions.get_workspace_session_ids(workspace_id);

    let number_of_updates = parameters.get_parameter_count();
    let mut entity_updates = Vec::<EntityUpdate>::with_capacity(number_of_updates);
    let mut navigation_updates = Vec::<UpdatedNavigationEntry>::with_capacity(number_of_updates);

    if let Some(scenarios) = parameters.scenarios {
        for scenario in scenarios {
            if let Scenario::Plain(scenario) = scenario {
                entity_updates.push(EntityUpdate::Scenario(ScenarioUpdate::from(
                    (*scenario).clone(),
                )));
                navigation_updates.push(UpdatedNavigationEntry {
                    id: scenario.id,
                    name: scenario.name,
                    entity_type: EntityType::Scenario,
                    validation_state: scenario.validation_state,
                    execution_state: ExecutionState::empty(),
                    disabled: false,
                    encrypted: false,
                    parameter_store: Some(parameter_store),
                });
            }
        }
    }

    if let Some(authorizations) = parameters.authorizations {
        for authorization in authorizations {
            let id = authorization.get_id().to_string();
            let name = authorization.get_name().to_string();
            let validation_state = authorization.get_validation_state();
            if let Authorization::Plain(authorization) = authorization {
                entity_updates.push(EntityUpdate::Authorization(AuthorizationUpdate::from(
                    (*authorization).clone(),
                )));
                navigation_updates.push(UpdatedNavigationEntry {
                    id,
                    name,
                    entity_type: EntityType::Authorization,
                    validation_state,
                    execution_state: ExecutionState::empty(),
                    disabled: false,
                    encrypted: false,
                    parameter_store: Some(parameter_store),
                });
            }
        }
    }

    if let Some(certificates) = parameters.certificates {
        for certificate in certificates {
            let id = certificate.get_id().to_string();
            let name = certificate.get_name().to_string();
            let validation_state = certificate.get_validation_state();

            if let Certificate::Plain(certificate) = certificate {
                entity_updates.push(EntityUpdate::Certificate(CertificateUpdate::from(
                    (*certificate).clone(),
                )));
                navigation_updates.push(UpdatedNavigationEntry {
                    id,
                    name,
                    entity_type: EntityType::Certificate,
                    validation_state,
                    execution_state: ExecutionState::empty(),
                    disabled: false,
                    encrypted: false,
                    parameter_store: Some(parameter_store),
                });
            }
        }
    }

    if let Some(proxies) = parameters.proxies {
        for proxy in proxies {
            if let Proxy::Plain(proxy) = proxy {
                entity_updates.push(EntityUpdate::Proxy(ProxyUpdate::from((*proxy).clone())));
                navigation_updates.push(UpdatedNavigationEntry {
                    id: proxy.id,
                    name: proxy.name,
                    entity_type: EntityType::Proxy,
                    validation_state: proxy.validation_state,
                    execution_state: ExecutionState::empty(),
                    disabled: false,
                    encrypted: false,
                    parameter_store: Some(parameter_store),
                });
            }
        }
    }

    if parameter_store == ParameterStore::Vault {
        // Broadcast vault decrption events globally
        app.emit("update", &entity_updates).unwrap();
        app.emit("navigation_entry", &navigation_updates).unwrap();
        app.emit(
            "lock_status",
            LockStatusUpdate::Vault {
                status: info.workspace.vault_lock_status,
            },
        )
        .unwrap();
    } else {
        // Broadcast workspace decrypt event only to the same workspace sessions
        for workspace_session_id in &workspace_session_ids {
            app.emit_to(workspace_session_id, "update", &entity_updates)
                .unwrap();
            app.emit_to(
                workspace_session_id,
                "navigation_entry",
                &navigation_updates,
            )
            .unwrap();
            app.emit_to(
                workspace_session_id,
                "lock_status",
                LockStatusUpdate::Private {
                    status: info.workspace.private_lock_status,
                },
            )
            .unwrap();
        }
    }

    Ok(())
}

#[tauri::command]
async fn get_workspace_save_status(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
) -> Result<WorkspaceSaveStatus, ApicizeAppError> {
    let mut workspaces = workspaces_state.workspaces.write().await;
    let sessions = sessions_state.sessions.write().await;

    let session = sessions.get_session(session_id)?;
    let info = workspaces.get_workspace_info_mut(&session.workspace_id)?;

    let any_public_auths = info
        .workspace
        .authorizations
        .child_ids
        .get("W")
        .is_some_and(|c| !c.is_empty());
    let any_public_certs = info
        .workspace
        .certificates
        .child_ids
        .get("W")
        .is_some_and(|c| !c.is_empty());

    let warn_on_workspace_creds = if info.warn_on_workspace_creds {
        any_public_auths || any_public_certs
    } else {
        false
    };

    let any_invalid = info.workspace.requests.entities.values().any(|e| {
        (e.get_validation_warnings().as_ref()).is_some_and(|w| !w.is_empty())
            || (e.get_validation_errors().as_ref()).is_some_and(|w| !w.is_empty())
    });

    Ok(WorkspaceSaveStatus {
        dirty: info.dirty,
        warn_on_workspace_creds,
        any_invalid,
        file_name: info.file_name.clone(),
        directory: info.directory.clone(),
        display_name: info.display_name.clone(),
    })
}

#[tauri::command]
async fn open_settings() -> Result<ApicizeSettings, String> {
    match ApicizeSettings::open() {
        Ok(result) => {
            clear_all_oauth2_tokens_from_cache().await;
            Ok(result.data)
        }
        Err(err) => Err(err.to_string()),
    }
}

#[tauri::command]
async fn save_settings(
    app: AppHandle,
    updated_settings: ApicizeSettings,
    settings_state: State<'_, SettingsState>,
) -> Result<(), String> {
    let mut settings = settings_state.settings.write().await;
    // Log window geometry is maintained by the backend, not the UI
    let log_window_geometry = settings.log_window_geometry.take();
    settings.clone_from(&updated_settings);
    settings.log_window_geometry = log_window_geometry;
    match settings.save() {
        Ok(..) => {
            app.emit("update_settings", updated_settings).unwrap();
            Ok(())
        }
        Err(err) => Err(err.to_string()),
    }
}

/// Cancellation tokens for active executions, by request/group ID and then by run ID
/// (the same request/group can be executing more than once, e.g. from multiple windows)
type CancellationTokens = FxHashMap<String, Vec<(u64, CancellationToken)>>;

fn cancellation_tokens() -> &'static StdRwLock<CancellationTokens> {
    static TOKENS: OnceLock<StdRwLock<CancellationTokens>> = OnceLock::new();
    TOKENS.get_or_init(|| StdRwLock::new(FxHashMap::default()))
}

/// Registers an execution's cancellation token, and removes it (along with any temporary
/// data directory) when dropped, including when execution setup fails
struct ExecutionGuard {
    request_or_group_id: String,
    run_id: u64,
    temp_data_path: Option<PathBuf>,
}

impl ExecutionGuard {
    fn new(request_or_group_id: &str, cancellation: &CancellationToken) -> Self {
        static NEXT_RUN_ID: AtomicU64 = AtomicU64::new(1);
        let run_id = NEXT_RUN_ID.fetch_add(1, Ordering::Relaxed);
        cancellation_tokens()
            .write()
            .unwrap()
            .entry(request_or_group_id.to_owned())
            .or_default()
            .push((run_id, cancellation.clone()));
        ExecutionGuard {
            request_or_group_id: request_or_group_id.to_owned(),
            run_id,
            temp_data_path: None,
        }
    }
}

impl Drop for ExecutionGuard {
    fn drop(&mut self) {
        if let Ok(mut tokens) = cancellation_tokens().write()
            && let Some(entries) = tokens.get_mut(&self.request_or_group_id)
        {
            entries.retain(|(run_id, _)| *run_id != self.run_id);
            if entries.is_empty() {
                tokens.remove(&self.request_or_group_id);
            }
        }
        if let Some(temp_data_path) = self.temp_data_path.take()
            && let Err(err) = remove_dir_all(&temp_data_path)
        {
            eprintln!(
                "Unable to remove temporary data directory {}: {err}",
                temp_data_path.to_string_lossy()
            );
        }
    }
}

#[tauri::command]
async fn start_execution(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    request_or_group_id: &str,
    workbook_full_name: String,
    single_run: bool,
) -> Result<(), ApicizeAppError> {
    let cancellation = CancellationToken::new();
    let mut execution_guard = ExecutionGuard::new(request_or_group_id, &cancellation);

    let mut allowed_data_path: Option<PathBuf> = if workbook_full_name.is_empty() {
        None
    } else {
        Some(
            std::path::absolute(&workbook_full_name)
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf(),
        )
    };

    // Phase 1: Read session data with minimal lock scope
    let workspace_id = {
        let sessions = sessions_state.sessions.read().await;
        let session = sessions.get_session(session_id)?;
        session.workspace_id.clone()
    };

    // Phase 2: Quick read to get workspace data, with # of run overrides if specified, then release lock immediately
    // Acquire write lock for minimal time - just to update execution state and save data sets
    let cloned_workspace = {
        let mut workspaces = workspaces_state.workspaces.write().await;
        let info = workspaces.get_workspace_info_mut(&workspace_id)?;
        let active_data_set_ids = info.get_request_data_set_ids(request_or_group_id)?;

        let mut cloned_workspace = info.workspace.clone();

        // Save any active data sets to a temp directory
        if !active_data_set_ids.is_empty() {
            let temp_directory = std::env::temp_dir().join("apicize").join(format!(
                "{}-{}",
                workspace_id,
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis()
            ));
            create_dir_all(&temp_directory)?;
            execution_guard.temp_data_path = Some(temp_directory.clone());

            for data_set in cloned_workspace.data.entities.values_mut() {
                match data_set.source_type {
                    DataSourceType::JSON => continue,
                    _ => {
                        if let Some(content) = info.data_set_content.get_mut(&data_set.id) {
                            data_set.source = data_set.id.to_string();
                            perform_save_data_set_file(data_set, content, &temp_directory, true)?;
                        } else if let Some(data_path) = &allowed_data_path {
                            let source_path = data_path.join(&data_set.source);
                            if source_path.exists() {
                                data_set.source = data_set.id.to_string();
                                let dest_path = temp_directory.join(&data_set.source);
                                fs::copy(source_path, dest_path)?;
                            } else {
                                return Err(ApicizeAppError::ApicizeError(ApicizeError::Error {
                                    description: format!(
                                        "Data set file {} not found",
                                        source_path.to_string_lossy()
                                    ),
                                }));
                            }
                        }
                    }
                }
            }
            allowed_data_path = Some(temp_directory);
        }

        let exec = info.get_execution_mut(request_or_group_id);
        exec.execution_state = ExecutionState::RUNNING;

        if single_run
            && let Some(request) = cloned_workspace
                .requests
                .entities
                .get_mut(request_or_group_id)
            && request.get_runs() < 1
        {
            request.set_runs(1);
        }

        let is_under_test = *info
            .execution_counters
            .lock()
            .unwrap()
            .get(request_or_group_id)
            .unwrap_or(&0)
            > 0;

        let start_event = HashMap::<String, ExecutionEvent>::from([(
            request_or_group_id.to_string(),
            ExecutionEvent::Start {
                execution_state: if is_under_test {
                    ExecutionState::RUNNING | ExecutionState::TEST_STARTED
                } else {
                    ExecutionState::RUNNING
                },
            },
        )]);

        {
            let sessions = sessions_state.sessions.read().await;
            for emit_to_session_id in sessions.get_workspace_session_ids(&workspace_id) {
                app.emit_to(emit_to_session_id, "execution_event", &start_event)
                    .unwrap();
            }
        }

        cloned_workspace
    }; // Write lock released here

    // We are going to keep track of counters for this run as well as for the workspace as a whole,
    // because if the user cancels, we don't ever get the "end" event and we'll have a "ghost"
    // running request/group
    let local_execution_counters = Arc::new(Mutex::new(HashMap::<String, usize>::new()));

    let executing_request_or_group_id = request_or_group_id.to_string();
    let increment_execution_counters = {
        let local_execution_counters = Arc::clone(&local_execution_counters);
        let app = app.clone();
        let executing_request_or_group_id = executing_request_or_group_id.clone();
        let sessions = Arc::clone(&sessions_state.sessions);
        let workspaces = Arc::clone(&workspaces_state.workspaces);
        let workspace_id = workspace_id.clone();

        move |progress: &ExecutionProgress| {
            let session_ids = if let Ok(s) = tokio::task::block_in_place(|| {
                tauri::async_runtime::block_on(tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    sessions.read(),
                ))
            }) {
                s.get_workspace_session_ids(&workspace_id)
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<String>>()
            } else {
                Vec::new()
            };

            let id = progress.id.as_str();
            let count = progress.exec_ctr as i32;
            increment_counters(&local_execution_counters, id, count);

            let execution_event = {
                let Ok(mut workspaces) = tokio::task::block_in_place(|| {
                    tauri::async_runtime::block_on(tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        workspaces.write(),
                    ))
                }) else {
                    println!("Unable to access workspaces during progress");
                    return;
                };

                let Ok(info) = workspaces.get_workspace_info_mut(&workspace_id) else {
                    println!(
                        "Unable to access workspace {} during progress",
                        workspace_id
                    );
                    return;
                };

                let is_testing = id == executing_request_or_group_id;

                let (execution_event, execution_state) =
                    match increment_counters(&info.execution_counters, id, count) {
                        ExecutionCounterResult::EmitStart => {
                            let execution_state = if is_testing {
                                ExecutionState::TEST_STARTED | ExecutionState::RUNNING
                            } else {
                                ExecutionState::TEST_STARTED
                            };

                            (
                                Some(ExecutionEvent::TestStarted { execution_state }),
                                execution_state,
                            )
                        }
                        ExecutionCounterResult::EmitEnd => {
                            let execution_state = if is_testing {
                                ExecutionState::TEST_ENDED | ExecutionState::RUNNING
                            } else {
                                ExecutionState::TEST_ENDED
                            };
                            (
                                Some(ExecutionEvent::TestEnded { execution_state }),
                                execution_state,
                            )
                        }
                        _ => (None, ExecutionState::RUNNING),
                    };

                // Update navigation before releasing the lock
                if let Some(r) = info.get_navigation_mut(id) {
                    r.execution_state = execution_state;
                }

                execution_event
                // workspaces write lock released here
            };

            // Emit execution event outside the lock
            if let Some(event) = execution_event {
                for emit_to_session_id in &session_ids {
                    app.emit_to(
                        emit_to_session_id,
                        "execution_event",
                        HashMap::<String, ExecutionEvent>::from([(id.to_string(), event.clone())]),
                    )
                    .unwrap();
                }
            }
        }
    };

    // Phase 4: Create runner outside of locks
    let context = Arc::new(TestRunnerContext::new(TestRunnerContextInit {
        workspace: cloned_workspace,
        cancellation: Some(cancellation),
        executing_request_or_group_id: request_or_group_id,
        single_run_no_timeout: single_run,
        allowed_data_path: &allowed_data_path,
        enable_trace: true,
        execution_counter_callback: Some(Box::new(increment_execution_counters)),
    }));

    // Phase 5: Execute request (no locks held)
    let responses = context.run(vec![request_or_group_id.to_string()]).await;

    // Clean up cancellation token and temp directory
    drop(execution_guard);

    // Clean up routine if result of execution is an Error or unexpected empty result
    let cleanup =
        async |is_cancel: bool, session_ids: Vec<String>| -> Result<(), ApicizeAppError> {
            let mut workspaces = workspaces_state.workspaces.write().await;
            let update_request_or_group_ids = workspaces
                .list_request_and_group_with_children(&workspace_id, request_or_group_id)?;

            // println!(
            //     "Cleanup requests/groups: {}",
            //     update_request_or_group_ids
            //         .iter()
            //         .map(|id| id.to_string())
            //         .collect::<Vec<String>>()
            //         .join(", ")
            // );

            let info = workspaces.get_workspace_info_mut(&workspace_id)?;
            info.update_execution_state(request_or_group_id, update_request_or_group_ids.iter());

            // Remove any pending execution counters that were not ended
            let local_execution_counters = local_execution_counters.lock().unwrap();
            let updates_to_send = update_request_or_group_ids
                .iter()
                .filter_map(|update_request_or_group_id| {
                    let local_execution_test_count = *local_execution_counters
                        .get(update_request_or_group_id)
                        .unwrap_or(&0);

                    if local_execution_test_count > 0 {
                        let to_deduct = -(local_execution_test_count.min(i32::MAX as usize) as i32);
                        increment_counters(
                            &info.execution_counters,
                            update_request_or_group_id,
                            to_deduct,
                        );
                    }

                    let exec = info.executions.get(update_request_or_group_id);

                    let mut execution_state =
                        exec.map_or(ExecutionState::empty(), |e| e.execution_state);

                    let is_executing = request_or_group_id == update_request_or_group_id;
                    let is_testing = info
                        .execution_counters
                        .lock()
                        .unwrap()
                        .get(update_request_or_group_id)
                        .is_some_and(|&count| count > 0);

                    if is_testing {
                        execution_state |= ExecutionState::TEST_STARTED;
                    }

                    if is_cancel && is_executing {
                        Some((
                            update_request_or_group_id.to_string(),
                            ExecutionEvent::Cancel { execution_state },
                        ))
                    } else {
                        exec.map(|exec| {
                            (
                                update_request_or_group_id.to_string(),
                                ExecutionEvent::Complete(RequestExecution {
                                    menu: exec.menu.clone(),
                                    execution_state,
                                    active_summaries: exec.active_summaries.clone(),
                                }),
                            )
                        })
                    }
                })
                .collect::<HashMap<String, ExecutionEvent>>();

            if !updates_to_send.is_empty() {
                for emit_to_session_id in session_ids {
                    app.emit_to(
                        emit_to_session_id,
                        "execution_event",
                        updates_to_send.clone(),
                    )
                    .unwrap();
                }
            }

            Ok(())
        };

    // Phase 6: Process results with minimal lock scope
    match responses.into_iter().next() {
        Some(Ok(result)) => {
            let executed_request_ids = {
                let mut workspaces = workspaces_state.workspaces.write().await;
                let info = workspaces.get_workspace_info_mut(&workspace_id)?;
                let requests_to_update = info.execution_results.process_result(&context, result);
                info.update_execution_state(request_or_group_id, requests_to_update.iter());
                requests_to_update
            };

            // Emit completion status outside of locks
            let workspaces = workspaces_state.workspaces.read().await;
            let info = workspaces.get_workspace_info(&workspace_id)?;

            let executed_requests = executed_request_ids
                .into_iter()
                .filter_map(|processed_request_id| {
                    if let Some(execution) = info.executions.get(&processed_request_id) {
                        let execution_event = ExecutionEvent::Complete(RequestExecution {
                            execution_state: execution.execution_state,
                            menu: execution.menu.clone(),
                            active_summaries: execution.active_summaries.clone(),
                        });
                        Some((processed_request_id, execution_event))
                    } else {
                        None
                    }
                })
                .collect::<HashMap<String, ExecutionEvent>>();

            if !executed_requests.is_empty() {
                let sessions = sessions_state.sessions.read().await;
                for emit_to_session_id in sessions.get_workspace_session_ids(&workspace_id) {
                    app.emit_to(emit_to_session_id, "execution_event", &executed_requests)
                        .unwrap();
                }
            }
        }

        Some(Err(err)) => {
            {
                let sessions = sessions_state.sessions.read().await;
                let session_ids = sessions
                    .get_workspace_session_ids(&workspace_id)
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<String>>();
                cleanup(true, session_ids).await?;
            }
            return Err(ApicizeAppError::ApicizeError(err));
        }

        None => {
            {
                let sessions = sessions_state.sessions.read().await;
                let session_ids = sessions
                    .get_workspace_session_ids(&workspace_id)
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<String>>();
                cleanup(false, session_ids).await?;
            }
            return Err(ApicizeAppError::NoResults);
        }
    }

    Ok(())
}

#[tauri::command]
async fn cancel_execution(request_or_group_id: String) {
    let tokens = cancellation_tokens().read().unwrap();
    if let Some(entries) = tokens.get(&request_or_group_id) {
        for (_, token) in entries {
            token.cancel()
        }
    }
}

#[tauri::command]
async fn get_execution(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    request_or_group_id: &str,
) -> Result<RequestExecution, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let mut workspaces = workspaces_state.workspaces.write().await;
    workspaces.get_execution(&session.workspace_id, request_or_group_id)
}

#[tauri::command]
async fn clear_execution(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    request_or_group_id: &str,
) -> Result<(), ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let mut workspaces = workspaces_state.workspaces.write().await;

    // Build clear events for all affected request and group IDs
    let info = workspaces.get_workspace_info_mut(&session.workspace_id)?;
    let affected_request_ids = info.delete_executions(request_or_group_id, false);
    let reset_event: HashMap<String, ExecutionEvent> = affected_request_ids
        .into_iter()
        .map(|updated_request_or_group_id| {
            let exec = info.rebuild_request_execution(&updated_request_or_group_id)?;
            Ok((updated_request_or_group_id, ExecutionEvent::Reset(exec)))
        })
        .collect::<Result<_, ApicizeAppError>>()?;

    let all_session_ids = get_workspace_sessions(&session.workspace_id, &sessions, None)
        .unwrap_or_default()
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<String>>();
    for session_id in &all_session_ids {
        app.emit_to(session_id, "execution_event", &reset_event)
            .unwrap();
    }
    Ok(())
}

#[tauri::command]
async fn get_execution_result(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    exec_ctr: usize,
) -> Result<ExecutionResultDetail, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    workspaces.get_execution_result(&session.workspace_id, exec_ctr)
}

/// Generate a runnable code snippet reproducing the dispatched request for the
/// specified execution result, in the requested language/runtime.
#[tauri::command]
async fn generate_request_code(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    exec_ctr: usize,
    language: CodeGenLanguage,
    include_secrets: bool,
) -> Result<String, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    let detail = workspaces.get_execution_result(&session.workspace_id, exec_ctr)?;
    match detail {
        ExecutionResultDetail::Request(request) => {
            generate_code(&request, language, include_secrets)
        }
        ExecutionResultDetail::Grouped(_) => Err(ApicizeAppError::CodeGenerationError(
            "code generation is only available for individual requests".to_string(),
        )),
    }
}

#[tauri::command]
async fn get_execution_result_view_state(
    sessions_state: State<'_, SessionsState>,
    session_id: &str,
    request_id: &str,
) -> Result<ExecutionResultViewState, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    Ok(session.get_execution_result_view_state(request_id).clone())
}

#[tauri::command]
async fn update_execution_result_view_state(
    sessions_state: State<'_, SessionsState>,
    session_id: &str,
    request_id: &str,
    execution_result_view_state: ExecutionResultViewState,
) -> Result<(), ApicizeAppError> {
    let mut sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session_mut(session_id)?;
    session.update_execution_result_view_state(request_id, execution_result_view_state);
    Ok(())
}

#[tauri::command]
async fn store_token(authorization_id: String, token_info: CachedTokenInfo) {
    store_oauth2_token_in_cache(&authorization_id, token_info).await
}

#[tauri::command]
async fn clear_all_cached_authorizations() -> usize {
    clear_all_oauth2_tokens_from_cache().await
}

#[tauri::command]
async fn clear_cached_authorization(authorization_id: String) -> bool {
    clear_oauth2_token_from_cache(authorization_id.as_str()).await
}

#[tauri::command]
async fn get_cached_token_info(authorization_id: String) -> Option<jwt::TokenInspection> {
    retrieve_oauth2_token_from_cache(&authorization_id)
        .await
        .map(|info| jwt::inspect_token(info.access_token, info.expiration))
}

#[tauri::command]
async fn verify_token_signature(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    authorization_id: &str,
    token: String,
    key: Option<String>,
    secret_base64: bool,
) -> Result<jwt::SignatureVerification, ApicizeAppError> {
    // If the authorization is configured to do so, use its certificate and/or proxy
    // when retrieving keys (cloned so locks are not held while retrieving keys)
    let (certificate, proxy) = {
        let sessions = sessions_state.sessions.read().await;
        let session = sessions.get_session(session_id)?;
        let workspaces = workspaces_state.workspaces.read().await;
        let workspace = workspaces.get_workspace(&session.workspace_id)?;
        match workspaces.get_authorization(&session.workspace_id, authorization_id)? {
            Authorization::Plain(auth) => match auth.as_ref() {
                AuthorizationPlain::OAuth2Client {
                    selected_certificate,
                    selected_proxy,
                    use_cert_and_proxy_for_key_validation: Some(true),
                    ..
                } => (
                    workspace
                        .certificates
                        .get_optional(&selected_certificate.id)
                        .cloned(),
                    workspace.proxies.get_optional(&selected_proxy.id).cloned(),
                ),
                _ => (None, None),
            },
            Authorization::Cipher(_) => (None, None),
        }
    };

    Ok(jwt::verify_signature(
        &token,
        key.as_deref(),
        secret_base64,
        certificate.as_ref(),
        proxy.as_ref(),
    )
    .await)
}

#[tauri::command]
async fn retrieve_oauth2_client_token(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    authorization_id: &str,
) -> Result<TokenResult, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    let workspace = workspaces.get_workspace(&session.workspace_id)?;

    let auth = workspaces.get_authorization(&session.workspace_id, authorization_id)?;

    match auth {
        Authorization::Cipher(_auth) => {
            Err(ApicizeAppError::ApicizeError(ApicizeError::Encryption {
                description: "Unable to retrieve tokens from encrypted authorization configuration"
                    .to_string(),
            }))
        }
        Authorization::Plain(auth) => {
            if let AuthorizationPlain::OAuth2Client {
                id,
                access_token_url,
                client_id,
                client_secret,
                send_credentials_in_body,
                scope,
                audience,
                selected_certificate,
                selected_proxy,
                ..
            } = auth.as_ref()
            {
                let certificate = workspace
                    .certificates
                    .get_optional(&selected_certificate.id);
                let proxy = workspace.proxies.get_optional(&selected_proxy.id);

                clear_oauth2_token_from_cache(id).await;
                Ok(get_oauth2_client_credentials(
                    id,
                    OAuth2ClientCredentialParameters {
                        token_url: access_token_url,
                        client_id,
                        client_secret,
                        send_credentials_in_body: send_credentials_in_body.unwrap_or_default(),
                        scope,
                        audience,
                        certificate,
                        proxy,
                        enable_trace: true,
                    },
                )
                .await?)
            } else {
                Err(ApicizeAppError::InvalidAuthorization(
                    "Not an OAuth2 client authorization".to_string(),
                ))
            }
        }
    }
}

#[tauri::command]
async fn get_request_body(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    request_id: &str,
) -> Result<RequestBodyInfo, ApicizeAppError> {
    let mut workspaces = workspaces_state.workspaces.write().await;
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    workspaces.get_request_body(&session.workspace_id, request_id)
}

#[tauri::command]
async fn update_request_body(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    request_id: &str,
    body: Option<RequestBody>,
) -> Result<BodyMimeInfo, ApicizeAppError> {
    let mut workspaces = workspaces_state.workspaces.write().await;
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;

    let (body_mime_type, body_length) = if let Some(body) = &body {
        (
            Some(Workspaces::get_body_type(body)),
            Some(Workspaces::get_body_length(body)),
        )
    } else {
        (None, None)
    };

    let body_info = RequestBodyInfo {
        id: request_id.to_string(),
        body,
        body_mime_type: body_mime_type.clone(),
        body_length,
    };
    workspaces.update_request_body(&session.workspace_id, &body_info)?;

    let response = BodyMimeInfo {
        body_mime_type: body_info.body_mime_type.clone(),
        body_length: body_info.body_length,
    };

    // Publish updates on all other sessions than the one sending the update
    // so they can update themselves
    let other_sessions = get_workspace_sessions(&session.workspace_id, &sessions, Some(session_id));
    if let Some(other_session_ids) = other_sessions {
        // Publish updates on all other sessions than the one sending the update
        let notification = RequestUpdate::from_body_info(body_info);
        for other_session_id in other_session_ids {
            app.emit_to(other_session_id, "update", &notification)
                .unwrap();
        }
    }

    let info = workspaces.get_workspace_info(&session.workspace_id)?;
    dispatch_save_state(&app, &sessions, &session.workspace_id, info, false);
    Ok(response)
}

#[tauri::command]
async fn update_request_body_from_clipboard(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    clipboard_state: State<'_, ClipboardState>,
    session_id: &str,
    request_id: &str,
) -> Result<RequestBodyInfo, ApicizeAppError> {
    if clipboard_state.get_data_type() == ClipboardDataType::Image {
        let mut workspaces = workspaces_state.workspaces.write().await;
        let sessions = sessions_state.sessions.read().await;
        let session = sessions.get_session(session_id)?;

        let data = clipboard_state.inner().read_image()?;
        let body_length = Some(data.len());
        let body = RequestBody::Raw { data };
        let body_mime_type = Some(Workspaces::get_body_type(&body));
        let body_info = RequestBodyInfo {
            id: request_id.to_string(),
            body: Some(body),
            body_mime_type,
            body_length,
        };

        workspaces.update_request_body(&session.workspace_id, &body_info)?;

        let response = body_info.clone();

        // Publish updates on all other sessions than the one sending the update
        // so they can update themselves
        let other_sessions =
            get_workspace_sessions(&session.workspace_id, &sessions, Some(session_id));
        if let Some(other_session_ids) = other_sessions {
            let notification = EntityUpdate::Request(RequestUpdate::from_body_info(body_info));
            for other_session_id in other_session_ids {
                app.emit_to(other_session_id, "update", &notification)
                    .unwrap();
            }
        }

        let info = workspaces.get_workspace_info(&session.workspace_id)?;
        dispatch_save_state(&app, &sessions, &session.workspace_id, info, false);
        Ok(response)
    } else {
        Err(ApicizeAppError::ClipboardError(String::from(
            "Clipboard does not contain an image",
        )))
    }
}

#[tauri::command]
fn set_pkce_port(state: State<'_, AuthState>, port: u16) {
    let mut pkce = state.pkce.lock().unwrap();
    pkce.activate_listener(port);
}

#[tauri::command]
fn generate_authorization_info(
    state: State<'_, AuthState>,
    auth: OAuth2PkceInfo,
    port: u16,
) -> Result<OAuth2PkceRequest, String> {
    let pkce = state.pkce.lock().unwrap();
    pkce.generate_authorization_info(auth, port)
}

// #[tauri::command]
// fn launch_pkce_window(
//     state: State<'_, AppState>,
//     auth: OAuth2PkceInfo,
//     port: u16,
// ) -> Result<OAuth2PkceRequest, String> {
//     let mut pkce = state.pkce.lock().unwrap();
//     pkce.launch_pkce_window(auth, port)
// }

#[tauri::command]
async fn retrieve_oauth2_pkce_token(
    token_url: &str,
    redirect_url: &str,
    code: &str,
    client_id: &str,
    verifier: &str,
) -> Result<PkceTokenResult, String> {
    OAuth2PkceService::retrieve_access_token(token_url, redirect_url, code, client_id, verifier)
        .await
}

#[tauri::command]
async fn refresh_token(
    token_url: &str,
    refresh_token: &str,
    client_id: &str,
) -> Result<PkceTokenResult, String> {
    OAuth2PkceService::refresh_token(token_url, refresh_token, client_id).await
}

#[tauri::command]
fn is_release_mode() -> bool {
    !cfg!(debug_assertions)
}

#[tauri::command]
fn set_debug_window_size(window: tauri::WebviewWindow) -> Result<(), String> {
    if cfg!(debug_assertions) {
        window
            .set_size(LogicalSize::new(1100.0, 700.0))
            .map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

/// Retrieve other sessions for the updated workspace
fn get_workspace_sessions<'a>(
    workspace_id: &str,
    sessions: &'a Sessions,
    skip_session_id: Option<&str>,
) -> Option<Vec<&'a str>> {
    let results = sessions
        .sessions
        .iter()
        .filter_map(|(sid, s)| {
            if let Some(skip) = skip_session_id
                && skip == sid.as_str()
            {
                return None;
            }
            if workspace_id != s.workspace_id {
                None
            } else {
                Some(sid.as_str())
            }
        })
        .collect::<Vec<&str>>();
    match results.is_empty() {
        true => None,
        false => Some(results),
    }
}

#[tauri::command]
async fn get_request_active_authorization(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    request_id: &str,
) -> Result<Option<Authorization>, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    Ok(workspaces
        .get_request_active_authorization(&session.workspace_id, request_id)?
        .clone())
}

#[tauri::command]
async fn get_data_set_content(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    data_set_id: &str,
) -> Result<Option<DataSetContent>, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    let info = workspaces.get_workspace_info(&session.workspace_id)?;
    Ok(info.data_set_content.get(data_set_id).cloned())
}

#[tauri::command]
async fn list_parameters(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    request_id: Option<&str>,
) -> Result<WorkspaceParameters, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    let params = workspaces.list_parameters(&session.workspace_id, request_id)?;
    Ok(params)
}

#[tauri::command]
async fn get(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    entity_type: EntityType,
    entity_id: &str,
) -> Result<Entity, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    Ok(match entity_type {
        EntityType::RequestEntry => {
            Entity::RequestEntry(workspaces.get_request_entry(&session.workspace_id, entity_id)?)
        }
        EntityType::Request => {
            if let RequestEntryInfo::Request { request } =
                workspaces.get_request_entry(&session.workspace_id, entity_id)?
            {
                Entity::Request(request)
            } else {
                return Err(ApicizeAppError::InvalidRequest(entity_id.to_string()));
            }
        }
        EntityType::Group => {
            if let RequestEntryInfo::Group { group } =
                workspaces.get_request_entry(&session.workspace_id, entity_id)?
            {
                Entity::Group(group)
            } else {
                return Err(ApicizeAppError::InvalidGroup(entity_id.to_string()));
            }
        }
        EntityType::Scenario => Entity::Scenario(
            workspaces
                .get_scenario(&session.workspace_id, entity_id)?
                .clone(),
        ),
        EntityType::Authorization => {
            Entity::Authorization(workspaces.get_authorization(&session.workspace_id, entity_id)?)
        }
        EntityType::Certificate => {
            Entity::Certificate(workspaces.get_certificate(&session.workspace_id, entity_id)?)
        }
        EntityType::Proxy => Entity::Proxy(
            workspaces
                .get_proxy(&session.workspace_id, entity_id)?
                .clone(),
        ),
        EntityType::DataSet => {
            Entity::DataSet(workspaces.get_data_set(&session.workspace_id, entity_id)?)
        }
        _ => {
            return Err(ApicizeAppError::InvalidTypeForOperation(entity_type));
        }
    })
}

#[tauri::command]
async fn update_active_entity(
    sessions_state: State<'_, SessionsState>,
    session_id: &str,
    entity: Option<SessionEntity>,
) -> Result<(), ApicizeAppError> {
    let mut sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session_mut(session_id)?;
    session.update_active_entity(&entity);
    Ok(())
}

#[tauri::command]
async fn update_expanded_items(
    sessions_state: State<'_, SessionsState>,
    session_id: &str,
    ids: Option<Vec<String>>,
) -> Result<(), ApicizeAppError> {
    let mut sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session_mut(session_id)?;
    session.expanded_items = ids;
    Ok(())
}

#[tauri::command]
async fn update_mode(
    sessions_state: State<'_, SessionsState>,
    session_id: &str,
    mode: u8, // WorkspaceMode,
) -> Result<(), ApicizeAppError> {
    let mut sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session_mut(session_id)?;
    session.mode = WorkspaceMode::try_from(mode).map_err(ApicizeAppError::InvalidOperation)?;
    Ok(())
}

#[tauri::command]
async fn update_help_topic(
    sessions_state: State<'_, SessionsState>,
    session_id: &str,
    help_topic: Option<String>,
) -> Result<(), ApicizeAppError> {
    let mut sessions = sessions_state.sessions.write().await;
    let session = sessions.get_session_mut(session_id)?;
    session.help_topic = help_topic;
    Ok(())
}

#[tauri::command]
async fn get_title(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    entity_type: EntityType,
    entity_id: &str,
) -> Result<String, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    Ok(match entity_type {
        EntityType::RequestEntry => {
            workspaces.get_request_title(&session.workspace_id, entity_id)?
        }
        EntityType::Scenario => workspaces.get_scenario_title(&session.workspace_id, entity_id)?,
        EntityType::Authorization => {
            workspaces.get_authorization_title(&session.workspace_id, entity_id)?
        }
        EntityType::Certificate => {
            workspaces.get_certificate_title(&session.workspace_id, entity_id)?
        }
        EntityType::Proxy => workspaces.get_proxy_title(&session.workspace_id, entity_id)?,
        EntityType::DataSet => workspaces.get_data_title(&session.workspace_id, entity_id)?,
        _ => {
            return Err(ApicizeAppError::InvalidTypeForOperation(entity_type));
        }
    })
}

#[tauri::command]
async fn get_dirty(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
) -> Result<bool, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    workspaces.get_dirty(&session.workspace_id)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn add(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    entity_type: EntityType,
    relative_to_id: Option<&str>,
    relative_position: Option<IndexedEntityPosition>,
    clone_from_id: Option<&str>,
) -> Result<String, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspace_id = session.workspace_id.clone();
    let mut workspaces = workspaces_state.workspaces.write().await;

    let id = match entity_type {
        EntityType::Request => workspaces.add_request(
            &workspace_id,
            relative_to_id,
            relative_position,
            clone_from_id,
        ),
        EntityType::Group => workspaces.add_request_group(
            &workspace_id,
            relative_to_id,
            relative_position,
            clone_from_id,
        ),
        EntityType::Scenario => workspaces.add_scenario(
            &workspace_id,
            relative_to_id,
            relative_position,
            clone_from_id,
        ),
        EntityType::Authorization => workspaces.add_authorization(
            &workspace_id,
            relative_to_id,
            relative_position,
            clone_from_id,
        ),
        EntityType::Certificate => workspaces.add_certificate(
            &workspace_id,
            relative_to_id,
            relative_position,
            clone_from_id,
        ),
        EntityType::Proxy => workspaces.add_proxy(
            &workspace_id,
            relative_to_id,
            relative_position,
            clone_from_id,
        ),
        EntityType::DataSet => workspaces.add_data_set(
            &workspace_id,
            relative_to_id,
            relative_position,
            clone_from_id,
        ),
        _ => Err(ApicizeAppError::InvalidOperation(format!(
            "Unable to add {entity_type}",
        ))),
    }?;

    let info = workspaces.get_workspace_info_mut(&workspace_id)?;
    info.navigation = Navigation::new(&info.workspace, &info.executions);

    dispatch_save_state(&app, &sessions, &workspace_id, info, true);

    Ok(id)
}

fn is_entity_shared<T>(id: &String, entities: &IndexedEntities<T>) -> bool {
    if let Some(vault) = entities.child_ids.get(PERSIST_VAULT)
        && vault.contains(id)
    {
        true
    } else if let Some(private) = entities.child_ids.get(PERSIST_PRIVATE)
        && private.contains(id)
    {
        true
    } else {
        false
    }
}

#[tauri::command]
async fn update(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    entity_update: EntityUpdate,
) -> Result<UpdateResponse, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let mut workspaces = workspaces_state.workspaces.write().await;

    let result = match &entity_update {
        EntityUpdate::Request(request) => {
            workspaces.update_request(&session.workspace_id, request)?
        }
        EntityUpdate::RequestGroup(group) => {
            workspaces.update_group(&session.workspace_id, group)?
        }
        EntityUpdate::Scenario(scenario) => {
            workspaces.update_scenario(&session.workspace_id, scenario)?
        }
        EntityUpdate::Authorization(authorization) => {
            workspaces.update_authorization(&session.workspace_id, authorization)?
        }
        EntityUpdate::Certificate(certificate) => {
            workspaces.update_certificate(&session.workspace_id, certificate)?
        }
        EntityUpdate::Proxy(proxy) => workspaces.update_proxy(&session.workspace_id, proxy)?,
        EntityUpdate::DataSet(data_set) => {
            workspaces.update_data_set(&session.workspace_id, data_set)?
        }
        EntityUpdate::Defaults(defaults) => {
            let response = workspaces.update_defaults(&session.workspace_id, defaults)?;
            // Trigger an update so that requests and groups will update their default screens
            let workspace_session_ids =
                get_workspace_sessions(&session.workspace_id, &sessions, None);
            if let Some(session_ids) = workspace_session_ids {
                for session_id in session_ids {
                    if let Ok(session) = sessions.get_session(session_id)
                        && let Some(request_id) = match &session.active_entity {
                            Some(entity) => match entity.entity_type {
                                EntityType::Request => Some(entity.entity_id.clone()),
                                EntityType::Group => Some(entity.entity_id.clone()),
                                _ => None,
                            },
                            None => None,
                        }
                    {
                        let workspace = workspaces.get_workspace(&session.workspace_id)?;
                        match workspace.requests.entities.get(&request_id) {
                            Some(RequestEntry::Request(request)) => {
                                let notification =
                                    EntityUpdate::Request(RequestUpdate::from_selections(request));
                                app.emit_to(session_id, "update", notification).unwrap();
                            }
                            Some(RequestEntry::Group(group)) => {
                                let notification = EntityUpdate::RequestGroup(
                                    RequestGroupUpdate::from_selections(group),
                                );
                                app.emit_to(session_id, "update", notification).unwrap();
                            }
                            _ => {}
                        }
                    }
                }
            }
            response
        }
    };

    let info = &workspaces.get_workspace_info(&session.workspace_id)?;

    let is_shared = match &entity_update {
        EntityUpdate::Request(..) => false,
        EntityUpdate::RequestGroup(..) => false,
        EntityUpdate::Scenario(scenario) => {
            is_entity_shared(&scenario.id, &info.workspace.scenarios)
        }
        EntityUpdate::Authorization(authorization) => {
            is_entity_shared(&authorization.id, &info.workspace.authorizations)
        }
        EntityUpdate::Certificate(certificate) => {
            is_entity_shared(&certificate.id, &info.workspace.certificates)
        }
        EntityUpdate::Proxy(proxy) => is_entity_shared(&proxy.id, &info.workspace.proxies),
        EntityUpdate::DataSet(..) => false,
        EntityUpdate::Defaults(..) => false,
    };

    let display_name = &info.display_name;

    // Send navigation updates to all sessions, including this one
    let navigation_sessions: Option<Vec<&str>> = if is_shared {
        Some(
            sessions
                .sessions
                .keys()
                .map(|k| k.as_str())
                .collect::<Vec<&str>>(),
        )
    } else {
        get_workspace_sessions(&session.workspace_id, &sessions, None)
    };

    if let Some(session_ids) = navigation_sessions {
        for session_id in session_ids {
            if let Some(updated_navigation) = &result.navigation {
                app.emit_to(session_id, "navigation_entry", updated_navigation)
                    .unwrap();
            }
            app.emit_to(session_id, "dirty", true).unwrap();
            if let Some(w) = app.get_webview_window(session_id) {
                w.set_title(format_window_title(display_name, true).as_str())
                    .unwrap();
            }
        }
    }

    // Send entity updates to all sessions, except for this one
    let update_sessions: Option<Vec<&str>> = if is_shared {
        Some(
            sessions
                .sessions
                .keys()
                .filter_map(|k| {
                    if k == session_id {
                        None
                    } else {
                        Some(k.as_str())
                    }
                })
                .collect::<Vec<&str>>(),
        )
    } else {
        get_workspace_sessions(&session.workspace_id, &sessions, Some(session_id))
    };

    // Publish updates on all other sessions than the one sending the update
    if let Some(other_session_ids) = update_sessions {
        for other_session_id in other_session_ids {
            app.emit_to(other_session_id, "update", &entity_update)
                .unwrap();
        }
    }

    dispatch_save_state(&app, &sessions, &session.workspace_id, info, false);

    Ok(UpdateResponse {
        validation_warnings: result.validation_warnings,
        validation_errors: result.validation_errors,
    })
}

#[tauri::command]
async fn delete(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    entity_type: EntityType,
    entity_id: &str,
) -> Result<(), ApicizeAppError> {
    let mut sessions = sessions_state.sessions.write().await;
    let mut workspaces = workspaces_state.workspaces.write().await;

    let workspace_id = sessions.get_session(session_id)?.workspace_id.to_string();

    let mut deleted_request = false;

    let entities_with_invalid_selections = match entity_type {
        EntityType::RequestEntry => {
            deleted_request = true;
            workspaces.delete_request_entry(&workspace_id, entity_id)
        }
        EntityType::Request => {
            deleted_request = true;
            workspaces.delete_request_entry(&workspace_id, entity_id)
        }
        EntityType::Group => {
            deleted_request = true;
            workspaces.delete_request_entry(&workspace_id, entity_id)
        }
        EntityType::Scenario => workspaces.delete_scenario(&workspace_id, entity_id),
        EntityType::Authorization => workspaces.delete_authorization(&workspace_id, entity_id),
        EntityType::Certificate => workspaces.delete_certificate(&workspace_id, entity_id),
        EntityType::Proxy => workspaces.delete_proxy(&workspace_id, entity_id),
        EntityType::DataSet => workspaces.delete_data_set(&workspace_id, entity_id),
        _ => Err(ApicizeAppError::InvalidOperation(
            "Unable to perform delete on entity".to_owned(),
        )),
    }?;

    // Collect notifications of requests/groups that had their selections updated
    let notifications = if let Some(entities) = entities_with_invalid_selections {
        // Set up update notifications for requests and authorizations
        let mut notifications = entities
            .request_or_group_ids
            .iter()
            .filter_map(|id| {
                workspaces
                    .generate_request_selection_update(&workspace_id, id)
                    .ok()
            })
            .chain(entities.authorization_ids.iter().filter_map(|id| {
                workspaces
                    .generate_authorization_selection_update(&workspace_id, id)
                    .ok()
            }))
            .collect::<Vec<(EntityUpdate, UpdatedNavigationEntry)>>();

        // Set up update notifications for workspace defaults
        if entities.defaults {
            let defaults = workspaces.get_defaults(&workspace_id)?;
            notifications.push((
                EntityUpdate::Defaults(DefaultsUpdate {
                    entity_type: EntityType::Defaults,
                    selected_scenario: Some(defaults.selected_scenario),
                    selected_authorization: Some(defaults.selected_authorization),
                    selected_certificate: Some(defaults.selected_certificate),
                    selected_proxy: Some(defaults.selected_proxy),
                    selected_data: Some(defaults.selected_data),
                    validation_warnings: defaults.validation_warnings.clone(),
                }),
                UpdatedNavigationEntry {
                    entity_type: EntityType::Defaults,
                    execution_state: ExecutionState::empty(),
                    disabled: false,
                    id: Navigation::DEFAULTS_ID.to_string(),
                    name: Navigation::DEFAULTS_NAME.to_string(),
                    validation_state: defaults.validation_state,
                    encrypted: false,
                    parameter_store: None,
                },
            ))
        }

        notifications
    } else {
        Vec::default()
    };

    let info = workspaces.get_workspace_info_mut(&workspace_id)?;

    // Clear execution state for deleted requests/groups
    let deleted_executed_request_ids = if deleted_request {
        Some(info.delete_executions(entity_id, true))
    } else {
        None
    };

    // Update navigation for any updated entries
    notifications.iter().for_each(|(_update, navigation)| {
        info.navigation.update_navigation_entity(navigation);
    });

    // Clear active selection for any sessions with deleted entity
    // and trigger client-side cleanup of execution info
    sessions
        .get_workspace_session_ids(&workspace_id)
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<String>>()
        .into_iter()
        .for_each(|session_id| {
            notifications.iter().for_each(|(update, navigation)| {
                app.emit("update", update).unwrap();
                app.emit("navigation_entry", navigation).unwrap();
            });
            if let Ok(session) = sessions.get_session_mut(&session_id) {
                if session
                    .active_entity
                    .as_ref()
                    .is_some_and(|active| active.entity_id == entity_id)
                {
                    session.update_active_entity(&None);
                }
                if let Some(deleted_executed_request_ids) = &deleted_executed_request_ids {
                    for deleted_request_id in deleted_executed_request_ids {
                        session.remove_request_exec_ctr(deleted_request_id);
                        session.remove_execution_result_view_state(deleted_request_id);
                    }
                }
            }
        });

    dispatch_save_state(&app, &sessions, &workspace_id, info, true);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn move_entity(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    entity_type: EntityType,
    entity_id: &str,
    relative_to_id: &str,
    relative_position: IndexedEntityPosition,
) -> Result<Vec<String>, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspace_id = session.workspace_id.clone();
    let mut workspaces = workspaces_state.workspaces.write().await;

    let nav_position = relative_position.clone();
    let was_moved = match entity_type {
        EntityType::RequestEntry => workspaces.move_request_entry(
            &workspace_id,
            entity_id,
            relative_to_id,
            relative_position,
        ),
        EntityType::Request => workspaces.move_request_entry(
            &workspace_id,
            entity_id,
            relative_to_id,
            relative_position,
        ),
        EntityType::Group => workspaces.move_request_entry(
            &workspace_id,
            entity_id,
            relative_to_id,
            relative_position,
        ),
        EntityType::Scenario => {
            workspaces.move_scenario(&workspace_id, entity_id, relative_to_id, relative_position)
        }
        EntityType::Authorization => workspaces.move_authorization(
            &workspace_id,
            entity_id,
            relative_to_id,
            relative_position,
        ),
        EntityType::Certificate => {
            workspaces.move_certificate(&workspace_id, entity_id, relative_to_id, relative_position)
        }
        EntityType::DataSet => {
            workspaces.move_data_set(&workspace_id, entity_id, relative_to_id, relative_position)
        }
        EntityType::Proxy => {
            workspaces.move_proxy(&workspace_id, entity_id, relative_to_id, relative_position)
        }
        _ => Err(ApicizeAppError::InvalidOperation(format!(
            "Unable to move {entity_type}",
        ))),
    }?;

    let results = if was_moved {
        let info = workspaces.get_workspace_info_mut(&workspace_id)?;
        info.navigation.move_navigation_entity(
            entity_id,
            relative_to_id,
            &nav_position,
            entity_type,
        );
        dispatch_save_state(&app, &sessions, &workspace_id, info, true);
        workspaces.find_parent_ids(&workspace_id, entity_type, entity_id)?
    } else {
        vec![]
    };

    Ok(results)
}

#[tauri::command]
async fn list_logs() -> Result<Vec<ReqwestEvent>, ApicizeAppError> {
    match REQWEST_LOGGER.get() {
        Some(logger) => logger.get_logs(),
        None => Err(ApicizeAppError::ConcurrencyError(
            "Unable to access Reqwest logger".to_string(),
        )),
    }
}

#[tauri::command]
async fn clear_logs() -> Result<(), ApicizeAppError> {
    match REQWEST_LOGGER.get() {
        Some(logger) => logger.clear_logs(),
        None => Err(ApicizeAppError::ConcurrencyError(
            "Unable to access Reqwest logger".to_string(),
        )),
    }
}

#[tauri::command]
async fn get_entity_type(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    entity_id: &str,
) -> Result<Option<EntityType>, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    workspaces.get_entity_type(&session.workspace_id, entity_id)
}

#[tauri::command]
async fn find_descendant_groups(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    group_id: &str,
) -> Result<Vec<String>, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspaces = workspaces_state.workspaces.read().await;
    workspaces.list_descendent_groups(&session.workspace_id, group_id)
}

#[tauri::command]
async fn get_storage_information() -> StorageInformation {
    let globals_file_name = Parameters::get_globals_filename()
        .to_string_lossy()
        .to_string();
    let settings_file_name = ApicizeSettings::get_settings_filename()
        .to_string_lossy()
        .to_string();
    let settings_directory = ApicizeSettings::get_settings_directory()
        .to_string_lossy()
        .to_string();
    let home_directory = match home_dir() {
        Some(dir) => dir.to_string_lossy().to_string(),
        None => "(None)".to_string(),
    };
    let home_environment_variable = std::env::var("HOME").unwrap_or("(None)".to_string());

    StorageInformation {
        globals_file_name,
        settings_file_name,
        settings_directory,
        home_directory,
        home_environment_variable,
    }
}

#[tauri::command]
async fn open_data_set_file(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    data_set_id: &str,
) -> Result<OpenDataSetFileResponse, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let mut workspaces = workspaces_state.workspaces.write().await;
    let data_set = workspaces.get_data_set(&session.workspace_id, data_set_id)?;
    let data_source_type = data_set.source_type;
    let source = data_set.source;

    // If the data set is JSON, we probably shouldn't be calling this, but provide this as a backstop
    if data_source_type == DataSourceType::JSON {
        return Ok(OpenDataSetFileResponse {
            relative_file_name: "".to_string(),
            data_set_content: Some(DataSetContent {
                csv_columns: None,
                csv_rows: None,
                source_text: Some(source.clone()),
                dirty: false,
            }),
            validation_errors: data_set.validation_errors.clone(),
        });
    }

    let info = workspaces.get_workspace_info_mut(&session.workspace_id)?;

    // Return cached data set content if it exists
    if let Some(content) = info.data_set_content.get(data_set_id) {
        return Ok(OpenDataSetFileResponse {
            relative_file_name: source.clone(),
            data_set_content: Some(content.clone()),
            validation_errors: data_set.validation_errors.clone(),
        });
    }

    if data_source_type == DataSourceType::JSON {
        return Err(ApicizeAppError::InvalidOperation(
            "Cannot load external file for workbook data set".to_string(),
        ));
    }

    if source.is_empty() {
        return Err(ApicizeAppError::FileNameRequired());
    }

    let info = workspaces.get_workspace_info_mut(&session.workspace_id)?;

    let allowed_data_path: PathBuf = if info.file_name.is_empty() {
        return Err(ApicizeAppError::FileNameRequired());
    } else {
        std::path::absolute(&info.file_name)
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    };

    let absolute_file_name =
        get_existing_absolute_file_name(&source, &Some(allowed_data_path.clone()))?;

    let relative_file_name =
        if let Some(relative_file_name) = diff_paths(&absolute_file_name, &allowed_data_path) {
            relative_file_name.to_string_lossy().to_string()
        } else {
            source.to_string()
        };

    workspaces.load_data_set_from_file(
        &session.workspace_id,
        data_set_id,
        &absolute_file_name,
        &relative_file_name,
    )
}

#[tauri::command]
async fn open_data_set_file_from(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    data_set_id: &str,
    file_name: &str,
) -> Result<Option<OpenDataSetFileResponse>, ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let mut workspaces = workspaces_state.workspaces.write().await;
    let info = workspaces.get_workspace_info_mut(&session.workspace_id)?;

    let allowed_data_path: PathBuf = if info.file_name.is_empty() {
        return Err(ApicizeAppError::FileNameRequired());
    } else {
        std::path::absolute(&info.file_name)
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    };

    let absolute_file_name =
        get_existing_absolute_file_name(file_name, &Some(allowed_data_path.clone()))?;

    let relative_file_name =
        if let Some(relative_file_name) = diff_paths(&absolute_file_name, &allowed_data_path) {
            relative_file_name.to_string_lossy().to_string()
        } else {
            file_name.to_string()
        };

    info.check_for_conflicting_data_set_file(&relative_file_name, data_set_id)?;

    Ok(Some(workspaces.load_data_set_from_file(
        &session.workspace_id,
        data_set_id,
        &absolute_file_name,
        &relative_file_name,
    )?))
}

#[tauri::command]
async fn save_data_set_file(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    data_set_id: &str,
    file_name: &str,
) -> Result<String, ApicizeAppError> {
    IN_FLIGHT_SAVES.fetch_add(1, Ordering::SeqCst);
    let result = save_data_set_file_inner(
        app,
        sessions_state,
        workspaces_state,
        session_id,
        data_set_id,
        file_name,
    )
    .await;
    IN_FLIGHT_SAVES.fetch_sub(1, Ordering::SeqCst);
    result
}

async fn save_data_set_file_inner(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    data_set_id: &str,
    file_name: &str,
) -> Result<String, ApicizeAppError> {
    let relative_file_name: String;
    let allowed_data_path: PathBuf;

    // Confirm that the requested file name is valid
    {
        let sessions = sessions_state.sessions.read().await;
        let session = sessions.get_session(session_id)?;
        let workspaces = workspaces_state.workspaces.read().await;
        let info = workspaces.get_workspace_info(&session.workspace_id)?;

        allowed_data_path = if info.file_name.is_empty() {
            return Err(ApicizeAppError::FileNameRequired());
        } else {
            std::path::absolute(&info.file_name)
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf()
        };

        let file_path = PathBuf::from(file_name);
        relative_file_name = get_relative_file_name(&file_path, &allowed_data_path)?;

        info.check_for_conflicting_data_set_file(&relative_file_name, data_set_id)?;
    }

    // Carry on with the save...
    {
        let sessions = sessions_state.sessions.read().await;
        let session = sessions.get_session(session_id)?;
        let mut workspaces = workspaces_state.workspaces.write().await;
        let info = workspaces.get_workspace_info_mut(&session.workspace_id)?;

        let Some(data_set) = info.workspace.data.get_mut(data_set_id) else {
            return Err(ApicizeAppError::InvalidDataSet(data_set_id.to_string()));
        };
        let Some(content) = info.data_set_content.get_mut(data_set_id) else {
            return Err(ApicizeAppError::InvalidDataSet(data_set_id.to_string()));
        };

        let old_source = data_set.source.to_string();
        data_set.source = relative_file_name.to_string();

        // Save the data to ensure that the file name is valid, if we can't save, revert
        if let Err(err) = perform_save_data_set_file(data_set, content, &allowed_data_path, true) {
            data_set.source = old_source;
            return Err(err);
        }
    }

    // Broadcast the update
    let entity_update = EntityUpdate::DataSet(DataSetUpdate {
        id: data_set_id.to_string(),
        entity_type: EntityType::DataSet,
        name: None,
        source_type: None,
        source_file_name: Some(relative_file_name.to_string()),
        source_text: None,
        csv_columns: None,
        csv_rows: None,
    });

    update(
        app,
        sessions_state,
        workspaces_state,
        session_id,
        entity_update,
    )
    .await?;

    Ok(relative_file_name)
}

#[tauri::command]
async fn copy_to_clipboard(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    clipboard_state: State<'_, ClipboardState>,
    settings_state: State<'_, SettingsState>,
    session_id: &str,
    payload_request: ClipboardPayloadRequest,
) -> Result<(), ApicizeAppError> {
    let workspaces = workspaces_state.workspaces.read().await;
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let settings = settings_state.settings.read().await;
    let info = workspaces.get_workspace_info(&session.workspace_id)?;

    if let Some(payload) =
        info.get_clipboard_payload(payload_request, settings.editor_indent_size as usize)?
    {
        match payload {
            PersistableData::Text(data) => {
                let result = clipboard_state.inner().set_text(data.clone());
                if result.is_ok()
                    && let Ok(clipboard_data) = serde_json::from_str::<ClipboardData>(&data)
                {
                    clipboard_state
                        .inner()
                        .update_and_emit(clipboard_data, &app);
                }
                result
            }
            PersistableData::Binary(data) => clipboard_state.inner().set_image(data),
        }
    } else {
        Ok(())
    }
}

/// Save a payload (e.g. response body preview) to the specified file
#[tauri::command]
async fn save_payload_to_file(
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    settings_state: State<'_, SettingsState>,
    session_id: &str,
    payload_request: ClipboardPayloadRequest,
    file_name: &str,
) -> Result<(), ApicizeAppError> {
    let workspaces = workspaces_state.workspaces.read().await;
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let settings = settings_state.settings.read().await;
    let info = workspaces.get_workspace_info(&session.workspace_id)?;

    match info.get_clipboard_payload(payload_request, settings.editor_indent_size as usize)? {
        Some(PersistableData::Text(data)) => fs::write(file_name, data)?,
        Some(PersistableData::Binary(data)) => fs::write(file_name, data)?,
        None => fs::write(file_name, [])?,
    }
    Ok(())
}

/// Copy arbitrary text (e.g. generated code) to the system clipboard.
#[tauri::command]
fn copy_text_to_clipboard(
    clipboard_state: State<'_, ClipboardState>,
    text: String,
) -> Result<(), ApicizeAppError> {
    clipboard_state.inner().set_text(text)
}

#[tauri::command]
fn clipboard_get_file_data(paths: Vec<String>) -> Result<DroppedFile, String> {
    for file_path in paths {
        match exists(&file_path) {
            Ok(found) => {
                if found {
                    match fs::read(&file_path) {
                        Ok(data) => {
                            return Ok(DroppedFile::from_data(&file_path, data));
                        }
                        Err(err) => {
                            return Err(err.to_string());
                        }
                    }
                }
            }
            Err(err) => {
                return Err(err.to_string());
            }
        }
    }
    Err("Unable to locate dropped paths".to_string())
}

#[tauri::command]
fn clipboard_write_text(
    clipboard_state: State<'_, ClipboardState>,
    text: String,
) -> Result<(), ApicizeAppError> {
    clipboard_state.inner().set_text(text)
}

#[tauri::command]
fn clipboard_read_text(
    clipboard_state: State<'_, ClipboardState>,
) -> Result<String, ApicizeAppError> {
    clipboard_state.inner().read_text()
}

#[tauri::command]
fn clipboard_write_image(
    clipboard_state: State<'_, ClipboardState>,
    data: Vec<u8>,
) -> Result<(), ApicizeAppError> {
    clipboard_state.inner().set_image(data)
}

#[tauri::command]
fn clipboard_read_image(
    clipboard_state: State<'_, ClipboardState>,
) -> Result<Vec<u8>, ApicizeAppError> {
    clipboard_state.inner().read_image()
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn clipboard_paste_data(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    clipboard_state: State<'_, ClipboardState>,
    session_id: &str,
    data_type: ClipboardDataType,
    relative_to_id: Option<&str>,
    relative_position: Option<IndexedEntityPosition>,
) -> Result<(String, EntityType), ApicizeAppError> {
    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspace_id = session.workspace_id.clone();
    let mut workspaces = workspaces_state.workspaces.write().await;

    let data = clipboard_state.inner().get_data();
    let (id, entity_type) = match data_type {
        ClipboardDataType::RequestEntry => {
            if let Some(ClipboardData::RequestEntry { entry }) = data {
                Ok((
                    workspaces.clone_request_entry(
                        &workspace_id,
                        relative_to_id,
                        relative_position,
                        *entry,
                    )?,
                    EntityType::RequestEntry,
                ))
            } else {
                Err(ApicizeAppError::ClipboardError(
                    "Clipboard does not contain a Request or Group".to_string(),
                ))
            }
        }
        ClipboardDataType::Scenario => {
            if let Some(ClipboardData::Scenario { scenario }) = data {
                Ok((
                    workspaces.clone_scenario(
                        &workspace_id,
                        relative_to_id,
                        relative_position,
                        *scenario,
                    )?,
                    EntityType::Scenario,
                ))
            } else {
                Err(ApicizeAppError::ClipboardError(
                    "Clipboard does not contain a Scenario".to_string(),
                ))
            }
        }
        ClipboardDataType::Authorization => {
            if let Some(ClipboardData::Authorization { authorization }) = data {
                Ok((
                    workspaces.clone_authorization(
                        &workspace_id,
                        relative_to_id,
                        relative_position,
                        *authorization,
                    )?,
                    EntityType::Authorization,
                ))
            } else {
                Err(ApicizeAppError::ClipboardError(
                    "Clipboard does not contain an Authorization".to_string(),
                ))
            }
        }
        ClipboardDataType::Certificate => {
            if let Some(ClipboardData::Certificate { certificate }) = data {
                Ok((
                    workspaces.clone_certificate(
                        &workspace_id,
                        relative_to_id,
                        relative_position,
                        *certificate,
                    )?,
                    EntityType::Certificate,
                ))
            } else {
                Err(ApicizeAppError::ClipboardError(
                    "Clipboard does not contain a Certificate".to_string(),
                ))
            }
        }
        ClipboardDataType::Proxy => {
            if let Some(ClipboardData::Proxy { proxy }) = data {
                Ok((
                    workspaces.clone_proxy(
                        &workspace_id,
                        relative_to_id,
                        relative_position,
                        *proxy,
                    )?,
                    EntityType::Proxy,
                ))
            } else {
                Err(ApicizeAppError::ClipboardError(
                    "Clipboard does not contain a Proxy".to_string(),
                ))
            }
        }
        _ => Err(ApicizeAppError::ClipboardError(
            "Unsupported clipboard operation".to_string(),
        )),
    }?;

    let info = workspaces.get_workspace_info_mut(&workspace_id)?;
    info.navigation = Navigation::new(&info.workspace, &info.executions);

    dispatch_save_state(&app, &sessions, &workspace_id, info, true);

    Ok((id, entity_type))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportDocumentResponse {
    id: String,
    entity_type: EntityType,
    request_count: usize,
}

#[tauri::command]
async fn import_document(
    app: AppHandle,
    sessions_state: State<'_, SessionsState>,
    workspaces_state: State<'_, WorkspacesState>,
    session_id: &str,
    file_name: &str,
    relative_to_id: Option<&str>,
    relative_position: Option<IndexedEntityPosition>,
) -> Result<ImportDocumentResponse, ApicizeAppError> {
    let import = import::parse_document(&fs::read_to_string(file_name)?)?;
    let request_count = import.request_count;

    let sessions = sessions_state.sessions.read().await;
    let session = sessions.get_session(session_id)?;
    let workspace_id = session.workspace_id.clone();
    let mut workspaces = workspaces_state.workspaces.write().await;

    let (id, entity_type) =
        workspaces.import_document(&workspace_id, relative_to_id, relative_position, import)?;

    let info = workspaces.get_workspace_info_mut(&workspace_id)?;
    info.navigation = Navigation::new(&info.workspace, &info.executions);

    dispatch_save_state(&app, &sessions, &workspace_id, info, true);

    Ok(ImportDocumentResponse {
        id,
        entity_type,
        request_count,
    })
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StorageInformation {
    settings_file_name: String,
    globals_file_name: String,
    home_directory: String,
    home_environment_variable: String,
    settings_directory: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "store")]
enum LockStatusUpdate {
    Vault { status: ParameterLockStatus },
    Private { status: ParameterLockStatus },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum OpenExisting {
    FileName(String),
    SessionId(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registered_run_count(request_or_group_id: &str) -> usize {
        cancellation_tokens()
            .read()
            .unwrap()
            .get(request_or_group_id)
            .map(|entries| entries.len())
            .unwrap_or(0)
    }

    #[test]
    fn execution_guard_removes_token_on_drop() {
        let guard = ExecutionGuard::new("guard-test-drop", &CancellationToken::new());
        assert_eq!(registered_run_count("guard-test-drop"), 1);
        drop(guard);
        assert_eq!(registered_run_count("guard-test-drop"), 0);
        assert!(
            !cancellation_tokens()
                .read()
                .unwrap()
                .contains_key("guard-test-drop")
        );
    }

    #[test]
    fn execution_guard_keeps_concurrent_runs_of_same_request() {
        let first_token = CancellationToken::new();
        let second_token = CancellationToken::new();
        let first = ExecutionGuard::new("guard-test-concurrent", &first_token);
        let second = ExecutionGuard::new("guard-test-concurrent", &second_token);
        assert_eq!(registered_run_count("guard-test-concurrent"), 2);

        drop(first);
        assert_eq!(registered_run_count("guard-test-concurrent"), 1);

        tauri::async_runtime::block_on(cancel_execution("guard-test-concurrent".to_string()));
        assert!(second_token.is_cancelled());
        assert!(!first_token.is_cancelled());

        drop(second);
        assert_eq!(registered_run_count("guard-test-concurrent"), 0);
    }

    #[test]
    fn execution_guard_removes_temp_data_directory() {
        let temp_directory = std::env::temp_dir()
            .join("apicize")
            .join(format!("guard-test-{}", std::process::id()));
        create_dir_all(&temp_directory).unwrap();
        fs::write(temp_directory.join("data.csv"), "a,b").unwrap();

        let mut guard = ExecutionGuard::new("guard-test-temp", &CancellationToken::new());
        guard.temp_data_path = Some(temp_directory.clone());
        drop(guard);

        assert!(!temp_directory.exists());
    }
}
