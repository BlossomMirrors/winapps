use std::path::Path;

use anyhow::{Result, anyhow};
use regashii::{Key, KeyName, Registry, Value, ValueName};

pub(crate) fn edit_user_reg(prefix: &Path, edit: impl FnOnce(&mut Registry)) -> Result<()> {
    let path = prefix.join("user.reg");
    let mut registry =
        Registry::deserialize_file(&path).map_err(|e| anyhow!("{}: {e:?}", path.display()))?;
    edit(&mut registry);
    registry
        .serialize_file(&path)
        .map_err(|e| anyhow!("{}: {e:?}", path.display()))
}

pub(crate) fn set_value(registry: &mut Registry, key: &str, name: &str, value: Value) {
    registry.insert(
        KeyName::new(key),
        Key::new().with(ValueName::named(name), value),
    );
}

pub(crate) fn remove_value(registry: &mut Registry, key: &str, name: &str) {
    let key_name = KeyName::new(key);
    if let Some(mut stored) = registry.get(&key_name).cloned() {
        stored.remove(&ValueName::named(name));
        let mut replaced = Key::replaced();
        for (value_name, value) in stored.values() {
            replaced.insert(value_name.clone(), value.clone());
        }
        registry.insert(key_name, replaced);
    }
}
