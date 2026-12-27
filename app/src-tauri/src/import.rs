//! Import of external API documents (OpenAPI, Swagger, Postman) into workspace entries

use apicize_lib::{
    Authorization, ExecutionConcurrency, MultipartFormItem, MultipartFormItemType, Scenario,
    Selection, StoredJsonData, StoredRequestBody, StoredRequestEntry, StoredRequestGroup,
    ValidationState, Variable, authorization::AuthorizationPlain, generate_uuid,
    scenario::ScenarioPlain,
};
use serde_json::Value;

use crate::{error::ApicizeAppError, openapi, postman};

/// Entries generated from an imported document
pub struct DocumentImport {
    /// Group containing all imported requests
    pub group: Option<StoredRequestEntry>,
    /// Scenario holding imported variables
    pub scenario: Option<Scenario>,
    /// Authorizations generated from the document
    pub authorizations: Vec<Authorization>,
    /// Number of requests generated
    pub request_count: usize,
}

/// Parse a document (JSON or YAML), detect its format and generate workspace entries
pub fn parse_document(text: &str) -> Result<DocumentImport, ApicizeAppError> {
    let doc: Value = match serde_json::from_str(text) {
        Ok(doc) => doc,
        Err(_) => serde_saphyr::from_str(text).map_err(|err| {
            ApicizeAppError::InvalidImport(format!(
                "unable to parse document as JSON or YAML ({err})"
            ))
        })?,
    };

    if doc.get("openapi").is_some() || doc.get("swagger").is_some() {
        openapi::import_openapi(&doc)
    } else if postman::is_collection(&doc) {
        postman::import_collection(&doc)
    } else if postman::is_environment(&doc) {
        postman::import_environment(&doc)
    } else {
        Err(ApicizeAppError::InvalidImport(
            "document is not an OpenAPI, Swagger, Postman collection or Postman environment file"
                .to_string(),
        ))
    }
}

pub fn new_group(name: String, children: Vec<StoredRequestEntry>) -> StoredRequestGroup {
    StoredRequestGroup {
        id: generate_uuid(),
        name,
        disabled: false,
        key: None,
        children: (!children.is_empty()).then_some(children),
        execution: ExecutionConcurrency::Sequential,
        runs: 1,
        multi_run_execution: ExecutionConcurrency::Sequential,
        setup: None,
        selected_scenario: Selection::default(),
        selected_authorization: Selection::default(),
        selected_certificate: Selection::default(),
        selected_proxy: Selection::default(),
        selected_data: Selection::default(),
    }
}

pub fn new_scenario(name: String, variables: Vec<Variable>) -> ScenarioPlain {
    ScenarioPlain {
        name,
        variables: Some(variables),
        ..Default::default()
    }
}

pub fn selection_for_scenario(scenario: &ScenarioPlain) -> Selection {
    Selection {
        id: scenario.id.clone(),
        name: scenario.name.clone(),
    }
}

pub fn basic_authorization(name: String, username: String, password: String) -> AuthorizationPlain {
    AuthorizationPlain::Basic {
        id: generate_uuid(),
        name,
        username,
        password,
        validation_state: ValidationState::default(),
        validation_warnings: None,
        validation_errors: None,
    }
}

pub fn api_key_authorization(name: String, header: String, value: String) -> AuthorizationPlain {
    AuthorizationPlain::ApiKey {
        id: generate_uuid(),
        name,
        header,
        value,
        validation_state: ValidationState::default(),
        validation_warnings: None,
        validation_errors: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn oauth2_client_authorization(
    name: String,
    access_token_url: String,
    client_id: String,
    client_secret: String,
    audience: String,
    scope: String,
    send_credentials_in_body: Option<bool>,
) -> AuthorizationPlain {
    AuthorizationPlain::OAuth2Client {
        id: generate_uuid(),
        name,
        access_token_url,
        client_id,
        client_secret,
        audience,
        scope,
        selected_certificate: Selection::new_none(),
        selected_proxy: Selection::new_none(),
        send_credentials_in_body,
        use_cert_and_proxy_for_key_validation: None,
        validation_state: ValidationState::default(),
        validation_warnings: None,
        validation_errors: None,
    }
}

pub fn oauth2_pkce_authorization(
    name: String,
    authorize_url: String,
    access_token_url: String,
    client_id: String,
    scope: String,
) -> AuthorizationPlain {
    AuthorizationPlain::OAuth2Pkce {
        id: generate_uuid(),
        name,
        authorize_url,
        access_token_url,
        client_id,
        scope,
        send_credentials_in_body: None,
        token: None,
        refresh_token: None,
        expiration: None,
        validation_state: ValidationState::default(),
        validation_warnings: None,
        validation_errors: None,
    }
}

pub fn selection_for_authorization(authorization: &Authorization) -> Selection {
    match authorization {
        Authorization::Plain(plain) => match plain.as_ref() {
            AuthorizationPlain::Basic { id, name, .. }
            | AuthorizationPlain::OAuth2Client { id, name, .. }
            | AuthorizationPlain::OAuth2Pkce { id, name, .. }
            | AuthorizationPlain::ApiKey { id, name, .. } => Selection {
                id: id.clone(),
                name: name.clone(),
            },
        },
        Authorization::Cipher(_) => Selection::default(),
    }
}

pub fn multipart_item(
    name: String,
    is_file: bool,
    value: String,
    disabled: Option<bool>,
) -> MultipartFormItem {
    MultipartFormItem {
        name,
        item_type: if is_file {
            MultipartFormItemType::File
        } else {
            MultipartFormItemType::Text
        },
        value: if is_file { String::new() } else { value },
        file_name: None,
        data: None,
        disabled,
    }
}

/// JSON body from a value
pub fn json_body(data: Value) -> StoredRequestBody {
    StoredRequestBody::JSON(StoredJsonData {
        formatted: serde_json::to_string_pretty(&data).ok(),
        data: Some(data),
    })
}

/// JSON body from text, which may not be valid JSON (ex. unquoted {{variable}} references)
pub fn json_text_body(text: String) -> StoredRequestBody {
    StoredRequestBody::JSON(StoredJsonData {
        data: serde_json::from_str(&text).ok(),
        formatted: Some(text),
    })
}

pub fn str_at<'v>(value: Option<&'v Value>, key: &str) -> Option<&'v str> {
    value?.get(key)?.as_str()
}

pub fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
