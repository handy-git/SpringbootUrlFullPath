use crate::syntax::Annotation;
use openidea_plugin::host;

#[derive(Clone, Debug)]
pub struct Settings {
    pub prefix: String,
    pub wrapper_mappings: WrapperMappings,
    pub highlight_current_block: bool,
    pub auto_file: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            prefix: String::new(),
            wrapper_mappings: WrapperMappings::default(),
            highlight_current_block: false,
            auto_file: false,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        Self {
            prefix: host::setting_string("prefix").unwrap_or_default(),
            wrapper_mappings: WrapperMappings::load(),
            highlight_current_block: host::setting_bool("gutterHighlightCurrentBlock").unwrap_or(false),
            auto_file: host::setting_bool("autoFile").unwrap_or(false),
        }
    }
}

#[derive(Clone, Debug)]
pub struct WrapperMappings {
    entries: Vec<(String, String)>,
}

impl Default for WrapperMappings {
    fn default() -> Self {
        Self {
            entries: vec![
                ("XXX".to_owned(), "_body".to_owned()),
                ("Biz".to_owned(), "bizData".to_owned()),
            ],
        }
    }
}

impl WrapperMappings {
    fn load() -> Self {
        let Some(raw) = host::setting("wrapperMappings") else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Self::default();
        };
        let Some(rows) = value.as_array() else {
            return Self::default();
        };
        let entries = rows
            .iter()
            .filter_map(|row| {
                let annotation = row.get("annotation")?.as_str()?.trim();
                let field = row.get("field")?.as_str()?.trim();
                (!annotation.is_empty() && !field.is_empty()).then(|| (annotation.to_owned(), field.to_owned()))
            })
            .collect();
        Self { entries }
    }

    pub fn field_for(&self, annotation: &str) -> Option<&str> {
        let short = annotation.rsplit('.').next().unwrap_or(annotation);
        self.entries.iter().find_map(|(configured, field)| {
            (configured == annotation || configured == short).then_some(field.as_str())
        })
    }

    pub fn field_for_annotations(&self, annotations: &[Annotation]) -> Option<String> {
        annotations.iter().find_map(|annotation| {
            self.field_for(&annotation.name).map(str::to_owned)
        })
    }
}
