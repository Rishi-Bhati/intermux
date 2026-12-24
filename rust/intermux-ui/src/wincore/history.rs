//! Recently routed apps, kept in `%LOCALAPPDATA%\InterMux\history.json`: most recent first, one
//! entry per app, at most 20. The same shape as the Linux edition's history.

use crate::wincore::launch::{file_name, is_absolute};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const LIMIT: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub app: String,
    pub name: String,
    #[serde(default)]
    pub iface: String,
    #[serde(default)]
    pub dns: String,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct History {
    pub items: Vec<Item>,
}

fn item_from(raw: &Value) -> Option<Item> {
    let app = raw.get("app")?.as_str().filter(|app| is_absolute(app))?;
    let text = |key: &str| {
        raw.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let name = text("name");
    Some(Item {
        app: app.to_string(),
        name: if name.is_empty() {
            file_name(app).to_string()
        } else {
            name
        },
        iface: text("iface"),
        dns: text("dns"),
    })
}

impl History {
    /// Reads the file's text; anything unreadable gives an empty history.
    pub fn parse(text: &str) -> Self {
        let Ok(Value::Array(list)) = serde_json::from_str::<Value>(text) else {
            return Self::default();
        };
        Self {
            items: list.iter().filter_map(item_from).take(LIMIT).collect(),
        }
    }

    pub fn find(&self, app: &str) -> Option<&Item> {
        self.items
            .iter()
            .find(|item| item.app.eq_ignore_ascii_case(app))
    }

    /// Puts `item` first, replacing an earlier entry for the same app.
    pub fn add(&mut self, item: Item) {
        self.items
            .retain(|old| !old.app.eq_ignore_ascii_case(&item.app));
        self.items.insert(0, item);
        self.items.truncate(LIMIT);
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.items).unwrap_or_else(|_| "[]".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(app: &str, iface: &str) -> Item {
        Item {
            app: app.into(),
            name: file_name(app).into(),
            iface: iface.into(),
            dns: String::new(),
        }
    }

    #[test]
    fn newest_first_one_per_app_and_capped() {
        let mut history = History::default();
        history.add(item(r"C:\a.exe", "Wi-Fi"));
        history.add(item(r"C:\b.exe", "Wi-Fi"));
        history.add(item(r"c:\A.EXE", "Ethernet"));
        assert_eq!(history.items.len(), 2);
        assert_eq!(history.items[0].iface, "Ethernet");
        assert_eq!(history.find(r"C:\B.exe").unwrap().app, r"C:\b.exe");
        for index in 0..30 {
            history.add(item(&format!(r"C:\app{index}.exe"), "Wi-Fi"));
        }
        assert_eq!(history.items.len(), LIMIT);
        assert_eq!(history.items[0].app, r"C:\app29.exe");
    }

    #[test]
    fn the_file_round_trips_and_bad_entries_are_dropped() {
        let mut history = History::default();
        history.add(Item {
            app: r"C:\a.exe".into(),
            name: "A".into(),
            iface: "Wi-Fi".into(),
            dns: "1.1.1.1".into(),
        });
        assert_eq!(History::parse(&history.to_json()), history);
        let text =
            r#"[{"app":"relative.exe"},{"app":"C:\\ok.exe"},5,{"name":"x"},{"app":"/usr/bin/x"}]"#;
        let parsed = History::parse(text);
        assert_eq!(parsed.items, vec![item(r"C:\ok.exe", "")]);
        assert!(History::parse("not json").items.is_empty());
        assert!(History::parse("{}").items.is_empty());
        assert!(History::parse("").items.is_empty());
    }
}
