mod curl;
mod project;
mod settings;
mod source;
mod syntax;

use crate::settings::Settings;
use crate::source::{FileAnalysis, MappingInfo};
use openidea_plugin::language_features::{
    CodeLens, Document as LanguageDocument, GutterAction, LanguageFeatures,
};
use openidea_plugin::{
    Context, Decoration, Error, Event, EventKind, Invocation, NotificationLevel, Plugin,
    register_plugin,
};
use openidea_plugin::{host, text};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const HIGHLIGHT_SET: &str = "springboot-highlight-block";
const AUTO_FILE_TIMER_PREFIX: &str = "springboot-auto-file-";
const COPY_MAPPING_URL: &str = "springboot.copy-mapping-url";
const GENERATE_CURL: &str = "springboot.generate-curl";

#[derive(Default)]
struct SpringBootUrlFullPath {
    highlighted_path: Option<String>,
}

impl SpringBootUrlFullPath {
    fn show_current_block_highlight(&mut self, data: &str, ctx: &Invocation) {
        let Some(value) = serde_json::from_str::<serde_json::Value>(data).ok() else {
            return;
        };
        if !value.get("settled").and_then(serde_json::Value::as_bool).unwrap_or(false) {
            return;
        }
        let settings = Settings::load();
        if !settings.highlight_current_block {
            self.clear_highlight();
            return;
        }
        let line = value.get("line").and_then(serde_json::Value::as_u64).unwrap_or(0) as u32;
        let column = value.get("col").and_then(serde_json::Value::as_u64).unwrap_or(0) as u32;
        let event_path = value.get("path").and_then(serde_json::Value::as_str).unwrap_or_default();
        let Some((path, source)) = self.event_document(event_path, ctx) else {
            self.clear_highlight();
            return;
        };
        let Some(byte) = text::offset(&source, openidea_plugin::Position::new(line, column)) else {
            self.clear_highlight();
            return;
        };
        let analysis = FileAnalysis::analyze(&source);
        let Some(block) = analysis.closest_code_block(byte) else {
            self.clear_highlight();
            return;
        };
        let start_line = text::position(&source, block.open).line;
        let end_line = text::position(&source, block.close).line;
        if end_line <= start_line + 1 {
            self.clear_highlight();
            return;
        }
        let decorations: Vec<Decoration> = (start_line + 1..end_line)
            .filter_map(|line| syntax::full_line_range(&source, line))
            .take(10_000)
            .map(|range| Decoration {
                range,
                style: "highlight".to_owned(),
                hover: None,
                after: None,
            })
            .collect();
        if decorations.is_empty() {
            self.clear_highlight();
            return;
        }
        if self.highlighted_path.as_deref() != Some(path.as_str()) {
            self.clear_highlight();
        }
        match host::set_decorations(&path, HIGHLIGHT_SET, &decorations) {
            Ok(()) => self.highlighted_path = Some(path),
            Err(_) => self.clear_highlight(),
        }
    }

    fn event_document(&self, event_path: &str, ctx: &Invocation) -> Option<(String, String)> {
        if let Some(editor) = ctx.editor()
            && (event_path.is_empty() || editor.path() == event_path)
        {
            return editor.document().ok().map(|document| (editor.path(), document.text));
        }
        let project = ctx.project()?;
        let path = if event_path.is_empty() { "README.md" } else { event_path };
        project.document(path).ok().map(|document| (path.to_owned(), document.text))
    }

    fn clear_highlight(&mut self) {
        if let Some(path) = self.highlighted_path.take() {
            let _ = host::set_decorations(&path, HIGHLIGHT_SET, &[]);
        }
    }

    fn schedule_auto_file_check(ctx: &Invocation) {
        if !Settings::load().auto_file {
            return;
        }
        let root = ctx
            .project()
            .and_then(|project| project.root().ok())
            .unwrap_or_default();
        let mut hasher = DefaultHasher::new();
        root.hash(&mut hasher);
        let timer_id = format!("{AUTO_FILE_TIMER_PREFIX}{:016x}", hasher.finish());
        let _ = host::schedule(&timer_id, 600);
    }

    fn setting_changed(data: &str, key: &str) -> bool {
        match serde_json::from_str::<serde_json::Value>(data) {
            Ok(serde_json::Value::Array(keys)) => keys
                .iter()
                .any(|changed| changed.as_str() == Some(key)),
            _ => true,
        }
    }

    fn maybe_open_readme(&mut self, ctx: &Invocation) {
        if !Settings::load().auto_file {
            return;
        }
        let Some(project) = ctx.project() else {
            return;
        };
        let Ok(editors) = host::open_editors() else {
            return;
        };
        if !editors.is_empty() {
            return;
        }
        let Ok(root) = project.root() else {
            return;
        };
        let project_name = std::path::Path::new(&root)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Project");
        if !project.exists("README.md").unwrap_or(false) {
            let content = format!(
                "# {project_name}\n\n该文件由 Codeman 插件自动创建并打开：\n- 仅在编辑区没有打开任何文件时触发\n- 你可以自由删除/修改\n"
            );
            if let Err(error) = project.write_file("README.md", &content) {
                match error {
                    Error::Denied(_) => host::notify(
                        NotificationLevel::Warning,
                        "Springboot URL Full Path",
                        "需要允许 project.write 权限才能自动创建 README.md",
                    ),
                    other => host::notify(
                        NotificationLevel::Error,
                        "Springboot URL Full Path",
                        &format!("创建 README.md 失败：{other}"),
                    ),
                }
                return;
            }
        }
        let absolute = std::path::Path::new(&root)
            .join("README.md")
            .to_string_lossy()
            .into_owned();
        if let Err(error) = host::open_editor(&absolute, None) {
            host::notify(
                NotificationLevel::Warning,
                "Springboot URL Full Path",
                &format!("打开 README.md 失败：{error}"),
            );
        }
    }

    fn copy_mapping_url(&self, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        let editor = ctx.editor().ok_or_else(|| Error::Invalid("no editor is focused".into()))?;
        let document = editor.document().map_err(|error| Error::Failed(error.to_string()))?;
        let analysis = FileAnalysis::analyze(&document.text);
        let mappings = analysis.mappings();
        let mapping = choose_mapping(&mappings, &document.text, arg)
            .ok_or_else(|| Error::NotFound("mapping annotation at caret".into()))?;
        let paths = mapping.display_paths(&Settings::load().prefix);
        if paths.is_empty() {
            return Err(Error::NotFound("mapping path".into()));
        }
        host::copy_to_clipboard(&paths.join("\n"))?;
        Ok(None)
    }

    fn generate_curl(&self, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        let editor = ctx.editor().ok_or_else(|| Error::Invalid("no editor is focused".into()))?;
        let project = ctx.project().ok_or_else(|| Error::Invalid("no project is open".into()))?;
        let document = editor.document().map_err(|error| Error::Failed(error.to_string()))?;
        let analysis = FileAnalysis::analyze(&document.text);
        let mappings = analysis.mappings();
        let mapping = choose_mapping(&mappings, &document.text, arg)
            .ok_or_else(|| Error::NotFound("mapping annotation on line".into()))?;
        let settings = Settings::load();
        let curl = curl::generate(&project, &analysis, mapping, &settings.wrapper_mappings);
        host::copy_to_clipboard(&curl)?;
        Ok(None)
    }

    fn select_method(&self, ctx: &Invocation, mode: SelectMode) -> Result<Option<String>, Error> {
        let editor = ctx.editor().ok_or_else(|| Error::Invalid("no editor is focused".into()))?;
        let document = editor.document().map_err(|error| Error::Failed(error.to_string()))?;
        let selections = editor.selections()?;
        let position = selections.first().map_or(Default::default(), |range| range.end);
        let byte = text::offset(&document.text, position)
            .ok_or_else(|| Error::Invalid("caret is outside the document".into()))?;
        let analysis = FileAnalysis::analyze(&document.text);
        let method = analysis
            .closest_method(byte)
            .ok_or_else(|| Error::NotFound("method at caret".into()))?;
        let range_bytes = match mode {
            SelectMode::Method => Some((method.start, method.end)),
            SelectMode::Body => method.body,
            SelectMode::BodyContent => method.body_content,
        }
        .ok_or_else(|| Error::NotFound("method body".into()))?;
        let range = syntax::range_for_bytes(&document.text, range_bytes.0, range_bytes.1);
        editor.set_selections(&[range])?;
        editor.reveal(range)?;
        Ok(None)
    }

    fn execute_resize(&self, command: &str) -> Result<Option<String>, Error> {
        host::execute_command(command, None).map(|_| None)
    }
}

#[derive(Clone, Copy)]
enum SelectMode {
    Method,
    Body,
    BodyContent,
}

impl Plugin for SpringBootUrlFullPath {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        for kind in [
            EventKind::FileClosed,
            EventKind::SettingsChanged,
            EventKind::CaretMoved,
            EventKind::EditorFocused,
        ] {
            let _ = host::subscribe(kind);
        }
        Ok(())
    }

    fn deactivate(&mut self) {
        let _ = host::clear_decorations(HIGHLIGHT_SET);
        self.highlighted_path = None;
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            COPY_MAPPING_URL => self.copy_mapping_url(ctx, arg),
            GENERATE_CURL => self.generate_curl(ctx, arg),
            "springboot.select-method" => self.select_method(ctx, SelectMode::Method),
            "springboot.select-method-body" => self.select_method(ctx, SelectMode::Body),
            "springboot.select-method-body-content" => self.select_method(ctx, SelectMode::BodyContent),
            "springboot.resize-left" => self.execute_resize("toolwindow.resizeLeft"),
            "springboot.resize-right" => self.execute_resize("toolwindow.resizeRight"),
            "springboot.resize-up" => self.execute_resize("toolwindow.resizeUp"),
            "springboot.resize-down" => self.execute_resize("toolwindow.resizeDown"),
            _ => Err(Error::NotFound(format!("command {id}"))),
        }
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        for event in events {
            match event {
                Event::EditorFocused(None) => self.maybe_open_readme(ctx),
                Event::Timer(id) if id.starts_with(AUTO_FILE_TIMER_PREFIX) => {
                    self.maybe_open_readme(ctx);
                }
                Event::Other { kind, .. } if kind == "file-closed" => {
                    Self::schedule_auto_file_check(ctx);
                }
                Event::Other { kind, data } if kind == "settings-changed" => {
                    let settings = Settings::load();
                    if Self::setting_changed(data, "gutterHighlightCurrentBlock")
                        && !settings.highlight_current_block
                    {
                        self.clear_highlight();
                    }
                    if Self::setting_changed(data, "autoFile") && settings.auto_file {
                        self.maybe_open_readme(ctx);
                    }
                }
                Event::Other { kind, data } if kind == "caret-moved" => {
                    self.show_current_block_highlight(data, ctx);
                }
                _ => {}
            }
        }
    }
}

impl LanguageFeatures for SpringBootUrlFullPath {
    fn code_lenses(&mut self, document: &LanguageDocument) -> Vec<CodeLens> {
        let analysis = FileAnalysis::analyze(&document.text);
        let prefix = Settings::load().prefix;
        analysis
            .mappings()
            .into_iter()
            .filter_map(|mapping| {
                let paths = mapping.display_paths(&prefix);
                if paths.is_empty() {
                    return None;
                }
                let line = text::position(&document.text, mapping.annotation.start).line;
                Some(CodeLens {
                    range: syntax::range_for_bytes(
                        &document.text,
                        mapping.annotation.start,
                        mapping.annotation.end,
                    ),
                    title: paths.join("---"),
                    command: COPY_MAPPING_URL.to_owned(),
                    argument: Some(format!("{}:{}", mapping.annotation.start, line)),
                })
            })
            .collect()
    }

    fn gutter_actions(&mut self, document: &LanguageDocument) -> Vec<GutterAction> {
        let analysis = FileAnalysis::analyze(&document.text);
        analysis
            .mappings()
            .into_iter()
            .map(|mapping| {
                let line = text::position(&document.text, mapping.annotation.start).line;
                GutterAction {
                    line,
                    icon: Some("icons/curl.svg".to_owned()),
                    tooltip: "Generate curl".to_owned(),
                    command: GENERATE_CURL.to_owned(),
                    argument: Some(format!("{}:{}", mapping.annotation.start, line)),
                }
            })
            .collect()
    }
}

fn choose_mapping<'a>(
    mappings: &'a [MappingInfo],
    source: &str,
    arg: Option<&str>,
) -> Option<&'a MappingInfo> {
    let (offset, line) = parse_mapping_argument(arg);
    if let Some(offset) = offset
        && let Some(mapping) = mappings.iter().find(|mapping| {
            offset >= mapping.annotation.start && offset <= mapping.annotation.end
        })
    {
        return Some(mapping);
    }
    if let Some(line) = line
        && let Some(mapping) = mappings
            .iter()
            .find(|mapping| text::position(source, mapping.annotation.start).line == line)
    {
        return Some(mapping);
    }
    mappings.first()
}

fn parse_mapping_argument(arg: Option<&str>) -> (Option<usize>, Option<u32>) {
    let Some(arg) = arg else {
        return (None, None);
    };
    let mut parts = arg.split(':');
    let offset = parts.next().and_then(|part| part.parse::<usize>().ok());
    let line = parts.next().and_then(|part| part.parse::<u32>().ok());
    (offset, line)
}

register_plugin!(SpringBootUrlFullPath, language_features);
