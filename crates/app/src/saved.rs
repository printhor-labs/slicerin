//! The settings that the user keeps under a name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use slicerin_engine::FdmSettings;

/// All settings that have a name. The host keeps them between visits.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSettings {
    /// The name of those in use, if they came from here.
    current: Option<String>,
    /// As they were written, because another version may have other settings.
    all: BTreeMap<String, Value>,
}

impl SavedSettings {
    /// The names in alphabetical order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.all.keys().map(String::as_str)
    }

    /// Whether there are settings with this name.
    pub fn has(&self, name: &str) -> bool {
        self.all.contains_key(name)
    }

    /// The name of those in use.
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// Whether these are the same as when they were saved. Settings without a name are not.
    pub fn is_saved(&self, settings: &FdmSettings) -> bool {
        let current = self.current.as_ref();
        let saved = current.and_then(|name| self.get(name)?.ok());
        saved.as_ref() == Some(settings)
    }

    /// Keeps settings under a name, in the place of those that had it. They are in use now.
    pub fn save(&mut self, name: &str, settings: &FdmSettings) {
        if let Ok(value) = serde_json::to_value(settings) {
            self.all.insert(name.to_owned(), value);
            self.current = Some(name.to_owned());
        }
    }

    /// The settings with this name, or why they cannot be read any more.
    pub fn get(&self, name: &str) -> Option<Result<FdmSettings, String>> {
        let value = self.all.get(name)?;
        let settings = serde_json::from_value(value.clone());
        Some(settings.map_err(|error| error.to_string()))
    }

    /// Those in use are these from now on, or have no name.
    pub fn use_name(&mut self, name: Option<&str>) {
        self.current = name.filter(|name| self.has(name)).map(str::to_owned);
    }

    /// Forgets settings. Those in use stay in use.
    pub fn remove(&mut self, name: &str) {
        self.all.remove(name);
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
    }

    /// The content of a file with the settings of this name.
    pub fn file(&self, name: &str) -> Option<Vec<u8>> {
        serde_json::to_vec_pretty(self.all.get(name)?).ok()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn settings_are_kept_under_names() {
        let mut saved = SavedSettings::default();
        let mut settings = FdmSettings::default();
        assert!(!saved.is_saved(&settings));
        saved.save("PLA", &settings);
        assert!(saved.is_saved(&settings));
        settings.process.walls = 5;
        assert!(!saved.is_saved(&settings));
        saved.save("Strong", &settings);
        assert_eq!(saved.names().collect::<Vec<_>>(), ["PLA", "Strong"]);

        let text = serde_json::to_string(&saved).unwrap();
        let mut read: SavedSettings = serde_json::from_str(&text).unwrap();
        assert_eq!(read, saved);
        assert_eq!(read.get("Strong").unwrap().unwrap().process.walls, 5);
        read.remove("Strong");
        assert_eq!((read.current(), read.has("Strong")), (None, false));
        read.use_name(Some("Strong"));
        assert_eq!(read.current(), None);
    }

    #[test]
    fn settings_of_another_version_are_not_lost() {
        let text = r#"{ "current": "old", "all": { "old": { "process": { "colour": 3 } } } }"#;
        let saved: SavedSettings = serde_json::from_str(text).unwrap();
        assert!(saved.get("old").unwrap().unwrap_err().contains("colour"));
        assert!(!saved.is_saved(&FdmSettings::default()));
        let file = String::from_utf8(saved.file("old").unwrap()).unwrap();
        assert!(file.contains("colour"));
    }
}
