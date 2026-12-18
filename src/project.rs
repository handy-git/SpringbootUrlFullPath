use crate::settings::WrapperMappings;
use crate::source::{FileAnalysis, TypeDecl, simple_type_name};
use openidea_plugin::Project;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct ResolvedField {
    pub key: String,
    pub type_name: String,
}

pub struct DtoCatalog<'a> {
    project: &'a Project,
    current: &'a FileAnalysis,
    loaded_paths: HashSet<String>,
    candidate_types: Vec<TypeDecl>,
    resolved_types: HashMap<String, Option<TypeDecl>>,
}

impl<'a> DtoCatalog<'a> {
    pub fn new(project: &'a Project, current: &'a FileAnalysis) -> Self {
        Self {
            project,
            current,
            loaded_paths: HashSet::new(),
            candidate_types: current.types.clone(),
            resolved_types: HashMap::new(),
        }
    }

    pub fn resolve_fields(
        &mut self,
        type_name: &str,
        wrappers: &WrapperMappings,
    ) -> Option<Vec<ResolvedField>> {
        self.resolve_fields_inner(type_name, wrappers, &mut HashSet::new())
    }

    fn resolve_fields_inner(
        &mut self,
        type_name: &str,
        wrappers: &WrapperMappings,
        visited: &mut HashSet<String>,
    ) -> Option<Vec<ResolvedField>> {
        let type_decl = self.resolve_type(type_name)?;
        if !visited.insert(type_decl.fqn.clone()) {
            return Some(Vec::new());
        }
        let mut fields = Vec::new();
        if let Some(super_name) = type_decl.super_name.as_deref()
            && let Some(super_fields) = self.resolve_fields_inner(super_name, wrappers, visited)
        {
            fields.extend(super_fields);
        }
        for field in &type_decl.fields {
            fields.push(ResolvedField {
                key: json_key_for(field, wrappers),
                type_name: field.type_name.clone(),
            });
        }
        let mut seen = HashSet::new();
        fields.retain(|field| seen.insert(field.key.clone()));
        Some(fields)
    }

    fn resolve_type(&mut self, type_name: &str) -> Option<TypeDecl> {
        if let Some(cached) = self.resolved_types.get(type_name) {
            return cached.clone();
        }
        let clean_name = type_name.trim().trim_end_matches('?');
        if clean_name.contains('<') || clean_name.contains('[') || clean_name.is_empty() {
            self.resolved_types.insert(type_name.to_owned(), None);
            return None;
        }
        let simple = simple_type_name(clean_name);
        let expected = self.expected_fqn(clean_name, &simple);

        let current_match = self
            .current
            .types
            .iter()
            .find(|type_decl| type_decl.simple_name() == simple && type_matches(type_decl, expected.as_deref()))
            .cloned();
        if current_match.is_some() {
            self.resolved_types.insert(type_name.to_owned(), current_match.clone());
            return current_match;
        }

        self.load_candidates(&simple);
        let mut best: Option<(usize, TypeDecl)> = None;
        for type_decl in &self.candidate_types {
            if type_decl.simple_name() != simple {
                continue;
            }
            let score = type_score(type_decl, clean_name, expected.as_deref(), self.current);
            if score == 0 {
                continue;
            }
            if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
                best = Some((score, type_decl.clone()));
            }
        }
        let resolved = best.map(|(_, type_decl)| type_decl);
        self.resolved_types.insert(type_name.to_owned(), resolved.clone());
        resolved
    }

    fn expected_fqn(&self, type_name: &str, simple: &str) -> Option<String> {
        if type_name.contains('.') {
            return Some(type_name.trim_start_matches('.').to_owned());
        }
        for import in &self.current.imports {
            if import.alias.as_deref() == Some(simple) {
                return Some(import.path.clone());
            }
            if !import.wildcard
                && import.path.rsplit('.').next().is_some_and(|name| name == simple)
            {
                return Some(import.path.clone());
            }
        }
        None
    }

    fn load_candidates(&mut self, simple: &str) {
        let mut paths = Vec::new();
        if let Ok(symbols) = self.project.symbols(simple, 50) {
            for symbol in symbols {
                if symbol.name == simple {
                    paths.push(symbol.location.path);
                }
            }
        }
        for extension in ["java", "kt"] {
            if let Ok(found) = self.project.find_files(&format!("**/{simple}.{extension}"), 50) {
                paths.extend(found);
            }
        }
        for path in paths {
            if !self.loaded_paths.insert(path.clone()) {
                continue;
            }
            let Ok(text) = self.project.read_file(&path) else {
                continue;
            };
            self.candidate_types
                .extend(FileAnalysis::analyze(&text).types);
        }
    }
}

fn type_matches(type_decl: &TypeDecl, expected: Option<&str>) -> bool {
    expected.is_none_or(|expected| {
        type_decl.fqn == expected
            || type_decl.fqn.ends_with(&format!(".{expected}"))
            || expected.ends_with(&format!(".{}", type_decl.name))
    })
}

fn type_score(
    type_decl: &TypeDecl,
    requested: &str,
    expected: Option<&str>,
    current: &FileAnalysis,
) -> usize {
    if requested.contains('.')
        && (type_decl.fqn == requested || type_decl.fqn.ends_with(&format!(".{requested}")))
    {
        return 100;
    }
    if let Some(expected) = expected
        && (type_decl.fqn == expected || type_decl.fqn.ends_with(&format!(".{expected}")))
    {
        return 90;
    }
    if type_decl.package == current.package {
        return 80;
    }
    if current
        .imports
        .iter()
        .any(|import| import.wildcard && type_decl.package == import.path)
    {
        return 70;
    }
    60
}

fn json_key_for(field: &crate::source::FieldDecl, wrappers: &WrapperMappings) -> String {
    for annotation in &field.annotations {
        if let Some(field_name) = wrappers.field_for(&annotation.name) {
            return field_name.to_owned();
        }
        if annotation.short_name() == "JsonProperty"
            && let Some(value) = annotation.attribute_strings("value").and_then(|values| values.into_iter().next())
        {
            return value;
        }
    }
    field.name.clone()
}

pub fn resolve_port(project: &Project) -> u16 {
    explicit_run_config_port(project)
        .or_else(|| active_profile_port(project))
        .unwrap_or(8080)
}

fn explicit_run_config_port(project: &Project) -> Option<u16> {
    let contents = run_config_contents(project);
    for content in contents {
        if let Some(port) = first_number_after(&content, &["--server.port=", "-Dserver.port="]) {
            return Some(port);
        }
        if let Some(port) = env_number(&content, "SERVER_PORT") {
            return Some(port);
        }
    }
    None
}

fn active_profile_port(project: &Project) -> Option<u16> {
    let profiles = active_profiles(project);
    for profile in profiles {
        for file_name in [
            format!("application-{profile}.properties"),
            format!("application-{profile}.yml"),
            format!("application-{profile}.yaml"),
        ] {
            if let Some(port) = port_from_named_file(project, &file_name) {
                return Some(port);
            }
        }
    }
    for file_name in ["application.properties", "application.yml", "application.yaml"] {
        if let Some(port) = port_from_named_file(project, file_name) {
            return Some(port);
        }
    }
    None
}

fn active_profiles(project: &Project) -> Vec<String> {
    let contents = run_config_contents(project);
    for content in contents {
        if let Some(value) = first_value_after(
            &content,
            &[
                "--spring.profiles.active=",
                "-Dspring.profiles.active=",
            ],
        ) {
            let profiles: Vec<String> = value
                .split(',')
                .map(str::trim)
                .filter(|profile| !profile.is_empty())
                .map(str::to_owned)
                .collect();
            if !profiles.is_empty() {
                return profiles;
            }
        }
        if let Some(value) = env_value(&content, "SPRING_PROFILES_ACTIVE") {
            let profiles: Vec<String> = value
                .split(',')
                .map(str::trim)
                .filter(|profile| !profile.is_empty())
                .map(str::to_owned)
                .collect();
            if !profiles.is_empty() {
                return profiles;
            }
        }
    }
    vec!["default".to_owned()]
}

fn run_config_contents(project: &Project) -> Vec<String> {
    let mut paths = Vec::new();
    for glob in [
        ".run/*.run.xml",
        ".idea/runConfigurations/**/*.xml",
        ".openidea/**/*.toml",
    ] {
        if let Ok(found) = project.find_files(glob, 64) {
            paths.extend(found);
        }
    }
    if project.exists(".idea/workspace.xml").unwrap_or(false) {
        paths.push(".idea/workspace.xml".to_owned());
    }
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .filter_map(|path| project.read_file(&path).ok())
        .collect()
}

fn port_from_named_file(project: &Project, file_name: &str) -> Option<u16> {
    let mut paths = project.find_files(&format!("**/{file_name}"), 32).unwrap_or_default();
    for direct in [
        file_name.to_owned(),
        format!("src/main/resources/{file_name}"),
    ] {
        if !paths.contains(&direct) {
            paths.push(direct);
        }
    }
    for path in paths {
        let Ok(text) = project.read_file(&path) else {
            continue;
        };
        let port = if file_name.ends_with(".properties") {
            properties_port(&text)
        } else {
            yaml_port(&text)
        };
        if port.is_some() {
            return port;
        }
    }
    None
}

fn properties_port(text: &str) -> Option<u16> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let Some((key, value)) = line.split_once('=').or_else(|| line.split_once(':')) else {
            continue;
        };
        if key.trim() == "server.port" {
            return leading_port(value.trim());
        }
    }
    None
}

fn yaml_port(text: &str) -> Option<u16> {
    let mut server_indent = None;
    for raw_line in text.lines() {
        let without_comment = raw_line.split('#').next().unwrap_or(raw_line);
        let trimmed = without_comment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();
        if let Some(server_level) = server_indent {
            if indent <= server_level {
                server_indent = None;
            } else if let Some(value) = trimmed.strip_prefix("port:") {
                if let Some(port) = leading_port(value.trim()) {
                    return Some(port);
                }
            }
        }
        if let Some(rest) = trimmed.strip_prefix("server:") {
            if rest.trim().is_empty() {
                server_indent = Some(indent);
            } else if let Some(position) = rest.find("port:") {
                if let Some(port) = leading_port(rest[position + 5..].trim_start()) {
                    return Some(port);
                }
            }
        }
        if trimmed.starts_with("server.port:") {
            if let Some(port) = leading_port(trimmed["server.port:".len()..].trim()) {
                return Some(port);
            }
        }
    }
    None
}

fn first_number_after(text: &str, markers: &[&str]) -> Option<u16> {
    for marker in markers {
        let mut offset = 0usize;
        while let Some(position) = text[offset..].find(marker) {
            let start = offset + position + marker.len();
            if let Some(port) = leading_port(text[start..].trim_start()) {
                return Some(port);
            }
            offset = start;
        }
    }
    None
}

fn first_value_after(text: &str, markers: &[&str]) -> Option<String> {
    for marker in markers {
        let mut offset = 0usize;
        while let Some(position) = text[offset..].find(marker) {
            let start = offset + position + marker.len();
            let value = take_value(&text[start..]);
            if !value.is_empty() {
                return Some(value);
            }
            offset = start;
        }
    }
    None
}

fn env_number(text: &str, name: &str) -> Option<u16> {
    env_value(text, name).and_then(|value| leading_port(&value))
}

fn env_value(text: &str, name: &str) -> Option<String> {
    let mut offset = 0usize;
    while let Some(position) = text[offset..].find(name) {
        let start = offset + position;
        let before = text[..start].chars().next_back();
        let after = text[start + name.len()..].chars().next();
        if before.is_none_or(|character| !is_value_char(character))
            && after.is_none_or(|character| !is_value_char(character))
        {
            let line_end = text[start..].find('\n').map_or(text.len(), |line| start + line);
            let line = &text[start + name.len()..line_end];
            if let Some(value) = value_from_env_line(line) {
                return Some(value);
            }
        }
        offset = start + name.len();
    }
    None
}

fn leading_port(text: &str) -> Option<u16> {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

fn take_value(text: &str) -> String {
    let value: String = text
        .trim_start()
        .trim_start_matches(['"', '\''])
        .chars()
        .take_while(|character| {
            !character.is_whitespace()
                && !matches!(character, '"' | '\'' | '<' | '>' | '&' | ';' | ')' | ']' | '}')
        })
        .collect();
    value.trim_end_matches(',').to_owned()
}

fn value_from_env_line(line: &str) -> Option<String> {
    let value = if let Some(position) = line.find("value=") {
        take_value(&line[position + "value=".len()..])
    } else {
        take_value(line.trim_start().strip_prefix('=').unwrap_or(""))
    };
    (!value.is_empty()).then_some(value)
}

fn is_value_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}
