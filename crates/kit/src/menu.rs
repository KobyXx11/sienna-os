//! Menus, shared by apps (which describe them) and the desktop (which draws them).

use serde::{Deserialize, Serialize};

fn no(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuItem {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shortcut: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(skip_serializing_if = "no")]
    pub checked: bool,
    #[serde(skip_serializing_if = "no")]
    pub disabled: bool,
    #[serde(skip_serializing_if = "no")]
    pub separator: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sub: Vec<MenuItem>,
}

impl MenuItem {
    pub fn new(id: &str, label: &str) -> Self {
        Self { id: id.into(), label: label.into(), ..Default::default() }
    }
    pub fn key(id: &str, label: &str, shortcut: &str) -> Self {
        Self { shortcut: shortcut.into(), ..Self::new(id, label) }
    }
    pub fn sep() -> Self {
        Self { separator: true, ..Default::default() }
    }
    pub fn check(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
    pub fn enable(mut self, on: bool) -> Self {
        self.disabled = !on;
        self
    }
    pub fn icon(mut self, i: &str) -> Self {
        self.icon = i.into();
        self
    }
    pub fn sub(label: &str, items: Vec<MenuItem>) -> Self {
        Self { label: label.into(), sub: items, ..Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Menu {
    pub title: String,
    pub items: Vec<MenuItem>,
}

impl Menu {
    pub fn new(title: &str, items: Vec<MenuItem>) -> Self {
        Self { title: title.into(), items }
    }
    /// The usual Edit menu.
    pub fn edit() -> Self {
        Self::new(
            "Edit",
            vec![
                MenuItem::key("edit.undo", "Undo", "Ctrl+Z"),
                MenuItem::key("edit.redo", "Redo", "Ctrl+Shift+Z"),
                MenuItem::sep(),
                MenuItem::key("edit.cut", "Cut", "Ctrl+X"),
                MenuItem::key("edit.copy", "Copy", "Ctrl+C"),
                MenuItem::key("edit.paste", "Paste", "Ctrl+V"),
                MenuItem::key("edit.select-all", "Select All", "Ctrl+A"),
            ],
        )
    }
}

/// Finds the menu item whose shortcut matches, e.g. "Ctrl+Shift+N".
pub fn find_shortcut<'a>(menus: &'a [Menu], combo: &str) -> Option<&'a MenuItem> {
    fn walk<'a>(items: &'a [MenuItem], combo: &str) -> Option<&'a MenuItem> {
        items.iter().find_map(|i| {
            if !i.disabled && !i.shortcut.is_empty() && i.shortcut.eq_ignore_ascii_case(combo) {
                Some(i)
            } else {
                walk(&i.sub, combo)
            }
        })
    }
    menus.iter().find_map(|m| walk(&m.items, combo))
}
