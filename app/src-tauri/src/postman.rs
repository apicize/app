//! Import of Postman v2.0 / v2.1 collections and Postman environments

use std::{collections::HashMap, sync::LazyLock};

use apicize_lib::{
    Authorization, ExecutionConcurrency, NameValuePair, Scenario, Selection, StoredRequest,
    StoredRequestBody, StoredRequestEntry, StoredRequestGroup, Variable, VariableSourceType,
    authorization::AuthorizationPlain, generate_uuid,
};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};

use crate::{
    error::ApicizeAppError,
    import::{
        DocumentImport, api_key_authorization, basic_authorization, json_body, json_text_body,
        multipart_item, new_group, new_scenario, oauth2_client_authorization,
        oauth2_pkce_authorization, selection_for_authorization, selection_for_scenario, str_at,
        value_to_string,
    },
};

/// Returns true if the document appears to be a Postman collection
pub fn is_collection(doc: &Value) -> bool {
    str_at(doc.get("info"), "schema").is_some_and(|schema| schema.contains("getpostman.com"))
        || (doc.get("info").is_some() && doc.get("item").is_some())
        // Postman v1 collections (rejected when importing)
        || (doc.get("requests").is_some() && doc.get("order").is_some())
}

/// Returns true if the document appears to be a Postman environment (or globals) export
pub fn is_environment(doc: &Value) -> bool {
    matches!(
        str_at(Some(doc), "_postman_variable_scope"),
        Some("environment") | Some("globals")
    ) || (doc.get("values").is_some_and(Value::is_array) && doc.get("name").is_some())
}

/// Generate a scenario from a Postman environment
pub fn import_environment(doc: &Value) -> Result<DocumentImport, ApicizeAppError> {
    let name = str_at(Some(doc), "name")
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("Postman Environment")
        .to_string();

    let variables = doc
        .get("values")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|v| {
                    Some(new_variable(
                        str_at(Some(v), "key")?.to_string(),
                        v.get("value").map(value_to_string).unwrap_or_default(),
                        v.get("enabled").and_then(Value::as_bool) == Some(false),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(DocumentImport {
        group: None,
        scenario: Some(Scenario::Plain(Box::new(new_scenario(name, variables)))),
        authorizations: vec![],
        request_count: 0,
    })
}

/// Generate workspace entries from a Postman v2.0 or v2.1 collection
pub fn import_collection(doc: &Value) -> Result<DocumentImport, ApicizeAppError> {
    if doc.get("item").is_none() {
        return Err(ApicizeAppError::InvalidImport(
            "Postman v1 collections are not supported, export the collection as v2.1".to_string(),
        ));
    }

    let title = str_at(doc.get("info"), "name")
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("Postman Import")
        .to_string();

    let mut importer = CollectionImporter {
        title: title.clone(),
        variables: IndexMap::new(),
        authorizations: IndexMap::new(),
        authorization_type_counts: HashMap::new(),
        request_count: 0,
    };

    if let Some(variables) = doc.get("variable").and_then(Value::as_array) {
        for variable in variables {
            if let Some(name) =
                str_at(Some(variable), "key").or_else(|| str_at(Some(variable), "id"))
            {
                importer.variables.insert(
                    name.to_string(),
                    new_variable(
                        name.to_string(),
                        variable
                            .get("value")
                            .map(value_to_string)
                            .unwrap_or_default(),
                        variable.get("disabled").and_then(Value::as_bool) == Some(true),
                    ),
                );
            }
        }
    }

    let mut group = importer.build_folder(title.clone(), doc, &[]);

    let scenario = if importer.variables.is_empty() {
        None
    } else {
        let scenario = new_scenario(title, importer.variables.into_values().collect());
        group.selected_scenario = selection_for_scenario(&scenario);
        Some(Scenario::Plain(Box::new(scenario)))
    };

    Ok(DocumentImport {
        group: Some(StoredRequestEntry::Group(Box::new(group))),
        scenario,
        authorizations: importer.authorizations.into_values().collect(),
        request_count: importer.request_count,
    })
}

struct CollectionImporter {
    title: String,
    /// Scenario variables (collection variables and path variables)
    variables: IndexMap<String, Variable>,
    /// Authorizations, keyed by their Postman definition so identical ones are shared
    authorizations: IndexMap<String, Authorization>,
    authorization_type_counts: HashMap<String, usize>,
    request_count: usize,
}

impl CollectionImporter {
    /// Build a group from a collection or folder, inherited test scripts are added to each request
    fn build_folder(
        &mut self,
        name: String,
        folder: &Value,
        inherited_tests: &[String],
    ) -> StoredRequestGroup {
        let mut tests = inherited_tests.to_vec();
        if let Some(test) = script(folder, "test") {
            tests.push(test);
        }

        let mut children = Vec::<StoredRequestEntry>::new();
        if let Some(items) = folder.get("item").and_then(Value::as_array) {
            for item in items {
                let item_name = str_at(Some(item), "name")
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string);
                if item.get("item").is_some() {
                    children.push(StoredRequestEntry::Group(Box::new(self.build_folder(
                        item_name.unwrap_or_else(|| "Folder".to_string()),
                        item,
                        &tests,
                    ))));
                } else if let Some(request) = item.get("request") {
                    children.push(StoredRequestEntry::Request(Box::new(self.build_request(
                        item_name.unwrap_or_else(|| "Request".to_string()),
                        item,
                        request,
                        &tests,
                    ))));
                }
            }
        }

        let mut group = new_group(name, children);
        group.selected_authorization = self.authorization_selection(folder.get("auth"));
        group.setup = script(folder, "prerequest").map(|s| convert_script(&s));
        group
    }

    fn build_request(
        &mut self,
        name: String,
        item: &Value,
        request: &Value,
        inherited_tests: &[String],
    ) -> StoredRequest {
        self.request_count += 1;

        // A request may be specified as just a URL
        let (method, url_value) = match request {
            Value::String(_) => ("GET".to_string(), Some(request)),
            _ => (
                str_at(Some(request), "method")
                    .unwrap_or("GET")
                    .to_uppercase(),
                request.get("url"),
            ),
        };

        let (url, query_string_params) = self.build_url(url_value);
        let mut headers = build_headers(request.get("header"));
        let body = build_body(request.get("body"), &mut headers);

        let mut tests = inherited_tests.to_vec();
        if let Some(test) = script(item, "test") {
            tests.push(test);
        }

        StoredRequest {
            id: generate_uuid(),
            disabled: false,
            key: None,
            setup: script(item, "prerequest").map(|s| convert_script(&s)),
            test: build_test(&name, &tests),
            name,
            url,
            method: Some(method),
            timeout: None,
            headers: (!headers.is_empty()).then_some(headers),
            query_string_params: (!query_string_params.is_empty()).then_some(query_string_params),
            body,
            keep_alive: false,
            accept_invalid_certs: false,
            number_of_redirects: 10,
            runs: 1,
            multi_run_execution: ExecutionConcurrency::Sequential,
            selected_scenario: Selection::default(),
            selected_authorization: self.authorization_selection(request.get("auth")),
            selected_certificate: Selection::default(),
            selected_proxy: Selection::default(),
            selected_data: Selection::default(),
        }
    }

    /// Build the URL (without query string) and query string parameters,
    /// path variables (ex. ":id") are converted to scenario variables
    fn build_url(&mut self, url: Option<&Value>) -> (String, Vec<NameValuePair>) {
        static PATH_VARIABLE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"/:([A-Za-z0-9_\-]+)").unwrap());

        let Some(url) = url else {
            return (String::new(), vec![]);
        };

        let raw = match url {
            Value::String(s) => s.to_string(),
            _ => str_at(Some(url), "raw")
                .map(str::to_string)
                .unwrap_or_else(|| url_from_parts(url)),
        };

        let raw = raw.split_once('#').map(|(u, _)| u).unwrap_or(&raw);
        let (base, raw_query) = match raw.split_once('?') {
            Some((base, query)) => (base, Some(query)),
            None => (raw, None),
        };

        // Path variable values specified for the URL
        if let Some(path_variables) = url.get("variable").and_then(Value::as_array) {
            for variable in path_variables {
                if let Some(name) = str_at(Some(variable), "key") {
                    self.add_variable(
                        name,
                        variable
                            .get("value")
                            .map(value_to_string)
                            .unwrap_or_default(),
                    );
                }
            }
        }
        for captures in PATH_VARIABLE.captures_iter(base) {
            self.add_variable(&captures[1], String::new());
        }
        let base = PATH_VARIABLE.replace_all(base, "/{{$1}}").to_string();

        let query = match url.get("query").and_then(Value::as_array) {
            Some(params) => params
                .iter()
                .filter_map(|p| {
                    Some(NameValuePair {
                        name: str_at(Some(p), "key")?.to_string(),
                        value: p.get("value").map(value_to_string).unwrap_or_default(),
                        disabled: disabled_flag(p),
                    })
                })
                .collect(),
            None => raw_query
                .map(|q| {
                    q.split('&')
                        .filter(|pair| !pair.is_empty())
                        .map(|pair| {
                            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                            NameValuePair {
                                name: name.to_string(),
                                value: value.to_string(),
                                disabled: None,
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };

        (base, query)
    }

    fn add_variable(&mut self, name: &str, value: String) {
        match self.variables.get_mut(name) {
            Some(existing) if existing.value.is_empty() => existing.value = value,
            Some(_) => {}
            None => {
                self.variables.insert(
                    name.to_string(),
                    new_variable(name.to_string(), value, false),
                );
            }
        }
    }

    /// Determine authorization selection, creating an authorization if required
    fn authorization_selection(&mut self, auth: Option<&Value>) -> Selection {
        let Some(auth) = auth.filter(|a| !a.is_null()) else {
            return Selection::default();
        };
        let auth_type = str_at(Some(auth), "type").unwrap_or_default();
        match auth_type {
            "" | "inherit" => return Selection::default(),
            "noauth" => return Selection::new_none(),
            _ => {}
        }

        let key = auth.to_string();
        if let Some(existing) = self.authorizations.get(&key) {
            return selection_for_authorization(existing);
        }

        let count = self
            .authorization_type_counts
            .entry(auth_type.to_string())
            .or_default();
        *count += 1;
        let label = match auth_type {
            "basic" => "Basic",
            "bearer" => "Bearer",
            "apikey" => "API Key",
            "oauth2" => "OAuth2",
            other => other,
        };
        let name = if *count == 1 {
            format!("{} - {}", self.title, label)
        } else {
            format!("{} - {} {}", self.title, label, count)
        };

        match build_authorization(name, auth_type, auth) {
            Some(authorization) => {
                let authorization = Authorization::Plain(Box::new(authorization));
                let selection = selection_for_authorization(&authorization);
                self.authorizations.insert(key, authorization);
                selection
            }
            None => Selection::default(),
        }
    }
}

fn build_authorization(name: String, auth_type: &str, auth: &Value) -> Option<AuthorizationPlain> {
    let param = |key: &str| auth_param(auth, auth_type, key);
    match auth_type {
        "basic" => Some(basic_authorization(
            name,
            param("username"),
            param("password"),
        )),
        "bearer" => Some(api_key_authorization(
            name,
            "Authorization".to_string(),
            format!("Bearer {}", param("token")),
        )),
        "apikey" => {
            let location = param("in");
            if location.is_empty() || location == "header" {
                Some(api_key_authorization(name, param("key"), param("value")))
            } else {
                None
            }
        }
        "oauth2" => {
            let grant_type = param("grant_type");
            match grant_type.as_str() {
                "client_credentials" => Some(oauth2_client_authorization(
                    name,
                    param("accessTokenUrl"),
                    param("clientId"),
                    param("clientSecret"),
                    param("audience"),
                    param("scope"),
                    (param("client_authentication") == "body").then_some(true),
                )),
                // Postman defaults to authorization code when grant type is not specified
                "" | "authorization_code" | "authorization_code_with_pkce" => {
                    Some(oauth2_pkce_authorization(
                        name,
                        param("authUrl"),
                        param("accessTokenUrl"),
                        param("clientId"),
                        param("scope"),
                    ))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Retrieve an auth parameter, which is a key/value list in v2.1 and an object in v2.0
fn auth_param(auth: &Value, auth_type: &str, key: &str) -> String {
    let value = match auth.get(auth_type) {
        Some(Value::Array(params)) => params
            .iter()
            .find(|p| str_at(Some(p), "key") == Some(key))
            .and_then(|p| p.get("value")),
        Some(Value::Object(params)) => params.get(key),
        _ => None,
    };
    value.map(value_to_string).unwrap_or_default()
}

fn build_headers(headers: Option<&Value>) -> Vec<NameValuePair> {
    match headers {
        Some(Value::Array(headers)) => headers
            .iter()
            .filter_map(|h| {
                Some(NameValuePair {
                    name: str_at(Some(h), "key")?.to_string(),
                    value: h.get("value").map(value_to_string).unwrap_or_default(),
                    disabled: disabled_flag(h),
                })
            })
            .collect(),
        // v2.0 allows headers as a "Name: Value" string, one per line
        Some(Value::String(headers)) => headers
            .lines()
            .filter_map(|line| {
                let (name, value) = line.split_once(':')?;
                Some(NameValuePair {
                    name: name.trim().to_string(),
                    value: value.trim().to_string(),
                    disabled: None,
                })
            })
            .collect(),
        _ => vec![],
    }
}

/// Build the request body, adding a Content-Type header if one is not already set
fn build_body(body: Option<&Value>, headers: &mut Vec<NameValuePair>) -> Option<StoredRequestBody> {
    let body = body.filter(|b| b.get("disabled").and_then(Value::as_bool) != Some(true))?;

    let existing_content_type = headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-type") && h.disabled != Some(true))
        .map(|h| h.value.to_ascii_lowercase());

    let (content_type, body) = match str_at(Some(body), "mode")? {
        "raw" => {
            let text = str_at(Some(body), "raw").unwrap_or_default().to_string();
            let language = str_at(body.pointer("/options/raw"), "language").unwrap_or_default();
            match language {
                "json" => ("application/json", json_text_body(text)),
                "xml" => (
                    "application/xml",
                    StoredRequestBody::XML {
                        formatted: Some(text),
                    },
                ),
                "html" => ("text/html", StoredRequestBody::Text { data: text }),
                "javascript" => (
                    "application/javascript",
                    StoredRequestBody::Text { data: text },
                ),
                _ => match existing_content_type.as_deref() {
                    Some(t) if t.contains("json") => ("", json_text_body(text)),
                    Some(t) if t.contains("xml") => (
                        "",
                        StoredRequestBody::XML {
                            formatted: Some(text),
                        },
                    ),
                    _ => ("text/plain", StoredRequestBody::Text { data: text }),
                },
            }
        }
        "urlencoded" => (
            "application/x-www-form-urlencoded",
            StoredRequestBody::Form {
                data: body
                    .get("urlencoded")
                    .and_then(Value::as_array)
                    .map(|params| {
                        params
                            .iter()
                            .filter_map(|p| {
                                Some(NameValuePair {
                                    name: str_at(Some(p), "key")?.to_string(),
                                    value: p.get("value").map(value_to_string).unwrap_or_default(),
                                    disabled: disabled_flag(p),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            },
        ),
        "formdata" => {
            // Content-Type (with boundary) is generated when dispatching multipart forms
            headers.retain(|h| !h.name.eq_ignore_ascii_case("content-type"));
            (
                "",
                StoredRequestBody::MultipartForm {
                    data: body
                        .get("formdata")
                        .and_then(Value::as_array)
                        .map(|params| {
                            params
                                .iter()
                                .filter_map(|p| {
                                    Some(multipart_item(
                                        str_at(Some(p), "key")?.to_string(),
                                        str_at(Some(p), "type") == Some("file"),
                                        p.get("value").map(value_to_string).unwrap_or_default(),
                                        disabled_flag(p),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                },
            )
        }
        "graphql" => {
            let query = str_at(body.get("graphql"), "query")
                .unwrap_or_default()
                .to_string();
            let variables = str_at(body.get("graphql"), "variables")
                .map(str::trim)
                .filter(|v| !v.is_empty() && *v != "{}");
            match variables {
                // Apicize GraphQL bodies take variables from the scenario, so send
                // request-specific variables as a JSON body
                Some(variables) => (
                    "application/json",
                    json_body(json!({
                        "query": query,
                        "variables": serde_json::from_str::<Value>(variables)
                            .unwrap_or_else(|_| json!(variables)),
                    })),
                ),
                None => (
                    "application/json",
                    StoredRequestBody::GraphQL {
                        query,
                        extensions: None,
                    },
                ),
            }
        }
        _ => return None,
    };

    if !content_type.is_empty() && existing_content_type.is_none() {
        headers.push(NameValuePair {
            name: "Content-Type".to_string(),
            value: content_type.to_string(),
            disabled: None,
        });
    }
    Some(body)
}

/// Build a test from inherited (collection and folder) and request scripts
fn build_test(name: &str, scripts: &[String]) -> Option<String> {
    if scripts.is_empty() {
        return None;
    }

    // Wrap each script in its own block when combining so declarations do not collide
    let body = if scripts.len() == 1 {
        indent(&convert_script(&scripts[0]))
    } else {
        scripts
            .iter()
            .map(|s| format!("    {{\n{}\n    }}", indent(&indent(&convert_script(s)))))
            .collect::<Vec<String>>()
            .join("\n")
    };

    Some(format!(
        "describe({}, () => {{\n{}\n}})",
        serde_json::to_string(name).unwrap_or_else(|_| "'tests'".to_string()),
        body
    ))
}

/// Retrieve a script for the specified event ("prerequest" or "test")
fn script(item: &Value, listen: &str) -> Option<String> {
    let code = item
        .get("event")?
        .as_array()?
        .iter()
        .filter(|e| {
            str_at(Some(e), "listen") == Some(listen)
                && e.get("disabled").and_then(Value::as_bool) != Some(true)
        })
        .filter_map(|e| match e.pointer("/script/exec") {
            Some(Value::Array(lines)) => Some(
                lines
                    .iter()
                    .map(value_to_string)
                    .collect::<Vec<String>>()
                    .join("\n"),
            ),
            Some(Value::String(code)) => Some(code.to_string()),
            _ => None,
        })
        .collect::<Vec<String>>()
        .join("\n");
    (!code.trim().is_empty()).then_some(code)
}

/// Best-effort conversion of Postman script calls to their Apicize equivalents,
/// lines that cannot be converted are commented out
pub fn convert_script(code: &str) -> String {
    static REPLACEMENTS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"JSON\.parse\(\s*responseBody\s*\)", "response.body.data"),
            (r"pm\.response\.json\(\)", "response.body.data"),
            (r"pm\.response\.text\(\)", "response.body.text"),
            (
                r"pm\.response\.to\.have\.status\(\s*(\d+)\s*\)",
                "expect(response.status).to.equal(${1})",
            ),
            (
                r#"pm\.response\.to\.have\.status\(\s*(['"][^'"]*['"])\s*\)"#,
                "expect(response.statusText).to.equal(${1})",
            ),
            (
                r"pm\.response\.to\.be\.ok\b",
                "expect(response.status).to.equal(200)",
            ),
            (
                r"pm\.response\.to\.be\.success\b",
                "expect(response.status).to.be.within(200, 299)",
            ),
            (
                r"pm\.response\.to\.be\.json\b",
                "expect(response.body.type).to.equal(BodyType.JSON)",
            ),
            (
                r"pm\.response\.to\.have\.header\(([^,()]+),\s*([^()]+)\)",
                "expect(response.headers[String(${1}).toLowerCase()]).to.equal(${2})",
            ),
            (
                r"pm\.response\.to\.have\.header\(([^()]+)\)",
                "expect(response.headers).to.have.property(String(${1}).toLowerCase())",
            ),
            (
                r"pm\.response\.headers\.get\(([^()]+)\)",
                "response.headers[String(${1}).toLowerCase()]",
            ),
            (r"pm\.response\.code\b", "response.status"),
            (r"responseCode\.code\b", "response.status"),
            (r"pm\.response\.status\b", "response.statusText"),
            (r"\bresponseBody\b", "response.body.text"),
            (r"pm\.test\(", "it("),
            (r"pm\.expect\(", "expect("),
            (
                r"pm\.(?:environment|collectionVariables|globals|variables|iterationData)\.get\(([^()]*)\)",
                "$$[${1}]",
            ),
            (
                r"postman\.get(?:Environment|Global)Variable\(([^()]*)\)",
                "$$[${1}]",
            ),
            (
                r"pm\.(?:environment|collectionVariables|globals|variables)\.unset\(([^()]*)\)",
                "output(${1}, undefined)",
            ),
            (
                r"postman\.clear(?:Environment|Global)Variable\(([^()]*)\)",
                "output(${1}, undefined)",
            ),
            (
                r"pm\.(?:environment|collectionVariables|globals|variables)\.set\(",
                "output(",
            ),
            (r"postman\.set(?:Environment|Global)Variable\(", "output("),
            (
                r"^(\s*)tests\[(.+?)\]\s*=\s*(.+?);?\s*$",
                "${1}it(${2}, () => expect(${3}).to.be.true)",
            ),
        ]
        .into_iter()
        .map(|(pattern, replacement)| (Regex::new(pattern).unwrap(), replacement))
        .collect()
    });
    static UNCONVERTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:pm|postman)\.").unwrap());

    code.lines()
        .map(|line| {
            let mut converted = line.to_string();
            for (pattern, replacement) in REPLACEMENTS.iter() {
                converted = pattern.replace_all(&converted, *replacement).to_string();
            }
            if UNCONVERTED.is_match(&converted) && !converted.trim_start().starts_with("//") {
                format!("// TODO (Postman): {}", line.trim_start())
            } else {
                converted
            }
        })
        .collect::<Vec<String>>()
        .join("\n")
}

fn url_from_parts(url: &Value) -> String {
    let join = |key: &str, separator: &str| match url.get(key) {
        Some(Value::Array(parts)) => parts
            .iter()
            .map(value_to_string)
            .collect::<Vec<String>>()
            .join(separator),
        Some(other) => value_to_string(other),
        None => String::new(),
    };
    let protocol = str_at(Some(url), "protocol")
        .map(|p| format!("{p}://"))
        .unwrap_or_default();
    let port = str_at(Some(url), "port")
        .map(|p| format!(":{p}"))
        .unwrap_or_default();
    let path = join("path", "/");
    format!(
        "{protocol}{}{port}{}{path}",
        join("host", "."),
        if path.is_empty() { "" } else { "/" }
    )
}

fn new_variable(name: String, value: String, disabled: bool) -> Variable {
    Variable {
        name,
        source_type: VariableSourceType::Text,
        value,
        disabled: disabled.then_some(true),
    }
}

fn disabled_flag(value: &Value) -> Option<bool> {
    (value.get("disabled").and_then(Value::as_bool) == Some(true)).then_some(true)
}

fn indent(code: &str) -> String {
    code.lines()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("    {line}")
            }
        })
        .collect::<Vec<String>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::parse_document;
    use apicize_lib::MultipartFormItemType;

    fn group_of(entry: &StoredRequestEntry) -> &StoredRequestGroup {
        match entry {
            StoredRequestEntry::Group(group) => group,
            _ => panic!("expected group"),
        }
    }

    fn request_of(entry: &StoredRequestEntry) -> &StoredRequest {
        match entry {
            StoredRequestEntry::Request(request) => request,
            _ => panic!("expected request"),
        }
    }

    fn variables_of(scenario: &Scenario) -> Vec<(String, String, Option<bool>)> {
        match scenario {
            Scenario::Plain(plain) => plain
                .variables
                .as_ref()
                .unwrap()
                .iter()
                .map(|v| (v.name.clone(), v.value.clone(), v.disabled))
                .collect(),
            _ => panic!("expected plain scenario"),
        }
    }

    const COLLECTION: &str = r#"{
        "info": {
            "name": "Orders",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "auth": { "type": "bearer", "bearer": [{ "key": "token", "value": "{{token}}", "type": "string" }] },
        "variable": [{ "key": "baseUrl", "value": "https://orders.example.com" }],
        "event": [{ "listen": "test", "script": { "exec": ["pm.test('fast', () => pm.expect(1).to.equal(1))"] } }],
        "item": [
            {
                "name": "Orders",
                "item": [
                    {
                        "name": "Get Order",
                        "event": [{
                            "listen": "test",
                            "script": { "exec": [
                                "pm.test('Status is 200', function () {",
                                "    pm.response.to.have.status(200);",
                                "    const json = pm.response.json();",
                                "    pm.collectionVariables.set('orderId', json.id);",
                                "    pm.sendRequest('https://example.com');",
                                "});"
                            ] }
                        }],
                        "request": {
                            "method": "get",
                            "header": [{ "key": "Accept", "value": "application/json" }],
                            "url": {
                                "raw": "{{baseUrl}}/orders/:orderId?expand=true&debug=1",
                                "host": ["{{baseUrl}}"],
                                "path": ["orders", ":orderId"],
                                "query": [
                                    { "key": "expand", "value": "true" },
                                    { "key": "debug", "value": "1", "disabled": true }
                                ],
                                "variable": [{ "key": "orderId", "value": "123" }]
                            }
                        }
                    },
                    {
                        "name": "Create Order",
                        "request": {
                            "method": "POST",
                            "auth": { "type": "noauth" },
                            "url": "{{baseUrl}}/orders",
                            "body": {
                                "mode": "raw",
                                "raw": "{ \"count\": {{count}} }",
                                "options": { "raw": { "language": "json" } }
                            }
                        }
                    }
                ]
            },
            {
                "name": "Upload",
                "request": {
                    "method": "POST",
                    "auth": { "type": "bearer", "bearer": [{ "key": "token", "value": "{{token}}", "type": "string" }] },
                    "header": [{ "key": "Content-Type", "value": "multipart/form-data" }],
                    "url": "{{baseUrl}}/upload",
                    "body": {
                        "mode": "formdata",
                        "formdata": [
                            { "key": "file", "type": "file", "src": "/tmp/a.txt" },
                            { "key": "label", "type": "text", "value": "x" }
                        ]
                    }
                }
            },
            {
                "name": "Login",
                "request": {
                    "method": "POST",
                    "auth": { "type": "basic", "basic": { "username": "user", "password": "pass" } },
                    "url": "{{baseUrl}}/login",
                    "body": {
                        "mode": "urlencoded",
                        "urlencoded": [{ "key": "remember", "value": "true" }]
                    }
                }
            }
        ]
    }"#;

    #[test]
    fn imports_collection() {
        let import = parse_document(COLLECTION).unwrap();
        assert_eq!(import.request_count, 4);

        // Identical bearer auth on collection and request is shared
        assert_eq!(import.authorizations.len(), 2);
        let bearer = selection_for_authorization(&import.authorizations[0]);
        assert_eq!(bearer.name, "Orders - Bearer");
        match &import.authorizations[0] {
            Authorization::Plain(plain) => match plain.as_ref() {
                AuthorizationPlain::ApiKey { header, value, .. } => {
                    assert_eq!(header, "Authorization");
                    assert_eq!(value, "Bearer {{token}}");
                }
                _ => panic!("expected API key authorization"),
            },
            _ => panic!("expected plain authorization"),
        }

        assert_eq!(
            variables_of(import.scenario.as_ref().unwrap()),
            vec![
                (
                    "baseUrl".to_string(),
                    "https://orders.example.com".to_string(),
                    None
                ),
                ("orderId".to_string(), "123".to_string(), None),
            ]
        );

        let root = group_of(import.group.as_ref().unwrap());
        assert_eq!(root.name, "Orders");
        assert_eq!(root.selected_authorization.id, bearer.id);
        let children = root.children.as_ref().unwrap();

        let folder = group_of(&children[0]);
        assert!(folder.selected_authorization.is_default());
        let folder_children = folder.children.as_ref().unwrap();

        let get_order = request_of(&folder_children[0]);
        assert_eq!(get_order.method.as_deref(), Some("GET"));
        assert_eq!(get_order.url, "{{baseUrl}}/orders/{{orderId}}");
        let query = get_order.query_string_params.as_ref().unwrap();
        assert_eq!(query.len(), 2);
        assert_eq!(query[1].disabled, Some(true));
        let test = get_order.test.as_ref().unwrap();
        assert!(test.starts_with("describe(\"Get Order\", () => {"));
        // Collection and request tests are combined in separate blocks
        assert!(test.contains("it('fast', () => expect(1).to.equal(1))"));
        assert!(test.contains("it('Status is 200', function () {"));
        assert!(test.contains("expect(response.status).to.equal(200);"));
        assert!(test.contains("const json = response.body.data;"));
        assert!(test.contains("output('orderId', json.id);"));
        assert!(test.contains("// TODO (Postman): pm.sendRequest('https://example.com');"));

        let create_order = request_of(&folder_children[1]);
        assert_eq!(
            create_order.selected_authorization.id,
            Selection::NO_SELECTION_ID
        );
        assert_eq!(
            create_order.headers.as_ref().unwrap()[0].value,
            "application/json"
        );
        match create_order.body.as_ref().unwrap() {
            StoredRequestBody::JSON(json) => {
                assert!(json.data.is_none());
                assert_eq!(json.formatted.as_deref(), Some("{ \"count\": {{count}} }"));
            }
            _ => panic!("expected JSON body"),
        }

        let upload = request_of(&children[1]);
        assert_eq!(upload.selected_authorization.id, bearer.id);
        assert!(upload.headers.is_none());
        match upload.body.as_ref().unwrap() {
            StoredRequestBody::MultipartForm { data } => {
                assert!(data[0].item_type == MultipartFormItemType::File);
                assert_eq!(data[1].value, "x");
            }
            _ => panic!("expected multipart body"),
        }

        let login = request_of(&children[2]);
        assert_eq!(login.selected_authorization.name, "Orders - Basic");
        assert!(matches!(
            login.body.as_ref().unwrap(),
            StoredRequestBody::Form { .. }
        ));
        assert_eq!(
            login.headers.as_ref().unwrap()[0].value,
            "application/x-www-form-urlencoded"
        );
    }

    #[test]
    fn imports_environment() {
        let import = parse_document(
            r#"{
                "name": "QA",
                "values": [
                    { "key": "host", "value": "qa.example.com", "enabled": true },
                    { "key": "secret", "value": "abc", "type": "secret", "enabled": false }
                ],
                "_postman_variable_scope": "environment"
            }"#,
        )
        .unwrap();
        assert!(import.group.is_none());
        assert_eq!(
            variables_of(import.scenario.as_ref().unwrap()),
            vec![
                ("host".to_string(), "qa.example.com".to_string(), None),
                ("secret".to_string(), "abc".to_string(), Some(true)),
            ]
        );
    }

    #[test]
    fn rejects_v1_collection() {
        let result = parse_document(r#"{ "id": "1", "name": "Old", "order": [], "requests": [] }"#);
        assert!(result.is_err_and(|e| e.to_string().contains("v1")));
    }

    #[test]
    fn converts_legacy_script() {
        assert_eq!(
            convert_script(
                "var data = JSON.parse(responseBody);\ntests[\"Status code is 200\"] = responseCode.code === 200;\npostman.setEnvironmentVariable(\"id\", data.id);\nvar host = pm.environment.get(\"host\");"
            ),
            "var data = response.body.data;\nit(\"Status code is 200\", () => expect(response.status === 200).to.be.true)\noutput(\"id\", data.id);\nvar host = $[\"host\"];"
        );
    }
}
