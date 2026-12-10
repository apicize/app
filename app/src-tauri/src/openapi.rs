//! Import of OpenAPI 3.x and Swagger 2.0 documents (JSON or YAML) into workspace entries

use apicize_lib::{
    Authorization, ExecutionConcurrency, NameValuePair, Scenario, Selection, StoredRequest,
    StoredRequestBody, StoredRequestEntry, Variable, VariableSourceType,
    authorization::AuthorizationPlain, generate_uuid,
};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::{
    error::ApicizeAppError,
    import::{
        DocumentImport, api_key_authorization, basic_authorization, json_body, multipart_item,
        new_group, new_scenario, oauth2_client_authorization, oauth2_pkce_authorization,
        selection_for_authorization, selection_for_scenario, str_at, value_to_string,
    },
};

const HTTP_METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Maximum number of $ref hops or nested schema levels to follow
const MAX_DEPTH: usize = 16;

const BASE_URL_VARIABLE: &str = "baseUrl";

/// Security that applies to an operation
enum OperationSecurity {
    /// No security required
    Anonymous,
    /// Security scheme with a generated authorization
    Scheme(String),
    /// Security scheme that could not be mapped to an authorization
    Unmapped,
}

struct ImportedRequest {
    tag: Option<String>,
    security: OperationSecurity,
    request: StoredRequest,
}

/// Generate workspace entries from an OpenAPI 3.x or Swagger 2.0 document
pub fn import_openapi(doc: &Value) -> Result<DocumentImport, ApicizeAppError> {
    Importer {
        doc,
        is_swagger: doc.get("swagger").is_some(),
        variables: IndexMap::new(),
    }
    .build()
}

struct Importer<'a> {
    doc: &'a Value,
    is_swagger: bool,
    variables: IndexMap<String, String>,
}

impl<'a> Importer<'a> {
    fn build(mut self) -> Result<DocumentImport, ApicizeAppError> {
        let title = str_at(self.doc.get("info"), "title")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("OpenAPI Import")
            .to_string();

        let base_url = self.base_url();
        self.variables
            .insert(BASE_URL_VARIABLE.to_string(), base_url);

        let authorizations = self.build_authorizations(&title);

        let paths = self
            .doc
            .get("paths")
            .and_then(Value::as_object)
            .filter(|paths| !paths.is_empty())
            .ok_or_else(|| {
                ApicizeAppError::InvalidImport("document does not contain any paths".to_string())
            })?;

        let mut imported = Vec::<ImportedRequest>::new();
        for (path, path_item) in paths {
            let path_item = self.resolve(path_item);
            for method in HTTP_METHODS {
                if let Some(operation) = path_item.get(method) {
                    imported.push(self.build_request(
                        path,
                        method,
                        path_item,
                        self.resolve(operation),
                        &authorizations,
                    ));
                }
            }
        }

        if imported.is_empty() {
            return Err(ApicizeAppError::InvalidImport(
                "document does not contain any operations".to_string(),
            ));
        }

        // Assign the most commonly used authorization to the group
        let mut usage = IndexMap::<&str, usize>::new();
        for entry in &imported {
            if let OperationSecurity::Scheme(name) = &entry.security {
                *usage.entry(name.as_str()).or_default() += 1;
            }
        }
        let mut group_scheme: Option<&str> = None;
        let mut group_scheme_count = 0;
        for (name, count) in usage {
            if count > group_scheme_count {
                group_scheme = Some(name);
                group_scheme_count = count;
            }
        }
        let group_scheme = group_scheme.map(str::to_string);

        // Organize requests into groups by (first) tag, using declared tag order first
        let mut tag_groups = IndexMap::<String, Vec<StoredRequestEntry>>::new();
        if let Some(tags) = self.doc.get("tags").and_then(Value::as_array) {
            for tag in tags {
                if let Some(name) = str_at(Some(tag), "name") {
                    tag_groups.entry(name.to_string()).or_default();
                }
            }
        }
        let mut untagged = Vec::<StoredRequestEntry>::new();
        let request_count = imported.len();

        for ImportedRequest {
            tag,
            security,
            mut request,
        } in imported
        {
            request.selected_authorization = match security {
                OperationSecurity::Anonymous if group_scheme.is_some() => Selection::new_none(),
                OperationSecurity::Scheme(name) if group_scheme.as_ref() != Some(&name) => {
                    authorizations
                        .get(&name)
                        .map(selection_for_authorization)
                        .unwrap_or_default()
                }
                _ => Selection::default(),
            };

            let entry = StoredRequestEntry::Request(Box::new(request));
            match tag {
                Some(tag) => tag_groups.entry(tag).or_default().push(entry),
                None => untagged.push(entry),
            }
        }

        let mut children: Vec<StoredRequestEntry> = tag_groups
            .into_iter()
            .filter(|(_, entries)| !entries.is_empty())
            .map(|(tag, entries)| StoredRequestEntry::Group(Box::new(new_group(tag, entries))))
            .collect();
        children.append(&mut untagged);

        let scenario = new_scenario(
            title.clone(),
            self.variables
                .into_iter()
                .map(|(name, value)| Variable {
                    name,
                    source_type: VariableSourceType::Text,
                    value,
                    disabled: None,
                })
                .collect(),
        );

        let mut group = new_group(title, children);
        group.selected_scenario = selection_for_scenario(&scenario);
        if let Some(authorization) = group_scheme.and_then(|name| authorizations.get(&name)) {
            group.selected_authorization = selection_for_authorization(authorization);
        }

        Ok(DocumentImport {
            group: Some(StoredRequestEntry::Group(Box::new(group))),
            scenario: Some(Scenario::Plain(Box::new(scenario))),
            authorizations: authorizations.into_values().collect(),
            request_count,
        })
    }

    /// Follow local $ref pointers (ex. "#/components/parameters/id")
    fn resolve(&self, mut value: &'a Value) -> &'a Value {
        for _ in 0..MAX_DEPTH {
            match value
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix('#'))
                .and_then(|pointer| self.doc.pointer(pointer))
            {
                Some(target) => value = target,
                None => break,
            }
        }
        value
    }

    fn base_url(&self) -> String {
        let url = if self.is_swagger {
            let base_path = str_at(Some(self.doc), "basePath").unwrap_or_default();
            match str_at(Some(self.doc), "host") {
                Some(host) => {
                    let scheme = self
                        .doc
                        .get("schemes")
                        .and_then(|schemes| schemes.get(0))
                        .and_then(Value::as_str)
                        .unwrap_or("https");
                    format!("{scheme}://{host}{base_path}")
                }
                None => base_path.to_string(),
            }
        } else {
            match self.doc.get("servers").and_then(|servers| servers.get(0)) {
                Some(server) => {
                    let mut url = str_at(Some(server), "url").unwrap_or_default().to_string();
                    if let Some(variables) = server.get("variables").and_then(Value::as_object) {
                        for (name, variable) in variables {
                            if let Some(default) = variable.get("default") {
                                url =
                                    url.replace(&format!("{{{name}}}"), &value_to_string(default));
                            }
                        }
                    }
                    url
                }
                None => String::new(),
            }
        };
        url.trim_end_matches('/').to_string()
    }

    fn build_authorizations(&self, title: &str) -> IndexMap<String, Authorization> {
        let schemes = if self.is_swagger {
            self.doc.get("securityDefinitions")
        } else {
            self.doc.pointer("/components/securitySchemes")
        };

        let mut results = IndexMap::new();
        if let Some(schemes) = schemes.and_then(Value::as_object) {
            for (scheme_name, scheme) in schemes {
                let name = format!("{title} - {scheme_name}");
                if let Some(authorization) = self.build_authorization(name, self.resolve(scheme)) {
                    results.insert(
                        scheme_name.to_string(),
                        Authorization::Plain(Box::new(authorization)),
                    );
                }
            }
        }
        results
    }

    fn build_authorization(&self, name: String, scheme: &Value) -> Option<AuthorizationPlain> {
        let scheme_type = str_at(Some(scheme), "type")?;
        match scheme_type {
            "apiKey" if str_at(Some(scheme), "in") == Some("header") => {
                Some(api_key_authorization(
                    name,
                    str_at(Some(scheme), "name")?.to_string(),
                    String::new(),
                ))
            }
            "basic" => Some(basic_authorization(name, String::new(), String::new())),
            "http" => match str_at(Some(scheme), "scheme")?
                .to_ascii_lowercase()
                .as_str()
            {
                "basic" => Some(basic_authorization(name, String::new(), String::new())),
                "bearer" => Some(api_key_authorization(
                    name,
                    "Authorization".to_string(),
                    "Bearer ".to_string(),
                )),
                _ => None,
            },
            "oauth2" => {
                // Swagger 2.0 specifies a single flow, OpenAPI 3.x may specify several
                let (client_credentials, authorization_code) = if self.is_swagger {
                    match str_at(Some(scheme), "flow") {
                        Some("application") => (Some(scheme), None),
                        Some("accessCode") => (None, Some(scheme)),
                        _ => (None, None),
                    }
                } else {
                    let flows = scheme.get("flows");
                    (
                        flows.and_then(|f| f.get("clientCredentials")),
                        flows.and_then(|f| f.get("authorizationCode")),
                    )
                };

                if let Some(flow) = client_credentials {
                    Some(oauth2_client_authorization(
                        name,
                        str_at(Some(flow), "tokenUrl")
                            .unwrap_or_default()
                            .to_string(),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        None,
                    ))
                } else {
                    authorization_code.map(|flow| {
                        oauth2_pkce_authorization(
                            name,
                            str_at(Some(flow), "authorizationUrl")
                                .unwrap_or_default()
                                .to_string(),
                            str_at(Some(flow), "tokenUrl")
                                .unwrap_or_default()
                                .to_string(),
                            String::new(),
                            String::new(),
                        )
                    })
                }
            }
            _ => None,
        }
    }

    fn build_request(
        &mut self,
        path: &str,
        method: &str,
        path_item: &'a Value,
        operation: &'a Value,
        authorizations: &IndexMap<String, Authorization>,
    ) -> ImportedRequest {
        let name = str_at(Some(operation), "summary")
            .or_else(|| str_at(Some(operation), "operationId"))
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} {}", method.to_uppercase(), path));

        // Operation parameters override path item parameters with the same name and location
        let mut parameters = IndexMap::<(String, String), &'a Value>::new();
        for source in [path_item, operation] {
            if let Some(list) = source.get("parameters").and_then(Value::as_array) {
                for parameter in list {
                    let parameter = self.resolve(parameter);
                    if let (Some(location), Some(param_name)) = (
                        str_at(Some(parameter), "in"),
                        str_at(Some(parameter), "name"),
                    ) {
                        parameters
                            .insert((location.to_string(), param_name.to_string()), parameter);
                    }
                }
            }
        }

        let mut headers = Vec::<NameValuePair>::new();
        let mut query_string_params = Vec::<NameValuePair>::new();
        let mut swagger_body_schema: Option<&'a Value> = None;
        let mut swagger_form_params = Vec::<&'a Value>::new();

        for ((location, param_name), parameter) in &parameters {
            let disabled = if parameter.get("required").and_then(Value::as_bool) == Some(true) {
                None
            } else {
                Some(true)
            };
            match location.as_str() {
                "path" => self.add_variable(param_name, parameter),
                "query" => {
                    self.add_variable(param_name, parameter);
                    query_string_params.push(NameValuePair {
                        name: param_name.to_string(),
                        value: format!("{{{{{param_name}}}}}"),
                        disabled,
                    });
                }
                "header" => {
                    // OpenAPI ignores these header parameters, they are defined elsewhere
                    if ["accept", "content-type", "authorization"]
                        .contains(&param_name.to_ascii_lowercase().as_str())
                    {
                        continue;
                    }
                    self.add_variable(param_name, parameter);
                    headers.push(NameValuePair {
                        name: param_name.to_string(),
                        value: format!("{{{{{param_name}}}}}"),
                        disabled,
                    });
                }
                "body" => swagger_body_schema = parameter.get("schema"),
                "formData" => swagger_form_params.push(parameter),
                _ => {}
            }
        }

        let body = if self.is_swagger {
            self.build_swagger_body(operation, swagger_body_schema, &swagger_form_params)
        } else {
            self.build_body(operation)
        };

        let body = body.map(|(content_type, body)| {
            if let Some(content_type) = content_type {
                headers.push(NameValuePair {
                    name: "Content-Type".to_string(),
                    value: content_type,
                    disabled: None,
                });
            }
            body
        });

        let tag = operation
            .get("tags")
            .and_then(|tags| tags.get(0))
            .and_then(Value::as_str)
            .map(str::to_string);

        ImportedRequest {
            tag,
            security: self.operation_security(operation, authorizations),
            request: StoredRequest {
                id: generate_uuid(),
                name,
                disabled: false,
                key: None,
                setup: None,
                test: Some(build_test(operation)),
                url: format!(
                    "{{{{{BASE_URL_VARIABLE}}}}}{}",
                    path.replace('{', "{{").replace('}', "}}")
                ),
                method: Some(method.to_uppercase()),
                timeout: None,
                headers: (!headers.is_empty()).then_some(headers),
                query_string_params: (!query_string_params.is_empty())
                    .then_some(query_string_params),
                body,
                keep_alive: false,
                accept_invalid_certs: false,
                number_of_redirects: 10,
                runs: 1,
                multi_run_execution: ExecutionConcurrency::Sequential,
                selected_scenario: Selection::default(),
                selected_authorization: Selection::default(),
                selected_certificate: Selection::default(),
                selected_proxy: Selection::default(),
                selected_data: Selection::default(),
            },
        }
    }

    /// Add a scenario variable for a parameter, using its example or default value if specified
    fn add_variable(&mut self, name: &str, parameter: &'a Value) {
        let schema = parameter.get("schema").map(|s| self.resolve(s));
        let value = ["example", "x-example", "default"]
            .iter()
            .find_map(|key| parameter.get(*key))
            .or_else(|| schema.and_then(|s| s.get("example").or_else(|| s.get("default"))))
            .or_else(|| {
                parameter
                    .get("examples")
                    .and_then(Value::as_object)
                    .and_then(|examples| examples.values().next())
                    .and_then(|example| self.resolve(example).get("value"))
            })
            .map(value_to_string)
            .unwrap_or_default();

        match self.variables.get_mut(name) {
            Some(existing) if existing.is_empty() => *existing = value,
            Some(_) => {}
            None => {
                self.variables.insert(name.to_string(), value);
            }
        }
    }

    /// Determine which authorization (if any) applies to an operation
    fn operation_security(
        &self,
        operation: &Value,
        authorizations: &IndexMap<String, Authorization>,
    ) -> OperationSecurity {
        let Some(requirements) = operation
            .get("security")
            .or_else(|| self.doc.get("security"))
            .and_then(Value::as_array)
        else {
            return OperationSecurity::Anonymous;
        };

        let mut any_schemes = false;
        for requirement in requirements {
            if let Some(requirement) = requirement.as_object() {
                for scheme_name in requirement.keys() {
                    any_schemes = true;
                    if authorizations.contains_key(scheme_name) {
                        return OperationSecurity::Scheme(scheme_name.to_string());
                    }
                }
            }
        }

        if any_schemes {
            OperationSecurity::Unmapped
        } else {
            OperationSecurity::Anonymous
        }
    }

    /// Build an OpenAPI 3.x request body, returning the content type (if a header should be set) and body
    fn build_body(&self, operation: &'a Value) -> Option<(Option<String>, StoredRequestBody)> {
        let content = self
            .resolve(operation.get("requestBody")?)
            .get("content")?
            .as_object()?;

        let (media_type, media) = content
            .iter()
            .find(|(t, _)| is_json_media_type(t))
            .or_else(|| {
                content
                    .iter()
                    .find(|(t, _)| t.starts_with("application/x-www-form-urlencoded"))
            })
            .or_else(|| {
                content
                    .iter()
                    .find(|(t, _)| t.starts_with("multipart/form-data"))
            })
            .or_else(|| content.iter().next())?;

        let schema = media.get("schema");
        let example = media
            .get("example")
            .cloned()
            .or_else(|| {
                media
                    .get("examples")
                    .and_then(Value::as_object)
                    .and_then(|examples| examples.values().next())
                    .and_then(|example| self.resolve(example).get("value"))
                    .cloned()
            })
            .or_else(|| schema.map(|s| self.generate_example(s, &mut vec![], 0)));

        let content_type = Some(media_type.to_string());

        if is_json_media_type(media_type) {
            let data = example.unwrap_or(Value::Null);
            Some((content_type, json_body(data)))
        } else if media_type.starts_with("application/x-www-form-urlencoded") {
            Some((
                content_type,
                StoredRequestBody::Form {
                    data: object_entries(example)
                        .map(|(name, value)| NameValuePair {
                            name,
                            value: value_to_string(&value),
                            disabled: None,
                        })
                        .collect(),
                },
            ))
        } else if media_type.starts_with("multipart/form-data") {
            let properties = schema
                .map(|s| self.resolve(s))
                .and_then(|s| s.get("properties"));
            Some((
                None,
                StoredRequestBody::MultipartForm {
                    data: object_entries(example)
                        .map(|(name, value)| {
                            let is_file = properties
                                .and_then(|p| p.get(&name))
                                .map(|p| self.resolve(p))
                                .and_then(|p| str_at(Some(p), "format"))
                                .is_some_and(|f| f == "binary" || f == "base64");
                            multipart_item(name, is_file, value_to_string(&value), None)
                        })
                        .collect(),
                },
            ))
        } else if media_type.contains("xml") {
            Some((
                content_type,
                StoredRequestBody::XML {
                    formatted: Some(example.as_ref().map(value_to_string).unwrap_or_default()),
                },
            ))
        } else if media_type.starts_with("text/") {
            Some((
                content_type,
                StoredRequestBody::Text {
                    data: example.as_ref().map(value_to_string).unwrap_or_default(),
                },
            ))
        } else {
            None
        }
    }

    /// Build a Swagger 2.0 request body from "body" or "formData" parameters
    fn build_swagger_body(
        &self,
        operation: &Value,
        body_schema: Option<&'a Value>,
        form_params: &[&'a Value],
    ) -> Option<(Option<String>, StoredRequestBody)> {
        let consumes: Vec<&str> = operation
            .get("consumes")
            .or_else(|| self.doc.get("consumes"))
            .and_then(Value::as_array)
            .map(|c| c.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();

        if let Some(schema) = body_schema {
            let content_type = consumes
                .iter()
                .find(|t| is_json_media_type(t))
                .unwrap_or(&"application/json")
                .to_string();
            return Some((
                Some(content_type),
                json_body(self.generate_example(schema, &mut vec![], 0)),
            ));
        }

        if form_params.is_empty() {
            return None;
        }

        let form_value = |param: &Value| {
            ["x-example", "example", "default"]
                .iter()
                .find_map(|key| param.get(*key))
                .map(value_to_string)
                .unwrap_or_default()
        };

        if consumes
            .iter()
            .any(|t| t.starts_with("multipart/form-data"))
            || form_params
                .iter()
                .any(|p| str_at(Some(p), "type") == Some("file"))
        {
            Some((
                None,
                StoredRequestBody::MultipartForm {
                    data: form_params
                        .iter()
                        .map(|p| {
                            multipart_item(
                                str_at(Some(p), "name").unwrap_or_default().to_string(),
                                str_at(Some(p), "type") == Some("file"),
                                form_value(p),
                                None,
                            )
                        })
                        .collect(),
                },
            ))
        } else {
            Some((
                Some("application/x-www-form-urlencoded".to_string()),
                StoredRequestBody::Form {
                    data: form_params
                        .iter()
                        .map(|p| NameValuePair {
                            name: str_at(Some(p), "name").unwrap_or_default().to_string(),
                            value: form_value(p),
                            disabled: None,
                        })
                        .collect(),
                },
            ))
        }
    }

    /// Generate an example value from a schema, using specified examples when available
    fn generate_example(
        &self,
        schema: &'a Value,
        references: &mut Vec<&'a str>,
        depth: usize,
    ) -> Value {
        if depth > MAX_DEPTH {
            return Value::Null;
        }

        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            // Avoid infinite recursion on circular references
            if references.contains(&reference) {
                return Value::Null;
            }
            let Some(target) = reference
                .strip_prefix('#')
                .and_then(|pointer| self.doc.pointer(pointer))
            else {
                return Value::Null;
            };
            references.push(reference);
            let result = self.generate_example(target, references, depth + 1);
            references.pop();
            return result;
        }

        if let Some(example) = schema.get("example").or_else(|| {
            schema
                .get("examples")
                .and_then(Value::as_array)
                .and_then(|e| e.first())
        }) {
            return example.clone();
        }
        if let Some(default) = schema.get("default") {
            return default.clone();
        }
        if let Some(first) = schema
            .get("enum")
            .and_then(Value::as_array)
            .and_then(|e| e.first())
        {
            return first.clone();
        }

        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            let mut merged = Map::new();
            for sub_schema in all_of {
                if let Value::Object(obj) = self.generate_example(sub_schema, references, depth + 1)
                {
                    merged.extend(obj);
                }
            }
            merged.extend(self.generate_properties(schema, references, depth));
            return Value::Object(merged);
        }

        for key in ["oneOf", "anyOf"] {
            if let Some(first) = schema
                .get(key)
                .and_then(Value::as_array)
                .and_then(|s| s.first())
            {
                return self.generate_example(first, references, depth + 1);
            }
        }

        let schema_type = match schema.get("type") {
            Some(Value::String(t)) => Some(t.as_str()),
            // OpenAPI 3.1 allows a list of types (ex. ["string", "null"])
            Some(Value::Array(types)) => types
                .iter()
                .filter_map(Value::as_str)
                .find(|t| *t != "null"),
            _ => None,
        };

        match schema_type {
            Some("object") => Value::Object(self.generate_properties(schema, references, depth)),
            None if schema.get("properties").is_some() => {
                Value::Object(self.generate_properties(schema, references, depth))
            }
            Some("array") => Value::Array(
                schema
                    .get("items")
                    .map(|items| vec![self.generate_example(items, references, depth + 1)])
                    .unwrap_or_default(),
            ),
            Some("string") => json!(match str_at(Some(schema), "format") {
                Some("date") => "2024-01-01",
                Some("date-time") => "2024-01-01T00:00:00Z",
                Some("uuid") => "00000000-0000-0000-0000-000000000000",
                Some("email") => "user@example.com",
                Some("uri") | Some("url") => "https://example.com",
                _ => "string",
            }),
            Some("integer") | Some("number") => json!(0),
            Some("boolean") => json!(true),
            _ => Value::Null,
        }
    }

    fn generate_properties(
        &self,
        schema: &'a Value,
        references: &mut Vec<&'a str>,
        depth: usize,
    ) -> Map<String, Value> {
        let mut results = Map::new();
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (name, property) in properties {
                results.insert(
                    name.to_string(),
                    self.generate_example(property, references, depth + 1),
                );
            }
        }
        results
    }
}

/// Generate a test for the first successful (2xx) response documented, defaulting to 200
fn build_test(operation: &Value) -> String {
    let status = operation
        .get("responses")
        .and_then(Value::as_object)
        .and_then(|responses| responses.keys().find(|code| code.starts_with('2')));

    match status {
        Some(code) if code.len() == 3 && code.chars().all(|c| c.is_ascii_digit()) => format!(
            r#"describe('status', () => {{
    it('equals {code}', () => {{
        expect(response.status).to.equal({code})
    }})
}})"#
        ),
        Some(_) => r#"describe('status', () => {
    it('is successful', () => {
        expect(response.status).to.be.within(200, 299)
    })
})"#
        .to_string(),
        None => r#"describe('status', () => {
    it('equals 200', () => {
        expect(response.status).to.equal(200)
    })
})"#
        .to_string(),
    }
}

fn is_json_media_type(media_type: &str) -> bool {
    let media_type = media_type.split(';').next().unwrap_or_default().trim();
    media_type.ends_with("/json") || media_type.ends_with("+json")
}

fn object_entries(value: Option<Value>) -> impl Iterator<Item = (String, Value)> {
    match value {
        Some(Value::Object(obj)) => obj.into_iter().collect::<Vec<_>>().into_iter(),
        _ => Vec::new().into_iter(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apicize_lib::{MultipartFormItemType, StoredRequestGroup};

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

    fn variables_of(scenario: &Scenario) -> Vec<(String, String)> {
        match scenario {
            Scenario::Plain(plain) => plain
                .variables
                .as_ref()
                .unwrap()
                .iter()
                .map(|v| (v.name.clone(), v.value.clone()))
                .collect(),
            _ => panic!("expected plain scenario"),
        }
    }

    const OPENAPI_YAML: &str = r#"
openapi: 3.0.0
info:
  title: Pet Store
servers:
  - url: https://{env}.example.com/v1/
    variables:
      env:
        default: api
tags:
  - name: pets
security:
  - bearerAuth: []
paths:
  /pets/{petId}:
    parameters:
      - name: petId
        in: path
        required: true
        schema:
          type: integer
          example: 42
    get:
      tags: [pets]
      operationId: getPet
      parameters:
        - name: verbose
          in: query
          schema:
            type: boolean
        - name: X-Trace
          in: header
          required: true
          schema:
            type: string
      responses:
        200:
          description: ok
    put:
      tags: [pets]
      requestBody:
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/Pet'
      responses:
        '204':
          description: updated
  /health:
    get:
      security: []
      responses:
        2XX:
          description: ok
components:
  securitySchemes:
    bearerAuth:
      type: http
      scheme: bearer
    cookieAuth:
      type: apiKey
      in: cookie
      name: session
  schemas:
    Pet:
      type: object
      properties:
        name:
          type: string
        tags:
          type: array
          items:
            type: string
        owner:
          $ref: '#/components/schemas/Owner'
    Owner:
      type: object
      properties:
        pets:
          type: array
          items:
            $ref: '#/components/schemas/Pet'
"#;

    #[test]
    fn imports_openapi_3_yaml() {
        let import = crate::import::parse_document(OPENAPI_YAML).unwrap();
        assert_eq!(import.request_count, 3);

        // Only the bearer scheme maps to an authorization (cookie API keys are not supported)
        assert_eq!(import.authorizations.len(), 1);
        let auth_selection = selection_for_authorization(&import.authorizations[0]);
        assert_eq!(auth_selection.name, "Pet Store - bearerAuth");

        assert_eq!(
            variables_of(import.scenario.as_ref().unwrap()),
            vec![
                (
                    "baseUrl".to_string(),
                    "https://api.example.com/v1".to_string()
                ),
                ("petId".to_string(), "42".to_string()),
                ("verbose".to_string(), String::new()),
                ("X-Trace".to_string(), String::new()),
            ]
        );

        let group = group_of(import.group.as_ref().unwrap());
        assert_eq!(group.name, "Pet Store");
        assert_eq!(group.selected_authorization.id, auth_selection.id);
        let children = group.children.as_ref().unwrap();
        assert_eq!(children.len(), 2);

        let pets = group_of(&children[0]);
        assert_eq!(pets.name, "pets");
        let pet_requests = pets.children.as_ref().unwrap();

        let get_pet = request_of(&pet_requests[0]);
        assert_eq!(get_pet.name, "getPet");
        assert_eq!(get_pet.method.as_deref(), Some("GET"));
        assert_eq!(get_pet.url, "{{baseUrl}}/pets/{{petId}}");
        assert!(get_pet.selected_authorization.is_default());
        let query = get_pet.query_string_params.as_ref().unwrap();
        assert_eq!(query[0].value, "{{verbose}}");
        assert_eq!(query[0].disabled, Some(true));
        let headers = get_pet.headers.as_ref().unwrap();
        assert_eq!(headers[0].name, "X-Trace");
        assert_eq!(headers[0].disabled, None);
        assert!(get_pet.test.as_ref().unwrap().contains("to.equal(200)"));

        let put_pet = request_of(&pet_requests[1]);
        assert_eq!(put_pet.name, "PUT /pets/{petId}");
        assert!(put_pet.test.as_ref().unwrap().contains("to.equal(204)"));
        let content_type = put_pet.headers.as_ref().unwrap();
        assert_eq!(content_type[0].name, "Content-Type");
        assert_eq!(content_type[0].value, "application/json");
        match put_pet.body.as_ref().unwrap() {
            StoredRequestBody::JSON(json) => assert_eq!(
                json.data.as_ref().unwrap(),
                &json!({"name": "string", "tags": ["string"], "owner": {"pets": [null]}})
            ),
            _ => panic!("expected JSON body"),
        }

        // Untagged anonymous request turns authorization off
        let health = request_of(&children[1]);
        assert_eq!(health.url, "{{baseUrl}}/health");
        assert_eq!(health.selected_authorization.id, Selection::NO_SELECTION_ID);
        assert!(health.test.as_ref().unwrap().contains("within(200, 299)"));
    }

    #[test]
    fn imports_swagger_2_json() {
        let import = crate::import::parse_document(
            r#"{
                "swagger": "2.0",
                "info": { "title": "Legacy" },
                "host": "legacy.example.com",
                "basePath": "/api",
                "schemes": ["http"],
                "securityDefinitions": {
                    "oauth": { "type": "oauth2", "flow": "application", "tokenUrl": "https://auth.example.com/token" }
                },
                "paths": {
                    "/items": {
                        "post": {
                            "security": [{ "oauth": [] }],
                            "parameters": [
                                { "name": "item", "in": "body", "schema": { "type": "object", "properties": { "count": { "type": "integer" } } } }
                            ],
                            "responses": { "201": { "description": "created" } }
                        }
                    },
                    "/upload": {
                        "post": {
                            "security": [{ "oauth": [] }],
                            "consumes": ["multipart/form-data"],
                            "parameters": [
                                { "name": "file", "in": "formData", "type": "file" },
                                { "name": "label", "in": "formData", "type": "string", "default": "x" }
                            ],
                            "responses": { "200": { "description": "ok" } }
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            variables_of(import.scenario.as_ref().unwrap()),
            vec![(
                "baseUrl".to_string(),
                "http://legacy.example.com/api".to_string()
            )]
        );

        match &import.authorizations[0] {
            Authorization::Plain(plain) => match plain.as_ref() {
                AuthorizationPlain::OAuth2Client {
                    access_token_url, ..
                } => assert_eq!(access_token_url, "https://auth.example.com/token"),
                _ => panic!("expected OAuth2 client authorization"),
            },
            _ => panic!("expected plain authorization"),
        }

        let group = group_of(import.group.as_ref().unwrap());
        let children = group.children.as_ref().unwrap();

        let items = request_of(&children[0]);
        match items.body.as_ref().unwrap() {
            StoredRequestBody::JSON(json) => {
                assert_eq!(json.data.as_ref().unwrap(), &json!({"count": 0}))
            }
            _ => panic!("expected JSON body"),
        }

        let upload = request_of(&children[1]);
        assert!(upload.headers.is_none());
        match upload.body.as_ref().unwrap() {
            StoredRequestBody::MultipartForm { data } => {
                assert!(data[0].item_type == MultipartFormItemType::File);
                assert_eq!(data[1].value, "x");
            }
            _ => panic!("expected multipart body"),
        }
    }

    #[test]
    fn rejects_documents_that_are_not_openapi() {
        assert!(crate::import::parse_document("{ \"name\": \"value\" }").is_err());
        assert!(crate::import::parse_document(": not [valid").is_err());
        assert!(crate::import::parse_document("openapi: 3.0.0\npaths: {}\n").is_err());
    }
}
