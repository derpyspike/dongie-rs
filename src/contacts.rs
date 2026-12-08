// SPDX-License-Identifier: EUPL-1.2
//! Contact names for numbers in SMS, calls and notifications.
//! Stored in <state_dir>/contacts.bin (blob.rs: compressed, checksummed, with
//! a .bak), always: contacts are entered on purpose and rarely change.
//! Number matching knows country codes (phone.rs); the SIM's country comes
//! from the status collector. The numbers are also written to
//! <state_dir>/ims-known.json for dongie-ims (voicemail for unknown callers only).

use crate::blob;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    pub number: String,
    pub name: String,
}

#[derive(Debug, Default)]
pub struct Contacts {
    pub list: Vec<Contact>,
    path: PathBuf,
    /// the SIM's country calling code ("34"), "" while unknown
    pub home_cc: String,
}

pub const KNOWN_FILE: &str = "ims-known.json";

fn digits(n: &str) -> String {
    n.chars().filter(|c| c.is_ascii_digit()).collect()
}

pub fn valid_name(n: &str) -> bool {
    let n = n.trim();
    !n.is_empty() && n.chars().count() <= 40 && !n.chars().any(char::is_control)
}

impl Contacts {
    pub fn load(state_dir: &Path) -> Contacts {
        let path = state_dir.join("contacts.bin");
        let list = blob::load(&path).unwrap_or_default();
        let c = Contacts { list, path, home_cc: String::new() };
        c.write_known();
        c
    }

    pub fn name_for(&self, number: &str) -> Option<String> {
        self.list.iter().find(|c| crate::phone::matches(&c.number, number, &self.home_cc)).map(|c| c.name.clone())
    }

    /// The SIM changed country (or became known): rewrite ims-known.json.
    pub fn set_home_cc(&mut self, cc: &str) {
        if self.home_cc != cc {
            self.home_cc = cc.into();
            self.write_known();
        }
    }

    /// <state_dir>/ims-known.json: what dongie-ims needs to tell contacts
    /// from unknown callers, matched with the same rules (known.go).
    fn write_known(&self) {
        let Some(dir) = self.path.parent() else { return };
        let body = serde_json::json!({
            "home_cc": self.home_cc,
            "numbers": self.list.iter().map(|c| c.number.as_str()).collect::<Vec<_>>(),
        });
        let p = dir.join(KNOWN_FILE);
        let tmp = p.with_extension("tmp");
        if let Err(e) = std::fs::write(&tmp, body.to_string()).and_then(|_| std::fs::rename(&tmp, &p)) {
            eprintln!("contacts: writing {}: {e}", p.display());
        }
    }

    /// Add, rename (same number) or, with an empty name, delete. Saved right away.
    pub fn set(&mut self, number: &str, name: &str) -> Result<(), String> {
        let number = number.trim();
        if !crate::sms::valid_number(number) {
            return Err("number: digits, optional leading +".into());
        }
        let name = name.trim();
        let cc = self.home_cc.as_str();
        let pos = self
            .list
            .iter()
            .position(|c| crate::phone::matches(&c.number, number, cc) || crate::phone::matches(number, &c.number, cc));
        match (name.is_empty(), pos) {
            (true, Some(i)) => {
                self.list.remove(i);
            }
            (true, None) => return Ok(()),
            (false, _) if !valid_name(name) => return Err("name: 1-40 characters".into()),
            (false, Some(i)) => {
                // keep the more complete form of the number (+34… over 6…)
                if digits(number).len() > digits(&self.list[i].number).len() {
                    self.list[i].number = number.into();
                }
                self.list[i].name = name.into();
            }
            (false, None) if self.list.len() >= MAX => return Err(format!("at most {MAX} contacts")),
            (false, None) => self.list.push(Contact { number: number.into(), name: name.into() }),
        }
        self.list.sort_by_key(|c| c.name.to_lowercase());
        blob::save(&self.path, &self.list)?;
        self.write_known();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_rename_delete_persist() {
        let d = std::env::temp_dir().join(format!("dongie-contacts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut c = Contacts::load(&d);
        c.set_home_cc("34");
        c.set("+34600112233", "Mamá").unwrap();
        c.set("+491701234567", "Anna").unwrap();
        assert_eq!(c.name_for("600 11 22 33").as_deref(), Some("Mamá"));
        c.set("600112233", "Mami").unwrap(); // same number -> rename, keeps +34
        assert_eq!(c.list.len(), 2);
        assert!(c.list.iter().any(|x| x.number == "+34600112233" && x.name == "Mami"));
        assert!(c.set("abc", "x").is_err() && c.set("+34600112233", "\u{7}").is_err());
        let known: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(d.join(KNOWN_FILE)).unwrap()).unwrap();
        assert_eq!(known["home_cc"], "34");
        assert_eq!(known["numbers"].as_array().unwrap().len(), 2);
        assert_eq!(Contacts::load(&d).name_for("+34600112233").as_deref(), Some("Mami"));
        c.set("+34600112233", "").unwrap(); // delete
        assert_eq!(Contacts::load(&d).list, vec![Contact { number: "+491701234567".into(), name: "Anna".into() }]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
