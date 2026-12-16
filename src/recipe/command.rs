use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Error as JsonError, Map, Value, from_value};

use super::yaml::{Flag, Text, Words, text};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Command {
    Chmodx(Text),
    Execute(Execute),
    Extract(Extract),
    InputMenu(InputMenu),
    InsertDisc(InsertDisc),
    Mkdir(Text),
    #[serde(alias = "copy")]
    Merge(Transfer),
    Move(Transfer),
    Rename(Transfer),
    SubstituteVars(SubstituteVars),
    Task(Task),
    WriteFile(WriteFile),
    WriteJson(WriteJson),
    WriteConfig(WriteConfig),
    InstallOrExtract(Text),
    ExtractOrRun(ExtractOrRun),
    AutosetupGogGame(GogSetup),
    AutosetupZoomPlatform(GogSetup),
    GogdlSetup(IgnoredAny),
    AutosetupAmazon(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Execute {
    Command(String),
    Detailed(ExecuteParams),
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct ExecuteParams {
    pub(crate) file: Option<Text>,
    pub(crate) command: Option<String>,
    pub(crate) args: Text,
    pub(crate) return_code: Option<Text>,
    pub(crate) terminal: Flag,
    pub(crate) working_dir: Option<Text>,
    pub(crate) env: Map<String, Value>,
    pub(crate) include_processes: Words,
    pub(crate) exclude_processes: Words,
}

#[derive(Deserialize)]
pub(crate) struct Extract {
    pub(crate) file: Option<Text>,
    pub(crate) src: Option<Text>,
    pub(crate) dst: Option<Text>,
    pub(crate) format: Option<Text>,
    pub(crate) nomerge: Option<IgnoredAny>,
    #[serde(default)]
    pub(crate) nested: Flag,
}

#[derive(Deserialize)]
pub(crate) struct InputMenu {
    pub(crate) options: Vec<Value>,
    pub(crate) id: Option<Text>,
    #[serde(default)]
    pub(crate) preselect: Text,
}

#[derive(Deserialize)]
pub(crate) struct InsertDisc {
    pub(crate) requires: Text,
    pub(crate) message: Option<Text>,
}

#[derive(Deserialize)]
pub(crate) struct Transfer {
    pub(crate) src: Text,
    pub(crate) dst: Text,
    #[serde(default)]
    pub(crate) optional: Flag,
    #[serde(default)]
    pub(crate) remove_source: Flag,
}

#[derive(Deserialize)]
pub(crate) struct SubstituteVars {
    pub(crate) file: Text,
}

#[derive(Deserialize)]
pub(crate) struct Task {
    pub(crate) name: Text,
    pub(crate) return_code: Option<Text>,
    #[serde(flatten)]
    pub(crate) params: Map<String, Value>,
}

#[derive(Deserialize)]
pub(crate) struct WriteFile {
    pub(crate) file: Text,
    pub(crate) content: Text,
    pub(crate) mode: Option<Text>,
}

#[derive(Deserialize)]
pub(crate) struct WriteJson {
    pub(crate) file: Text,
    pub(crate) data: Value,
    pub(crate) merge: Option<Flag>,
}

#[derive(Deserialize)]
pub(crate) struct WriteConfig {
    pub(crate) file: Text,
    pub(crate) data: Option<Map<String, Value>>,
    pub(crate) section: Option<Text>,
    pub(crate) key: Option<Text>,
    pub(crate) value: Option<Value>,
    pub(crate) merge: Option<Flag>,
}

#[derive(Deserialize)]
pub(crate) struct ExtractOrRun {
    pub(crate) file: Text,
    pub(crate) dst: Option<Text>,
    pub(crate) merge_dst: Option<Text>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum GogSetup {
    File(Text),
    Detailed {
        file_id: Text,
        #[serde(default)]
        silent: Flag,
    },
}

pub(crate) fn command_name(name: &str) -> String {
    name.replace('-', "_").trim_matches('_').to_string()
}

pub(crate) fn parse(command: &Value) -> (String, Option<String>, Result<Command, JsonError>) {
    let (name, mut params) = match command {
        Value::Object(map) => map
            .iter()
            .next()
            .map(|(k, v)| (k.clone(), v.clone()))
            .unwrap_or_default(),
        Value::String(name) => (name.clone(), Value::Object(Map::new())),
        other => (other.to_string(), Value::Object(Map::new())),
    };
    let name = command_name(&name);
    let description = params
        .as_object_mut()
        .and_then(|map| map.shift_remove("description"))
        .map(|value| text(&value))
        .filter(|text| !text.is_empty());
    let mut tagged = Map::new();
    tagged.insert(name.clone(), params);
    (name, description, from_value(Value::Object(tagged)))
}
