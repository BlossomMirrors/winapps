use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Result, anyhow, bail};
use fs_err as fs;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, from_value};
use slug::slugify;

use super::command::command_name;
use super::yaml::{self, Text, field, field_text, text, truthy};

static DIR_VARIABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$(?:\{(?:GAME)?DIR\}|(?:GAME)?DIR\b)").unwrap());

#[derive(Clone, Debug)]
pub(crate) struct Installer {
    pub(crate) name: String,
    pub(crate) program_slug: String,
    pub(crate) version: String,
    pub(crate) slug: String,
    pub(crate) runner: String,
    pub(crate) description: String,
    pub(crate) script: Value,
    pub(crate) scriptdir: String,
}

#[derive(Deserialize)]
struct Document {
    name: Option<Text>,
    game_slug: Option<Text>,
    version: Option<Text>,
    slug: Option<Text>,
    runner: Option<Text>,
    description: Option<Text>,
    script: Option<Value>,
}

impl Installer {
    pub(crate) fn section(&self, key: &str) -> &Value {
        self.script.get(key).unwrap_or(&Value::Null)
    }

    pub(crate) fn program(&self) -> &Value {
        self.section("game")
    }

    pub(crate) fn files(&self) -> Vec<(String, Value)> {
        self.section("files")
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .flatten()
            .map(|(id, meta)| (id.replace('-', "_"), meta.clone()))
            .collect()
    }

    pub(crate) fn commands(&self) -> Vec<Value> {
        self.section("installer")
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn variables(&self) -> Vec<(String, String)> {
        self.section("variables")
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), text(v)))
            .collect()
    }

    pub(crate) fn requires(&self) -> Option<String> {
        field_text(&self.script, "requires")
    }

    pub(crate) fn extends(&self) -> Option<String> {
        field_text(&self.script, "extends")
    }

    pub(crate) fn arch(&self) -> Option<String> {
        field_text(self.program(), "arch")
    }

    pub(crate) fn uses_dir_variable(&self) -> bool {
        fn contains(value: &Value) -> bool {
            match value {
                Value::Object(map) => map.values().any(contains),
                Value::Array(items) => items.iter().any(contains),
                Value::String(text) => DIR_VARIABLE.is_match(text),
                _ => false,
            }
        }
        contains(&self.script)
    }

    pub(crate) fn creates_dir(&self) -> bool {
        if self.requires().is_some() || self.extends().is_some() {
            return false;
        }
        let commands = self.commands();
        if commands.is_empty() {
            return false;
        }
        let program = self.program();
        if !self.files().is_empty()
            || field(program, "gog").is_some()
            || field(program, "prefix").is_some()
        {
            return true;
        }
        commands
            .iter()
            .filter_map(|command| match command {
                Value::Object(map) => map.keys().next().map(|name| command_name(name)),
                Value::String(name) => Some(command_name(name)),
                _ => None,
            })
            .any(|name| name == "insert_disc" || name == "gogdl_setup")
            || self.uses_dir_variable()
    }

    pub(crate) fn errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if !self.script.is_object() {
            errors.push("Script must be a dictionary".to_string());
            return errors;
        }
        for (field_name, value) in [
            ("runner", &self.runner),
            ("name", &self.name),
            ("game_slug", &self.program_slug),
        ] {
            if value.is_empty() {
                errors.push(format!("Missing field '{field_name}'"));
            }
        }
        if self.requires().is_some() && self.extends().is_some() {
            errors.push("Scripts can't have both extends and requires".to_string());
        }
        errors
    }
}

pub(crate) fn unpack_dependencies(text: &str) -> Vec<Vec<String>> {
    text.split(',')
        .map(|dep| {
            dep.split('|')
                .map(str::trim)
                .filter(|option| !option.is_empty())
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .filter(|options| !options.is_empty())
        .collect()
}

pub(crate) fn looks_like_script(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_lowercase().as_str(), "yml" | "yaml" | "json"))
}

pub(crate) fn read_installers(path: &Path) -> Result<Vec<Installer>> {
    let document = yaml::load(&fs::read_to_string(path)?)?;
    let documents = match document {
        Value::Array(items) => items,
        Value::Object(mut map) if map.contains_key("results") => {
            match map.shift_remove("results") {
                Some(Value::Array(items)) => items,
                _ => Vec::new(),
            }
        }
        other => vec![other],
    };
    let scriptdir = fs::canonicalize(path)?
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    documents
        .into_iter()
        .map(|document| installer_from(document, &stem, &scriptdir))
        .collect()
}

fn installer_from(document: Value, stem: &str, scriptdir: &str) -> Result<Installer> {
    if !document.is_object() {
        bail!("the install script is not a mapping");
    }
    let wrapped = document.get("script").is_some();
    let raw = document.clone();
    let fields: Document = from_value(document)?;
    let filled = |value: Option<Text>| value.map(|text| text.0).filter(|text| !text.is_empty());
    let (script, name, program_slug, version, slug, runner) = if wrapped {
        let script = fields.script.unwrap_or_default();
        if !truthy(&script) {
            bail!("This installer doesn't have a 'script' section");
        }
        let required = |value: Option<Text>, key: &str| match value {
            Some(text) => Ok(text.0),
            None => Err(anyhow!(
                "The script was missing the '{key}' key, which is required."
            )),
        };
        (
            script,
            required(fields.name, "name")?,
            required(fields.game_slug, "game_slug")?,
            required(fields.version, "version")?,
            required(fields.slug, "slug")?,
            required(fields.runner, "runner")?,
        )
    } else {
        let name = filled(fields.name).unwrap_or_else(|| stem.to_string());
        let program_slug = filled(fields.game_slug).unwrap_or_else(|| slugify(&name));
        let runner = filled(fields.runner).unwrap_or_else(|| "wine".to_string());
        let version = filled(fields.version).unwrap_or_else(|| "Installer".to_string());
        let slug =
            filled(fields.slug).unwrap_or_else(|| format!("{program_slug}-{}", slugify(&version)));
        (raw, name, program_slug, version, slug, runner)
    };
    Ok(Installer {
        name,
        program_slug,
        version,
        slug,
        runner,
        description: filled(fields.description).unwrap_or_default(),
        script,
        scriptdir: scriptdir.to_string(),
    })
}
