use crate::project::{DtoCatalog, resolve_port};
use crate::settings::WrapperMappings;
use crate::source::{FileAnalysis, MappingInfo};
use openidea_plugin::Project;

#[derive(Clone, Debug)]
struct CurlParam {
    name: String,
    type_name: String,
    is_body: bool,
    wrapper_key: Option<String>,
}

pub fn generate(project: &Project, analysis: &FileAnalysis, mapping: &MappingInfo, wrappers: &WrapperMappings) -> String {
    let method = &analysis.methods[mapping.method_index];
    let params: Vec<CurlParam> = method
        .params
        .iter()
        .map(|param| {
            let wrapper_key = wrappers.field_for_annotations(&param.annotations);
            CurlParam {
                name: param.name.clone(),
                type_name: param.type_name.clone(),
                is_body: param.annotations.iter().any(|annotation| annotation.is_request_body())
                    || wrapper_key.is_some(),
                wrapper_key,
            }
        })
        .collect();
    let port = resolve_port(project);
    let url = build_url(mapping, &params, port);
    let method_name = mapping.http_method.as_str();
    if !mapping.http_method.has_body() {
        return format!("curl -X {method_name} \"{url}\"");
    }
    let body = build_request_body(project, analysis, &params, wrappers);
    format!(
        "curl -X {method_name} \"{url}\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{body}'"
    )
}

fn build_url(mapping: &MappingInfo, params: &[CurlParam], port: u16) -> String {
    let mut url = format!("http://localhost:{port}{}", mapping.curl_path());
    let mut query_params = Vec::new();
    for param in params.iter().filter(|param| !param.is_body) {
        let placeholder = format!("{{{}}}", param.name);
        if url.contains(&placeholder) {
            url = url.replace(&placeholder, "1");
        } else {
            query_params.push(format!("{}={}", param.name, "test"));
        }
    }
    if !query_params.is_empty() {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&query_params.join("&"));
    }
    url
}

fn build_request_body(
    project: &Project,
    analysis: &FileAnalysis,
    params: &[CurlParam],
    wrappers: &WrapperMappings,
) -> String {
    let mut catalog = DtoCatalog::new(project, analysis);
    let mut members = Vec::new();
    for param in params.iter().filter(|param| param.is_body) {
        let Some(fields) = catalog.resolve_fields(&param.type_name, wrappers) else {
            continue;
        };
        let key = param.wrapper_key.as_deref().unwrap_or(&param.name);
        let inner = dto_json(&fields);
        members.push(format!("  {}: {inner}", json_string(key)));
    }
    if members.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{\n{}\n}}", members.join(",\n"))
    }
}

fn dto_json(fields: &[crate::project::ResolvedField]) -> String {
    if fields.is_empty() {
        return "{}".to_owned();
    }
    let members: Vec<String> = fields
        .iter()
        .map(|field| {
            format!(
                "  {}: {}",
                json_string(&field.key),
                default_json_value(&field.type_name)
            )
        })
        .collect();
    format!("{{\n{}\n}}", members.join(",\n"))
}

fn default_json_value(type_name: &str) -> &'static str {
    let type_name = type_name.trim().trim_end_matches('?');
    match type_name {
        "String" => "\"\"",
        "Integer" | "int" | "Long" | "long" | "Int" | "Short" | "short" | "Byte" | "byte" => "0",
        "Boolean" | "boolean" | "Bool" => "false",
        _ => "null",
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}
