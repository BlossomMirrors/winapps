use std::sync::LazyLock;

use regex::{Captures, Regex};

static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u)\$(?:(?P<escaped>\$)|(?P<named>[_a-z][_a-z0-9]*)|\{(?P<braced>[_a-z][_a-z0-9]*)\}|(?P<invalid>))")
        .unwrap()
});
static BRACED_DASHES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\$\{)([\w-]*)(\})").unwrap());

pub(crate) struct Variables(pub(crate) Vec<(String, String)>);

impl Variables {
    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(key, _)| key.replace('-', "_") == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn substitute(&self, template: &str) -> String {
        let mut text = BRACED_DASHES
            .replace_all(template, |caps: &Captures| {
                format!("{}{}{}", &caps[1], caps[2].replace('-', "_"), &caps[3])
            })
            .into_owned();
        for (identifier, _) in &self.0 {
            if identifier.contains('-') {
                text = text.replace(
                    &format!("${identifier}"),
                    &format!("${}", identifier.replace('-', "_")),
                );
            }
        }
        if let Some(value) = self.get(&text) {
            return value.to_string();
        }
        PLACEHOLDER
            .replace_all(&text, |caps: &Captures| {
                if caps.name("escaped").is_some() {
                    return "$".to_string();
                }
                let name = caps.name("named").or_else(|| caps.name("braced"));
                match name.and_then(|name| self.get(name.as_str())) {
                    Some(value) => value.to_string(),
                    None => caps[0].to_string(),
                }
            })
            .into_owned()
    }
}
