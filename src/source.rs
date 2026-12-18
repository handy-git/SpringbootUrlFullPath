use crate::syntax::{
    self, Annotation, Token, TokenKind, annotation_coverage, deduplicate, find_matching, parse_annotations,
    render_tokens, split_top_level_ranges, type_base_name,
};
use std::collections::{HashMap, HashSet};

const MAPPING_ANNOTATIONS: [&str; 6] = [
    "GetMapping",
    "PostMapping",
    "PutMapping",
    "DeleteMapping",
    "PatchMapping",
    "RequestMapping",
];

#[derive(Clone, Debug)]
pub struct Import {
    pub path: String,
    pub alias: Option<String>,
    pub wildcard: bool,
}

#[derive(Clone, Debug)]
pub struct FieldDecl {
    pub name: String,
    pub type_name: String,
    pub annotations: Vec<Annotation>,
}

#[derive(Clone, Debug)]
pub struct ParamDecl {
    pub name: String,
    pub type_name: String,
    pub annotations: Vec<Annotation>,
    is_property: bool,
}

#[derive(Clone, Debug)]
pub struct MethodDecl {
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub body: Option<(usize, usize)>,
    pub body_content: Option<(usize, usize)>,
    pub annotations: Vec<Annotation>,
    pub params: Vec<ParamDecl>,
    pub parent_type: Option<usize>,
    open_token: Option<usize>,
    close_token: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct TypeDecl {
    pub name: String,
    pub fqn: String,
    pub start: usize,
    pub end: usize,
    pub annotations: Vec<Annotation>,
    pub fields: Vec<FieldDecl>,
    pub super_name: Option<String>,
    pub package: String,
    pub imports: Vec<Import>,
    open_token: Option<usize>,
    close_token: Option<usize>,
    primary_params: Option<(usize, usize)>,
    keyword_token: usize,
    keyword: String,
    outer_type: Option<usize>,
}

impl TypeDecl {
    pub fn simple_name(&self) -> &str {
        self.name.rsplit('.').next().unwrap_or(&self.name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Type,
    Method,
    Code,
    Other,
}

#[derive(Clone, Debug)]
pub struct CodeBlock {
    pub open: usize,
    pub close: usize,
    pub kind: BlockKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Patch,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Patch => "PATCH",
        }
    }

    pub fn has_body(self) -> bool {
        matches!(self, Self::Post | Self::Put | Self::Patch)
    }
}

#[derive(Clone, Debug)]
pub struct MappingInfo {
    pub method_index: usize,
    pub annotation: Annotation,
    pub http_method: HttpMethod,
    pub class_paths: Vec<String>,
    pub method_paths: Vec<String>,
    pub class_curl_paths: Vec<String>,
    pub method_curl_paths: Vec<String>,
}

impl MappingInfo {
    pub fn display_paths(&self, prefix: &str) -> Vec<String> {
        build_mapping_paths(&self.class_paths, &self.method_paths, prefix)
    }

    pub fn curl_path(&self) -> String {
        build_mapping_paths(&self.class_curl_paths, &self.method_curl_paths, "")
            .into_iter()
            .next()
            .unwrap_or_else(|| "/".to_owned())
    }
}

#[derive(Clone, Debug)]
pub struct FileAnalysis {
    pub package: String,
    pub imports: Vec<Import>,
    pub types: Vec<TypeDecl>,
    pub methods: Vec<MethodDecl>,
    pub blocks: Vec<CodeBlock>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopeKind {
    Type,
    Method,
    Code,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Scope {
    kind: ScopeKind,
    type_index: Option<usize>,
}

#[derive(Clone, Debug)]
enum HeaderShape {
    Type {
        name: String,
        keyword: String,
        keyword_token: usize,
        primary_params: Option<(usize, usize)>,
        super_name: Option<String>,
    },
    Method {
        name: String,
        param_open: usize,
        param_close: usize,
    },
    Other,
}

impl FileAnalysis {
    pub fn analyze(text: &str) -> Self {
        let tokens = syntax::lex(text);
        let annotations = parse_annotations(&tokens);
        let (covered, annotation_at) = annotation_coverage(&tokens, &annotations);
        let brace_match = build_brace_match(&tokens, &covered);
        let (package, imports) = parse_file_header(text, &tokens, &covered);

        let mut types = Vec::new();
        let mut methods = Vec::new();
        let mut blocks = Vec::new();
        let mut scopes: Vec<Scope> = Vec::new();
        let mut last_boundary: Vec<Option<usize>> = vec![None];
        let mut paren_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut index = 0usize;

        while index < tokens.len() {
            if let Some(annotation_index) = annotation_at.get(index).and_then(|entry| *entry) {
                index = annotations[annotation_index].end_token + 1;
                continue;
            }
            if covered[index] {
                index += 1;
                continue;
            }
            let token = &tokens[index];
            if token.kind == TokenKind::Ident
                && token.text == "fun"
                && matches!(
                    scopes.last().map(|scope| scope.kind),
                    Some(ScopeKind::Type)
                )
                && next_uncovered(&tokens, &covered, index + 1, tokens.len()).is_some_and(|next| {
                    tokens[next].kind == TokenKind::Ident || tokens[next].is_symbol("<")
                })
            {
                reset_kotlin_method_boundary(
                    text,
                    &tokens,
                    &covered,
                    &mut last_boundary,
                    scopes.len(),
                    index,
                );
            }
            if token.is_symbol("{") {
                let depth = scopes.len();
                let boundary = last_boundary.get(depth).and_then(|entry| *entry);
                let header_start = boundary.map_or(0, |value| value + 1);
                let close_index = brace_match.get(&index).copied().unwrap_or(index);
                let parent_type = scopes.iter().rev().find_map(|scope| scope.type_index);
                let in_code = matches!(
                    scopes.last().map(|scope| scope.kind),
                    Some(ScopeKind::Method | ScopeKind::Code)
                );
                let shape = if !in_code && paren_depth == 0 && bracket_depth == 0 {
                    classify_header(&tokens, &covered, header_start, index)
                } else {
                    HeaderShape::Other
                };

                match shape {
                    HeaderShape::Type {
                        name,
                        keyword,
                        keyword_token,
                        primary_params,
                        super_name,
                    } => {
                        let relevant = annotations_in_range(&annotations, header_start, keyword_token);
                        let start = declaration_start(&tokens, &relevant, header_start, index, &covered);
                        let type_index = types.len();
                        types.push(TypeDecl {
                            name,
                            fqn: String::new(),
                            start,
                            end: tokens[close_index].end,
                            annotations: clone_annotations(&annotations, &relevant),
                            fields: Vec::new(),
                            super_name,
                            package: String::new(),
                            imports: Vec::new(),
                            open_token: Some(index),
                            close_token: Some(close_index),
                            primary_params,
                            keyword_token,
                            keyword,
                            outer_type: parent_type,
                        });
                        scopes.push(Scope { kind: ScopeKind::Type, type_index: Some(type_index) });
                        blocks.push(CodeBlock {
                            open: token.end,
                            close: tokens[close_index].start,
                            kind: BlockKind::Type,
                        });
                    }
                    HeaderShape::Method { name, param_open, param_close } => {
                        let relevant = annotations_in_range(&annotations, header_start, param_open);
                        let start = declaration_start(&tokens, &relevant, header_start, index, &covered);
                        methods.push(MethodDecl {
                            name,
                            start,
                            end: tokens[close_index].end,
                            body: Some((token.start, tokens[close_index].end)),
                            body_content: Some((token.end, tokens[close_index].start)),
                            annotations: clone_annotations(&annotations, &relevant),
                            params: parse_params(
                                &tokens,
                                param_open + 1,
                                param_close,
                                &covered,
                                &annotations,
                            ),
                            parent_type,
                            open_token: Some(index),
                            close_token: Some(close_index),
                        });
                        scopes.push(Scope { kind: ScopeKind::Method, type_index: None });
                        blocks.push(CodeBlock {
                            open: token.end,
                            close: tokens[close_index].start,
                            kind: BlockKind::Method,
                        });
                    }
                    HeaderShape::Other => {
                        let parent_kind = scopes.last().map_or(ScopeKind::Other, |scope| scope.kind);
                        let kind = if matches!(
                            parent_kind,
                            ScopeKind::Type | ScopeKind::Method | ScopeKind::Code
                        ) {
                            ScopeKind::Code
                        } else {
                            ScopeKind::Other
                        };
                        scopes.push(Scope { kind, type_index: None });
                        blocks.push(CodeBlock {
                            open: token.end,
                            close: tokens[close_index].start,
                            kind: if kind == ScopeKind::Code {
                                BlockKind::Code
                            } else {
                                BlockKind::Other
                            },
                        });
                    }
                }
                last_boundary.truncate(depth + 1);
                last_boundary.push(Some(index));
            } else if token.is_symbol("}") {
                scopes.pop();
                let depth = scopes.len();
                last_boundary.truncate(depth + 1);
                if let Some(slot) = last_boundary.get_mut(depth) {
                    *slot = Some(index);
                }
            } else if token.is_symbol(";") && paren_depth == 0 && bracket_depth == 0 {
                let depth = scopes.len();
                let boundary = last_boundary.get(depth).and_then(|entry| *entry);
                let header_start = boundary.map_or(0, |value| value + 1);
                if let HeaderShape::Method { name, param_open, param_close } =
                    classify_header(&tokens, &covered, header_start, index)
                    && !matches!(scopes.last().map(|scope| scope.kind), Some(ScopeKind::Method | ScopeKind::Code))
                {
                    let relevant = annotations_in_range(&annotations, header_start, param_open);
                    let parent_type = scopes.iter().rev().find_map(|scope| scope.type_index);
                    methods.push(MethodDecl {
                        name,
                        start: declaration_start(&tokens, &relevant, header_start, index, &covered),
                        end: token.end,
                        body: None,
                        body_content: None,
                        annotations: clone_annotations(&annotations, &relevant),
                        params: parse_params(&tokens, param_open + 1, param_close, &covered, &annotations),
                        parent_type,
                        open_token: None,
                        close_token: None,
                    });
                }
                last_boundary[depth] = Some(index);
            } else {
                update_depths(token, &mut paren_depth, &mut bracket_depth);
            }
            index += 1;
        }

        add_bodyless_types(
            text,
            &tokens,
            &covered,
            &annotations,
            &blocks,
            &mut types,
        );
        populate_type_metadata(&mut types, &package, &imports);
        populate_type_fields(
            text,
            &tokens,
            &covered,
            &annotations,
            &methods,
            &mut types,
        );
        populate_type_metadata(&mut types, &package, &imports);

        Self { package, imports, types, methods, blocks }
    }

    pub fn mappings(&self) -> Vec<MappingInfo> {
        self.methods
            .iter()
            .enumerate()
            .filter_map(|(method_index, method)| {
                let annotation = method
                    .annotations
                    .iter()
                    .find(|annotation| MAPPING_ANNOTATIONS.contains(&annotation.short_name()))?
                    .clone();
                let http_method = http_method_for(&annotation);
                let method_paths = annotation.code_lens_paths();
                let method_curl_paths = annotation.primary_paths();
                let class_annotation = method
                    .parent_type
                    .and_then(|type_index| self.types.get(type_index))
                    .and_then(|type_decl| {
                        type_decl
                            .annotations
                            .iter()
                            .find(|annotation| annotation.short_name() == "RequestMapping")
                    });
                let class_paths = class_annotation.map(Annotation::code_lens_paths).unwrap_or_default();
                let class_curl_paths = class_annotation
                    .map(Annotation::primary_paths)
                    .unwrap_or_default();
                Some(MappingInfo {
                    method_index,
                    annotation,
                    http_method,
                    class_paths,
                    method_paths,
                    class_curl_paths,
                    method_curl_paths,
                })
            })
            .collect()
    }

    pub fn closest_method(&self, byte: usize) -> Option<&MethodDecl> {
        self.methods
            .iter()
            .filter(|method| byte >= method.start && byte <= method.end)
            .min_by_key(|method| method.end.saturating_sub(method.start))
    }

    pub fn closest_code_block(&self, byte: usize) -> Option<&CodeBlock> {
        self.blocks
            .iter()
            .filter(|block| {
                matches!(block.kind, BlockKind::Method | BlockKind::Code)
                    && byte >= block.open
                    && byte <= block.close
            })
            .min_by_key(|block| block.close.saturating_sub(block.open))
    }
}

pub fn build_mapping_paths(class_paths: &[String], method_paths: &[String], prefix: &str) -> Vec<String> {
    let mut paths = Vec::new();
    if class_paths.is_empty() && method_paths.is_empty() {
        paths.push(join_prefix(prefix, "/"));
        return paths;
    }
    if class_paths.is_empty() {
        for method_path in method_paths {
            paths.push(join_prefix(prefix, &join_clean_paths("", method_path)));
        }
    } else if method_paths.is_empty() {
        for class_path in class_paths {
            paths.push(join_prefix(prefix, &join_clean_paths(class_path, "")));
        }
    } else {
        for class_path in class_paths {
            for method_path in method_paths {
                paths.push(join_prefix(prefix, &join_clean_paths(class_path, method_path)));
            }
        }
    }
    paths.retain(|path| !path.is_empty());
    deduplicate(&mut paths);
    paths
}

pub fn simple_type_name(type_name: &str) -> String {
    type_base_name(type_name)
}

fn clean_path(path: &str) -> String {
    let path = path.trim_matches('/');
    if path.is_empty() {
        String::new()
    } else {
        format!("/{path}")
    }
}

fn join_clean_paths(class_path: &str, method_path: &str) -> String {
    let path = format!("{}{}", clean_path(class_path), clean_path(method_path));
    if path.is_empty() {
        "/".to_owned()
    } else {
        path
    }
}

fn join_prefix(prefix: &str, path: &str) -> String {
    if prefix.ends_with('/') {
        format!("{prefix}{}", path.trim_start_matches('/'))
    } else {
        format!("{prefix}{path}")
    }
}

fn http_method_for(annotation: &Annotation) -> HttpMethod {
    match annotation.short_name() {
        "PostMapping" => HttpMethod::Post,
        "PutMapping" => HttpMethod::Put,
        "DeleteMapping" => HttpMethod::Delete,
        "PatchMapping" => HttpMethod::Patch,
        "RequestMapping" => {
            let method_tokens = annotation
                .attributes
                .iter()
                .find(|attribute| attribute.name == "method")
                .map(|attribute| attribute.tokens.join(" "))
                .unwrap_or_default()
                .to_uppercase();
            if method_tokens.contains("POST") {
                HttpMethod::Post
            } else if method_tokens.contains("PUT") {
                HttpMethod::Put
            } else if method_tokens.contains("DELETE") {
                HttpMethod::Delete
            } else if method_tokens.contains("PATCH") {
                HttpMethod::Patch
            } else {
                HttpMethod::Get
            }
        }
        _ => HttpMethod::Get,
    }
}

fn build_brace_match(tokens: &[Token], covered: &[bool]) -> HashMap<usize, usize> {
    let mut stack = Vec::new();
    let mut matches = HashMap::new();
    for (index, token) in tokens.iter().enumerate() {
        if covered[index] {
            continue;
        }
        if token.is_symbol("{") {
            stack.push(index);
        } else if token.is_symbol("}") && let Some(open) = stack.pop() {
            matches.insert(open, index);
        }
    }
    matches
}

fn update_depths(token: &Token, paren_depth: &mut usize, bracket_depth: &mut usize) {
    if token.is_symbol("(") {
        *paren_depth += 1;
    } else if token.is_symbol(")") {
        *paren_depth = paren_depth.saturating_sub(1);
    } else if token.is_symbol("[") {
        *bracket_depth += 1;
    } else if token.is_symbol("]") {
        *bracket_depth = bracket_depth.saturating_sub(1);
    }
}

fn classify_header(
    tokens: &[Token],
    covered: &[bool],
    header_start: usize,
    header_end: usize,
) -> HeaderShape {
    let signature: Vec<usize> = (header_start..header_end)
        .filter(|index| !covered[*index])
        .collect();
    if signature.is_empty() {
        return HeaderShape::Other;
    }

    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;
    for (position, token_index) in signature.iter().enumerate() {
        let token = &tokens[*token_index];
        match token.text.as_str() {
            "(" => paren += 1,
            ")" => paren = paren.saturating_sub(1),
            "[" => bracket += 1,
            "]" => bracket = bracket.saturating_sub(1),
            "<" => angle += 1,
            ">" => angle = angle.saturating_sub(1),
            _ => {}
        }
        if paren == 0
            && bracket == 0
            && angle == 0
            && token.kind == TokenKind::Ident
            && matches!(token.text.as_str(), "class" | "interface" | "enum" | "record" | "object")
        {
            let previous = position.checked_sub(1).map(|value| &tokens[signature[value]]);
            if previous.is_some_and(|previous| previous.is_symbol("::") || previous.is_symbol("."))
                || signature[..position].iter().any(|index| tokens[*index].is_symbol("="))
            {
                continue;
            }
            let Some(name_index) = signature.get(position + 1).copied() else {
                continue;
            };
            if tokens[name_index].kind != TokenKind::Ident {
                continue;
            }
            let primary_params = find_type_primary_params(tokens, covered, &signature, position + 1);
            let super_name = parse_super_name(tokens, &signature, position + 1, primary_params);
            return HeaderShape::Type {
                name: tokens[name_index].text.clone(),
                keyword: token.text.clone(),
                keyword_token: *token_index,
                primary_params,
                super_name,
            };
        }
    }

    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;
    let mut candidate_open = None;
    for (position, token_index) in signature.iter().enumerate() {
        let token = &tokens[*token_index];
        if token.is_symbol("(") && paren == 0 && bracket == 0 && angle == 0 {
            candidate_open = Some((position, *token_index));
            break;
        }
        match token.text.as_str() {
            "[" => bracket += 1,
            "]" => bracket = bracket.saturating_sub(1),
            "<" => angle += 1,
            ">" => angle = angle.saturating_sub(1),
            _ => {}
        }
    }
    let Some((open_position, param_open)) = candidate_open else {
        return HeaderShape::Other;
    };
    if open_position == 0 {
        return HeaderShape::Other;
    }
    let before_open = &signature[..open_position];
    if before_open.iter().any(|index| {
        tokens[*index].is_symbol("=")
            || tokens[*index].is_symbol("->")
            || tokens[*index].is_symbol("::")
    }) {
        return HeaderShape::Other;
    }
    let forbidden = [
        "new", "return", "throw", "if", "while", "for", "switch", "catch", "when", "synchronized", "else",
    ];
    if before_open
        .iter()
        .any(|index| forbidden.contains(&tokens[*index].text.as_str()))
    {
        return HeaderShape::Other;
    }
    let Some(name_index) = signature.get(open_position - 1).copied() else {
        return HeaderShape::Other;
    };
    if tokens[name_index].kind != TokenKind::Ident {
        return HeaderShape::Other;
    }
    let Some(param_close) = find_matching(tokens, param_open, covered, "(", ")") else {
        return HeaderShape::Other;
    };
    HeaderShape::Method {
        name: tokens[name_index].text.clone(),
        param_open,
        param_close,
    }
}

fn find_type_primary_params(
    tokens: &[Token],
    covered: &[bool],
    signature: &[usize],
    after_name_position: usize,
) -> Option<(usize, usize)> {
    let mut angle = 0usize;
    for token_index in signature.iter().skip(after_name_position + 1) {
        let token = &tokens[*token_index];
        if token.is_symbol("<") {
            angle += 1;
            continue;
        }
        if token.is_symbol(">") {
            angle = angle.saturating_sub(1);
            continue;
        }
        if angle == 0 && (token.is_symbol(":") || matches!(token.text.as_str(), "extends" | "implements")) {
            break;
        }
        if tokens[*token_index].is_symbol("(") {
            return find_matching(tokens, *token_index, covered, "(", ")")
                .map(|close| (*token_index, close));
        }
        if tokens[*token_index].is_symbol("{") || tokens[*token_index].is_symbol(";") {
            break;
        }
    }
    None
}

fn parse_super_name(
    tokens: &[Token],
    signature: &[usize],
    after_name_position: usize,
    primary_params: Option<(usize, usize)>,
) -> Option<String> {
    let start_after = primary_params
        .and_then(|(_, close)| signature.iter().position(|index| *index == close).map(|position| position + 1))
        .unwrap_or(after_name_position + 1);
    let mut angle = 0usize;
    let mut paren = 0usize;
    for (position, token_index) in signature.iter().enumerate().skip(start_after) {
        let token = &tokens[*token_index];
        if token.is_symbol("{") || token.is_symbol(";") {
            break;
        }
        if token.is_symbol("<") {
            angle += 1;
        } else if token.is_symbol(">") {
            angle = angle.saturating_sub(1);
        } else if token.is_symbol("(") {
            paren += 1;
        } else if token.is_symbol(")") {
            paren = paren.saturating_sub(1);
        }
        if paren == 0 && angle == 0 && (token.text == "extends" || token.is_symbol(":")) {
            let mut name = String::new();
            for next in signature.iter().skip(position + 1) {
                let token = &tokens[*next];
                if token.kind == TokenKind::Ident {
                    name.push_str(&token.text);
                } else if token.is_symbol(".") {
                    name.push('.');
                } else if token.is_symbol("<")
                    || token.is_symbol(",")
                    || token.is_symbol("(")
                    || token.is_symbol("{")
                    || token.is_symbol(";")
                    || matches!(token.text.as_str(), "implements" | "by")
                {
                    break;
                }
            }
            return (!name.is_empty()).then_some(name);
        }
    }
    None
}

fn parse_params(
    tokens: &[Token],
    start: usize,
    end: usize,
    covered: &[bool],
    annotations: &[Annotation],
) -> Vec<ParamDecl> {
    split_top_level_ranges(tokens, start, end, covered)
        .into_iter()
        .filter_map(|(segment_start, segment_end)| {
            let relevant = annotations_in_range(annotations, segment_start, segment_end);
            let indices: Vec<usize> = (segment_start..segment_end)
                .filter(|index| !covered[*index])
                .collect();
            if indices.is_empty() {
                return None;
            }
            let colon = find_top_level_symbol(tokens, &indices, ":");
            let equals = find_top_level_symbol(tokens, &indices, "=");
            let declaration_end = equals.unwrap_or(indices.len());
            let is_property = indices
                .iter()
                .take(declaration_end)
                .any(|index| matches!(tokens[*index].text.as_str(), "val" | "var"));

            if let Some(colon_position) = colon.filter(|position| *position < declaration_end) {
                let left = &indices[..colon_position];
                let right = &indices[colon_position + 1..declaration_end];
                let name = left
                    .iter()
                    .rev()
                    .find(|index| tokens[**index].kind == TokenKind::Ident)
                    .map(|index| tokens[*index].text.clone())?;
                let mut type_indices: Vec<usize> = right
                    .iter()
                    .copied()
                    .filter(|index| tokens[*index].text != "vararg")
                    .collect();
                let is_vararg = right.iter().any(|index| tokens[*index].text == "vararg");
                if is_vararg {
                    type_indices.push(usize::MAX);
                }
                let type_name = parametrized_type(tokens, &type_indices);
                return Some(ParamDecl {
                    name,
                    type_name,
                    annotations: clone_annotations(annotations, &relevant),
                    is_property,
                });
            }

            let mut declaration = indices[..declaration_end].to_vec();
            while declaration.first().is_some_and(|index| is_modifier(&tokens[*index].text)) {
                declaration.remove(0);
            }
            let name_index = declaration
                .iter()
                .rev()
                .find(|index| tokens[**index].kind == TokenKind::Ident)
                .copied()?;
            let name_position = declaration.iter().position(|index| *index == name_index)?;
            let mut type_indices: Vec<usize> = declaration[..name_position].to_vec();
            let is_vararg = type_indices
                .iter()
                .any(|index| tokens[*index].text == "vararg");
            type_indices.retain(|index| tokens[*index].text != "vararg");
            if is_vararg {
                type_indices.push(usize::MAX);
            }
            let type_name = parametrized_type(tokens, &type_indices);
            Some(ParamDecl {
                name: tokens[name_index].text.clone(),
                type_name,
                annotations: clone_annotations(annotations, &relevant),
                is_property,
            })
        })
        .collect()
}

fn parametrized_type(tokens: &[Token], indices: &[usize]) -> String {
    let mut rendered = String::new();
    for index in indices {
        if *index == usize::MAX {
            rendered.push_str("[]");
        } else {
            rendered.push_str(&render_tokens(tokens, &[*index]));
        }
    }
    rendered
}

fn find_top_level_symbol(tokens: &[Token], indices: &[usize], symbol: &str) -> Option<usize> {
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;
    for (position, token_index) in indices.iter().enumerate() {
        let token = &tokens[*token_index];
        match token.text.as_str() {
            "(" => paren += 1,
            ")" => paren = paren.saturating_sub(1),
            "[" => bracket += 1,
            "]" => bracket = bracket.saturating_sub(1),
            "<" => angle += 1,
            ">" => angle = angle.saturating_sub(1),
            _ => {}
        }
        if token.kind == TokenKind::Symbol && token.text == symbol && paren == 0 && bracket == 0 && angle == 0 {
            return Some(position);
        }
    }
    None
}

fn annotations_in_range(annotations: &[Annotation], start: usize, end: usize) -> Vec<usize> {
    annotations
        .iter()
        .enumerate()
        .filter_map(|(index, annotation)| {
            (annotation.start_token >= start && annotation.end_token < end).then_some(index)
        })
        .collect()
}

fn clone_annotations(annotations: &[Annotation], indices: &[usize]) -> Vec<Annotation> {
    indices.iter().map(|index| annotations[*index].clone()).collect()
}

fn reset_kotlin_method_boundary(
    text: &str,
    tokens: &[Token],
    covered: &[bool],
    last_boundary: &mut [Option<usize>],
    depth: usize,
    index: usize,
) {
    let Some(slot) = last_boundary.get_mut(depth) else {
        return;
    };
    let lower = slot.map_or(0, |boundary| boundary + 1);
    let mut start = index;
    while start > lower {
        let previous = start - 1;
        if can_be_kotlin_method_prefix(text, tokens, covered, lower, previous) {
            start = previous;
        } else {
            break;
        }
    }
    *slot = Some(start.saturating_sub(1));
}

fn can_be_kotlin_method_prefix(
    text: &str,
    tokens: &[Token],
    covered: &[bool],
    lower: usize,
    index: usize,
) -> bool {
    if covered[index] {
        return true;
    }
    if !is_kotlin_modifier_token(text, tokens, index) {
        return false;
    }
    if index == lower {
        return true;
    }
    let previous = &tokens[index - 1];
    if covered[index - 1]
        || previous.is_symbol("{")
        || previous.is_symbol("}")
        || previous.is_symbol(";")
        || is_kotlin_modifier_token(text, tokens, index - 1)
    {
        return true;
    }
    if !text[previous.end..tokens[index].start].contains('\n') {
        return false;
    }
    if previous.kind == TokenKind::Ident {
        return !matches!(
            previous.text.as_str(),
            "by" | "return" | "throw" | "as" | "is" | "in" | "else" | "when" | "if" | "do"
                | "try"
                | "catch"
                | "finally"
        );
    }
    if previous.kind == TokenKind::Symbol {
        return !is_expression_continuation_symbol(tokens, covered, lower, index - 1);
    }
    true
}

fn is_kotlin_modifier_token(text: &str, tokens: &[Token], index: usize) -> bool {
    let token = &tokens[index];
    token.kind == TokenKind::Ident
        && is_kotlin_modifier(&token.text)
        && text[token.start..token.end] == token.text
}

fn is_expression_continuation_symbol(
    tokens: &[Token],
    covered: &[bool],
    lower: usize,
    index: usize,
) -> bool {
    let token = &tokens[index];
    if token.text == ">" {
        return !has_matching_angle_open(tokens, covered, lower, index);
    }
    matches!(
        token.text.as_str(),
        "." | "?."
            | "::"
            | "="
            | "->"
            | "=>"
            | "=="
            | "!="
            | "<="
            | ">="
            | "<"
            | "+"
            | "-"
            | "*"
            | "/"
            | "%"
            | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "&&"
            | "||"
            | "?:"
            | ":"
            | ","
            | "("
            | "["
    )
}

fn has_matching_angle_open(
    tokens: &[Token],
    covered: &[bool],
    lower: usize,
    close_index: usize,
) -> bool {
    let mut depth = 0usize;
    for index in (lower..close_index).rev() {
        if covered[index] {
            continue;
        }
        let token = &tokens[index];
        if token.is_symbol(">") {
            depth += 1;
        } else if token.is_symbol("<") {
            if depth == 0 {
                return true;
            }
            depth -= 1;
        } else if depth == 0
            && matches!(
                token.text.as_str(),
                ";" | "{" | "}" | "&&" | "||" | "==" | "!=" | "=" | "+=" | "-=" | "*=" | "/=" | "%="
            )
        {
            break;
        }
    }
    false
}

fn declaration_start(
    tokens: &[Token],
    annotation_indices: &[usize],
    header_start: usize,
    header_end: usize,
    covered: &[bool],
) -> usize {
    let first_signature = (header_start..header_end)
        .find(|index| !covered[*index])
        .map_or(usize::MAX, |index| tokens[index].start);
    let first_annotation = annotation_indices
        .iter()
        .map(|index| tokens[*index].start)
        .min()
        .unwrap_or(usize::MAX);
    first_annotation.min(first_signature).min(tokens[header_start.min(tokens.len().saturating_sub(1))].start)
}

fn parse_file_header(text: &str, tokens: &[Token], covered: &[bool]) -> (String, Vec<Import>) {
    let mut package = String::new();
    let mut imports = Vec::new();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < tokens.len() {
        if covered[index] {
            index += 1;
            continue;
        }
        let token = &tokens[index];
        if token.is_symbol("{") {
            depth += 1;
            index += 1;
            continue;
        }
        if token.is_symbol("}") {
            depth = depth.saturating_sub(1);
            index += 1;
            continue;
        }
        if depth == 0 && token.kind == TokenKind::Ident && matches!(token.text.as_str(), "package" | "import") {
            let keyword = token.text.clone();
            let start_line = syntax::position_at(text, token.start).line;
            let mut end = index + 1;
            while end < tokens.len() {
                let current = &tokens[end];
                if current.is_symbol(";") {
                    break;
                }
                if syntax::position_at(text, current.start).line > start_line
                    && !tokens[end - 1].is_symbol(".")
                {
                    break;
                }
                end += 1;
            }
            let parts: Vec<String> = tokens[index + 1..end]
                .iter()
                .filter(|token| token.kind == TokenKind::Ident || token.is_symbol(".") || token.is_symbol("*"))
                .map(|token| token.text.clone())
                .collect();
            if keyword == "package" {
                package = parts.join("");
            } else {
                let mut parts = parts;
                if parts.first().is_some_and(|part| part == "static") {
                    parts.remove(0);
                }
                let alias_position = parts.iter().position(|part| part == "as");
                let alias = alias_position
                    .and_then(|position| parts.get(position + 1).cloned());
                if let Some(position) = alias_position {
                    parts.truncate(position);
                }
                let path = parts.join("");
                let wildcard = path.ends_with(".*");
                imports.push(Import {
                    path: path.trim_end_matches(".*").to_owned(),
                    alias,
                    wildcard,
                });
            }
            index = if end < tokens.len() && tokens[end].is_symbol(";") {
                end + 1
            } else {
                end
            };
            continue;
        }
        index += 1;
    }
    (package, imports)
}

fn add_bodyless_types(
    text: &str,
    tokens: &[Token],
    covered: &[bool],
    annotations: &[Annotation],
    blocks: &[CodeBlock],
    types: &mut Vec<TypeDecl>,
) {
    let existing_keywords: HashSet<usize> = types.iter().map(|type_decl| type_decl.keyword_token).collect();
    let type_keywords = ["class", "record", "interface", "enum", "object"];
    for index in 0..tokens.len() {
        let token = &tokens[index];
        if covered[index] || token.kind != TokenKind::Ident || !type_keywords.contains(&token.text.as_str()) {
            continue;
        }
        if existing_keywords.contains(&index)
            || index > 0 && (tokens[index - 1].is_symbol("::") || tokens[index - 1].is_symbol("."))
            || blocks
                .iter()
                .any(|block| matches!(block.kind, BlockKind::Method | BlockKind::Code) && token.start >= block.open && token.start <= block.close)
        {
            continue;
        }
        let Some(name_index) = next_uncovered(tokens, covered, index + 1, tokens.len()) else {
            continue;
        };
        if tokens[name_index].kind != TokenKind::Ident {
            continue;
        }
        let Some(open) = next_uncovered(tokens, covered, name_index + 1, tokens.len()) else {
            continue;
        };
        if !tokens[open].is_symbol("(") {
            continue;
        }
        let Some(close) = find_matching(tokens, open, covered, "(", ")") else {
            continue;
        };
        if next_uncovered(tokens, covered, close + 1, tokens.len())
            .is_some_and(|next| tokens[next].is_symbol("{"))
        {
            continue;
        }
        if tokens[..index].iter().rev().take_while(|token| {
            syntax::position_at(text, token.start).line
                == syntax::position_at(text, tokens[index].start).line
                && !token.is_symbol(";")
                && !token.is_symbol("}")
                && !token.is_symbol("{")
        })
            .any(|token| token.is_symbol("="))
        {
            continue;
        }
        let mut start_token = index;
        while start_token > 0
            && tokens[start_token - 1].kind == TokenKind::Ident
            && is_modifier(&tokens[start_token - 1].text)
        {
            start_token -= 1;
        }
        let relevant = annotations_in_range(annotations, start_token.saturating_sub(8), start_token);
        let outer_type = types.iter().enumerate().find_map(|(type_index, type_decl)| {
            let body = type_decl.open_token.zip(type_decl.close_token);
            body.and_then(|(body_open, body_close)| {
                (start_token > body_open && start_token < body_close).then_some(type_index)
            })
        });
        let close_line = syntax::position_at(text, tokens[close].start).line;
        let mut super_name = None;
        for candidate in close + 1..tokens.len() {
            let token = &tokens[candidate];
            if syntax::position_at(text, token.start).line != close_line
                || token.is_symbol(";")
                || token.is_symbol("{")
            {
                break;
            }
            if token.is_symbol(":") || token.text == "extends" {
                let mut name = String::new();
                for next in tokens[candidate + 1..].iter() {
                    if syntax::position_at(text, next.start).line != close_line
                        || next.is_symbol("<")
                        || next.is_symbol("(")
                        || next.is_symbol(",")
                        || next.is_symbol("{")
                        || next.is_symbol(";")
                        || matches!(next.text.as_str(), "implements" | "by")
                    {
                        break;
                    }
                    if next.kind == TokenKind::Ident {
                        name.push_str(&next.text);
                    } else if next.is_symbol(".") {
                        name.push('.');
                    }
                }
                if !name.is_empty() {
                    super_name = Some(name);
                }
                break;
            }
        }
        types.push(TypeDecl {
            name: tokens[name_index].text.clone(),
            fqn: String::new(),
            start: tokens[start_token].start,
            end: tokens[close].end,
            annotations: clone_annotations(annotations, &relevant),
            fields: Vec::new(),
            super_name,
            package: String::new(),
            imports: Vec::new(),
            open_token: None,
            close_token: None,
            primary_params: Some((open, close)),
            keyword_token: index,
            keyword: token.text.clone(),
            outer_type,
        });
    }
}

fn next_uncovered(tokens: &[Token], covered: &[bool], start: usize, end: usize) -> Option<usize> {
    (start..end).find(|index| !covered[*index])
}

fn populate_type_metadata(types: &mut [TypeDecl], package: &str, imports: &[Import]) {
    for index in 0..types.len() {
        let outer = types[index].outer_type;
        let name = types[index].name.clone();
        types[index].package = package.to_owned();
        types[index].imports = imports.to_vec();
        types[index].fqn = if let Some(outer_index) = outer {
            format!("{}.{}", types[outer_index].fqn, name)
        } else if package.is_empty() {
            name
        } else {
            format!("{package}.{name}")
        };
    }
}

fn populate_type_fields(
    text: &str,
    tokens: &[Token],
    covered: &[bool],
    annotations: &[Annotation],
    methods: &[MethodDecl],
    types: &mut [TypeDecl],
) {
    let declaration_opens: HashSet<usize> = types
        .iter()
        .filter_map(|type_decl| type_decl.open_token)
        .chain(methods.iter().filter_map(|method| method.open_token))
        .collect();
    let brace_match = build_brace_match(tokens, covered);
    let (_, annotation_at) = annotation_coverage(tokens, annotations);
    let mut field_sets = Vec::with_capacity(types.len());
    for type_decl in types.iter() {
        let mut fields = Vec::new();
        if let Some((open, close)) = type_decl.primary_params {
            let params = parse_params(tokens, open + 1, close, covered, annotations);
            fields.extend(params.into_iter().filter_map(|param| {
                (type_decl.keyword == "record" || param.is_property).then_some(FieldDecl {
                    name: param.name,
                    type_name: param.type_name,
                    annotations: param.annotations,
                })
            }));
        }
        if let (Some(open), Some(close)) = (type_decl.open_token, type_decl.close_token) {
            fields.extend(parse_java_fields(
                tokens,
                covered,
                annotations,
                &declaration_opens,
                &brace_match,
                &annotation_at,
                open,
                close,
            ));
            fields.extend(parse_kotlin_properties(
                text,
                tokens,
                covered,
                annotations,
                &declaration_opens,
                &brace_match,
                open,
                close,
            ));
        }
        let mut seen = HashSet::new();
        fields.retain(|field| seen.insert(field.name.clone()));
        field_sets.push(fields);
    }
    for (type_decl, fields) in types.iter_mut().zip(field_sets) {
        type_decl.fields = fields;
    }
}

fn parse_java_fields(
    tokens: &[Token],
    covered: &[bool],
    annotations: &[Annotation],
    declaration_opens: &HashSet<usize>,
    brace_match: &HashMap<usize, usize>,
    annotation_at: &[Option<usize>],
    open: usize,
    close: usize,
) -> Vec<FieldDecl> {
    let mut fields = Vec::new();
    let mut indices = Vec::new();
    let mut annotations_here = Vec::new();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;
    let mut index = open + 1;
    while index < close {
        if let Some(annotation_index) = annotation_at[index] {
            annotations_here.push(annotations[annotation_index].clone());
            index += 1;
            continue;
        }
        if covered[index] {
            index += 1;
            continue;
        }
        let token = &tokens[index];
        if token.is_symbol("{") {
            let block_close = brace_match.get(&index).copied().unwrap_or(index);
            if declaration_opens.contains(&index) {
                indices.clear();
                annotations_here.clear();
            }
            index = block_close + 1;
            continue;
        }
        match token.text.as_str() {
            "(" => paren += 1,
            ")" => paren = paren.saturating_sub(1),
            "[" => bracket += 1,
            "]" => bracket = bracket.saturating_sub(1),
            "<" => angle += 1,
            ">" => angle = angle.saturating_sub(1),
            _ => {}
        }
        if token.is_symbol(";") && paren == 0 && bracket == 0 && angle == 0 {
            if !indices.iter().any(|index| matches!(tokens[*index].text.as_str(), "val" | "var")) {
                parse_java_field_segment(tokens, &indices, &annotations_here, &mut fields);
            }
            indices.clear();
            annotations_here.clear();
        } else {
            indices.push(index);
        }
        index += 1;
    }
    fields
}

fn parse_java_field_segment(
    tokens: &[Token],
    indices: &[usize],
    annotations: &[Annotation],
    fields: &mut Vec<FieldDecl>,
) {
    if indices.is_empty() {
        return;
    }
    if !indices.iter().any(|index| tokens[*index].is_symbol("="))
        && indices.iter().any(|index| tokens[*index].is_symbol("("))
    {
        return;
    }
    let mut cleaned = indices.to_vec();
    while cleaned.first().is_some_and(|index| is_modifier(&tokens[*index].text)) {
        cleaned.remove(0);
    }
    let parts = split_index_ranges(tokens, &cleaned);
    let mut shared_type = String::new();
    for (part_index, part) in parts.into_iter().enumerate() {
        let equals = find_top_level_symbol(tokens, &part, "=").unwrap_or(part.len());
        let declaration = &part[..equals];
        let Some(name_index) = declaration
            .iter()
            .rev()
            .find(|index| tokens[**index].kind == TokenKind::Ident)
            .copied()
        else {
            continue;
        };
        let name_position = declaration.iter().position(|index| *index == name_index).unwrap_or(0);
        let type_indices = &declaration[..name_position];
        let type_name = if part_index == 0 {
            shared_type = parametrized_type(tokens, type_indices);
            shared_type.clone()
        } else {
            shared_type.clone()
        };
        if type_name.is_empty() || type_name == "return" {
            continue;
        }
        fields.push(FieldDecl {
            name: tokens[name_index].text.clone(),
            type_name,
            annotations: annotations.to_vec(),
        });
    }
}

fn split_index_ranges(tokens: &[Token], indices: &[usize]) -> Vec<Vec<usize>> {
    let mut parts = vec![Vec::new()];
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;
    for index in indices {
        let token = &tokens[*index];
        match token.text.as_str() {
            "(" => paren += 1,
            ")" => paren = paren.saturating_sub(1),
            "[" => bracket += 1,
            "]" => bracket = bracket.saturating_sub(1),
            "<" => angle += 1,
            ">" => angle = angle.saturating_sub(1),
            "," if paren == 0 && bracket == 0 && angle == 0 => {
                parts.push(Vec::new());
                continue;
            }
            _ => {}
        }
        parts.last_mut().expect("parts always contains one range").push(*index);
    }
    parts.into_iter().filter(|part| !part.is_empty()).collect()
}

fn parse_kotlin_properties(
    text: &str,
    tokens: &[Token],
    covered: &[bool],
    annotations: &[Annotation],
    declaration_opens: &HashSet<usize>,
    brace_match: &HashMap<usize, usize>,
    open: usize,
    close: usize,
) -> Vec<FieldDecl> {
    let mut fields = Vec::new();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut index = open + 1;
    while index < close {
        if covered[index] {
            index += 1;
            continue;
        }
        let token = &tokens[index];
        if token.is_symbol("{") {
            let block_close = brace_match.get(&index).copied().unwrap_or(index);
            index = block_close + 1;
            continue;
        }
        match token.text.as_str() {
            "(" => paren += 1,
            ")" => paren = paren.saturating_sub(1),
            "[" => bracket += 1,
            "]" => bracket = bracket.saturating_sub(1),
            _ => {}
        }
        if token.kind == TokenKind::Ident
            && matches!(token.text.as_str(), "val" | "var")
            && paren == 0
            && bracket == 0
            && !declaration_opens.contains(&index)
        {
            let Some(name_index) = next_uncovered(tokens, covered, index + 1, close) else {
                index += 1;
                continue;
            };
            if tokens[name_index].kind != TokenKind::Ident {
                index += 1;
                continue;
            }
            let mut type_name = String::new();
            let mut cursor = name_index + 1;
            let mut colon_seen = false;
            let mut type_indices = Vec::new();
            let name_line = syntax::position_at(text, tokens[name_index].start).line;
            let mut last_signature = name_index;
            let mut last_line = name_line;
            let mut angle = 0usize;
            let mut nested_paren = 0usize;
            while cursor < close {
                if covered[cursor] {
                    cursor += 1;
                    continue;
                }
                let current = &tokens[cursor];
                if current.is_symbol("=") || current.is_symbol(";") {
                    break;
                }
                let current_line = syntax::position_at(text, current.start).line;
                if current_line > last_line && angle == 0 && nested_paren == 0 {
                    let previous = &tokens[last_signature];
                    let previous_continues =
                        matches!(previous.text.as_str(), ":" | "." | "," | "<" | "->");
                    let current_continues =
                        matches!(current.text.as_str(), ":" | "." | "?" | "," | "->");
                    if !previous_continues && !current_continues {
                        break;
                    }
                }
                if current.is_symbol(":") && angle == 0 && nested_paren == 0 {
                    colon_seen = true;
                    last_signature = cursor;
                    last_line = current_line;
                    cursor += 1;
                    continue;
                }
                match current.text.as_str() {
                    "<" => angle += 1,
                    ">" => angle = angle.saturating_sub(1),
                    "(" => nested_paren += 1,
                    ")" => nested_paren = nested_paren.saturating_sub(1),
                    _ => {}
                }
                if colon_seen {
                    type_indices.push(cursor);
                }
                last_signature = cursor;
                last_line = current_line;
                cursor += 1;
            }
            if colon_seen {
                type_name = parametrized_type(tokens, &type_indices);
            }
            let attached = attached_annotations_before(text, tokens, annotations, covered, index);
            fields.push(FieldDecl {
                name: tokens[name_index].text.clone(),
                type_name: if type_name.is_empty() { "var".to_owned() } else { type_name },
                annotations: attached,
            });
            index = cursor;
            continue;
        }
        index += 1;
    }
    fields
}

fn attached_annotations_before(
    text: &str,
    tokens: &[Token],
    annotations: &[Annotation],
    covered: &[bool],
    target_index: usize,
) -> Vec<Annotation> {
    let mut first_signature = target_index;
    while first_signature > 0 {
        let Some(previous) = (0..first_signature).rev().find(|index| !covered[*index]) else {
            break;
        };
        if tokens[previous].kind == TokenKind::Ident && is_modifier(&tokens[previous].text) {
            first_signature = previous;
        } else {
            break;
        }
    }
    let mut anchor = tokens[first_signature].start;
    let mut anchor_token = first_signature;
    let mut attached = Vec::new();
    loop {
        let candidate = annotations
            .iter()
            .enumerate()
            .filter(|(_, annotation)| annotation.end_token < anchor_token)
            .max_by_key(|(_, annotation)| annotation.end_token);
        let Some((_, annotation)) = candidate else {
            break;
        };
        if annotation.end > anchor || !text[annotation.end..anchor].trim().is_empty() {
            break;
        }
        attached.push(annotation.clone());
        anchor = annotation.start;
        anchor_token = annotation.start_token;
    }
    attached.sort_by_key(|annotation| annotation.start);
    attached
}

fn is_modifier(word: &str) -> bool {
    matches!(
        word,
        "public"
            | "private"
            | "protected"
            | "internal"
            | "static"
            | "final"
            | "transient"
            | "volatile"
            | "abstract"
            | "synchronized"
            | "native"
            | "strictfp"
            | "default"
            | "sealed"
            | "non-sealed"
            | "lateinit"
            | "override"
            | "open"
            | "const"
            | "vararg"
            | "suspend"
            | "inline"
            | "infix"
            | "operator"
            | "tailrec"
            | "external"
            | "data"
            | "inner"
            | "enum"
            | "annotation"
            | "value"
    )
}

fn is_kotlin_modifier(word: &str) -> bool {
    matches!(
        word,
        "public"
            | "private"
            | "protected"
            | "internal"
            | "static"
            | "final"
            | "transient"
            | "volatile"
            | "abstract"
            | "synchronized"
            | "native"
            | "strictfp"
            | "default"
            | "sealed"
            | "non-sealed"
            | "override"
            | "open"
            | "suspend"
            | "expect"
            | "actual"
            | "inline"
            | "infix"
            | "operator"
            | "tailrec"
            | "external"
    )
}
