// SPDX-License-Identifier: EUPL-1.2
//! Reticulum tab: the daemon's interfaces, edited in the UI.
//!
//! lnsd's own config (/etc/lnsd/config) holds its rpc_key and is root:lnsd
//! 0640, so dongie doesn't write it. It writes <state_dir>/lnsd-interfaces.json
//! (what the UI edits) and <state_dir>/lnsd-interfaces.conf (the rendered
//! `[interfaces]` section). lnsd's ExecStartPre helper (lnsd-setup, root)
//! replaces the `[interfaces]` section of /etc/lnsd/config with that file on
//! every start, so saving + restarting applies it. Without the files, the
//! config is left alone (hand-edited setups keep working).
//!
//! On/off: marker files like the VoWiFi switch. `lnsd-on` = dongie starts lnsd
//! when it starts itself (works while the unit isn't enabled in systemd);
//! `lnsd-off` = the unit's drop-in (ConditionPathExists=!…) keeps systemd from
//! starting it. Neither = whatever systemd does.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const JSON_FILE: &str = "lnsd-interfaces.json";
pub const CONF_FILE: &str = "lnsd-interfaces.conf";
const MAX_IFACES: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Iface {
    pub name: String,
    /// tcp_client | tcp_server | auto
    pub kind: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// tcp_client: the transport node
    #[serde(default)]
    pub host: String,
    /// tcp_client: target port; tcp_server: listen port
    #[serde(default)]
    pub port: u16,
    /// tcp_server: address to listen on (empty = all)
    #[serde(default)]
    pub listen_ip: String,
    /// auto: network devices to use, comma-separated (empty = all)
    #[serde(default)]
    pub devices: String,
    /// auto: group id (empty = the default group)
    #[serde(default)]
    pub group_id: String,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub interfaces: Vec<Iface>,
}

fn ok_chars(s: &str, extra: &str) -> bool {
    s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// Everything ends up in an INI file: no newlines, brackets, '=' or '#'.
pub fn validate(s: &Settings) -> Result<(), String> {
    if s.interfaces.len() > MAX_IFACES {
        return Err(format!("at most {MAX_IFACES} interfaces"));
    }
    let mut names = std::collections::HashSet::new();
    for i in &s.interfaces {
        let n = i.name.trim();
        if n.is_empty() || n.len() > 40 || !ok_chars(n, " _.-") {
            return Err(format!("name '{n}': 1-40 letters, digits, space, _ . -"));
        }
        if !names.insert(n.to_lowercase()) {
            return Err(format!("name '{n}' is used twice"));
        }
        match i.kind.as_str() {
            "tcp_client" => {
                let h = i.host.trim();
                if h.is_empty() || h.len() > 253 || !ok_chars(h, ".-:") {
                    return Err(format!("{n}: host name or IP address"));
                }
                if i.port == 0 {
                    return Err(format!("{n}: port 1-65535"));
                }
            }
            "tcp_server" => {
                let l = i.listen_ip.trim();
                if l.len() > 45 || !ok_chars(l, ".:") {
                    return Err(format!("{n}: listen address: an IP address, or empty for all"));
                }
                if i.port == 0 {
                    return Err(format!("{n}: port 1-65535"));
                }
            }
            "auto" => {
                if i.devices.len() > 100 || !ok_chars(i.devices.trim(), ", _.-") {
                    return Err(format!("{n}: devices: names like wlan0, comma-separated"));
                }
                if i.group_id.len() > 64 || !ok_chars(i.group_id.trim(), "_.-") {
                    return Err(format!("{n}: group id: letters, digits, _ . -"));
                }
            }
            k => return Err(format!("{n}: unknown type '{k}'")),
        }
    }
    Ok(())
}

/// The `[interfaces]` section for /etc/lnsd/config.
pub fn render(s: &Settings) -> String {
    let mut out = String::from(
        "[interfaces]\n  # written by dongie (Reticulum tab); edit there, or delete\n  # /var/lib/dongie/lnsd-interfaces.* to edit this section by hand again\n",
    );
    for i in &s.interfaces {
        out.push_str(&format!("  [[{}]]\n", i.name.trim()));
        let ty = match i.kind.as_str() {
            "tcp_client" => "TCPClientInterface",
            "tcp_server" => "TCPServerInterface",
            _ => "AutoInterface",
        };
        out.push_str(&format!("    type = {ty}\n    enabled = {}\n", if i.enabled { "yes" } else { "no" }));
        match i.kind.as_str() {
            "tcp_client" => {
                out.push_str(&format!("    target_host = {}\n    target_port = {}\n", i.host.trim(), i.port))
            }
            "tcp_server" => {
                let ip = if i.listen_ip.trim().is_empty() { "0.0.0.0" } else { i.listen_ip.trim() };
                out.push_str(&format!("    listen_ip = {ip}\n    listen_port = {}\n", i.port));
            }
            _ => {
                if !i.devices.trim().is_empty() {
                    out.push_str(&format!("    devices = {}\n", i.devices.trim()));
                }
                if !i.group_id.trim().is_empty() {
                    out.push_str(&format!("    group_id = {}\n", i.group_id.trim()));
                }
            }
        }
    }
    out
}

pub fn load(dir: &Path) -> Option<Settings> {
    serde_json::from_slice(&std::fs::read(dir.join(JSON_FILE)).ok()?).ok()
}

fn write_atomic(p: &Path, body: &[u8]) -> Result<(), String> {
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, p)).map_err(|e| format!("{}: {e}", p.display()))
}

pub fn save(dir: &Path, s: &Settings) -> Result<(), String> {
    validate(s)?;
    // .conf first: it's what lnsd-setup uses; the .json is only for the UI
    write_atomic(&dir.join(CONF_FILE), render(s).as_bytes())?;
    write_atomic(&dir.join(JSON_FILE), serde_json::to_string_pretty(s).unwrap_or_default().as_bytes())
}

/// Back to hand-editing /etc/lnsd/config.
pub fn forget(dir: &Path) -> Result<(), String> {
    for f in [CONF_FILE, JSON_FILE] {
        match std::fs::remove_file(dir.join(f)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}

// ---------------- on/off ----------------

fn marker(dir: &Path, on: bool) -> std::path::PathBuf {
    dir.join(if on { "lnsd-on" } else { "lnsd-off" })
}

pub fn choice(dir: &Path) -> &'static str {
    if marker(dir, false).exists() {
        "off"
    } else if marker(dir, true).exists() {
        "on"
    } else {
        "auto"
    }
}

pub fn set_choice(dir: &Path, on: bool) -> Result<(), String> {
    // marker first, so a reboot in between already does the right thing
    std::fs::write(marker(dir, on), b"").map_err(|e| e.to_string())?;
    match std::fs::remove_file(marker(dir, !on)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// At dongie start: honour an "on" choice even when the unit isn't enabled.
pub async fn boot(dir: std::path::PathBuf, unit: String) {
    if choice(&dir) != "on" || unit.is_empty() {
        return;
    }
    let unit = format!("{unit}.service");
    let active = crate::cmd::run("systemctl", &["is-active", &unit]).await.is_some_and(|s| s.trim() == "active");
    if !active {
        eprintln!("reticulum: turned on in the UI, starting {unit}");
        let _ = crate::cmd::run_any("systemctl", &["--no-block", "start", &unit]).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tcp(name: &str, host: &str, port: u16) -> Iface {
        Iface {
            name: name.into(),
            kind: "tcp_client".into(),
            enabled: true,
            host: host.into(),
            port,
            listen_ip: String::new(),
            devices: String::new(),
            group_id: String::new(),
        }
    }

    #[test]
    fn render_and_validate() {
        let mut auto = tcp("Hotspot LAN", "", 0);
        auto.kind = "auto".into();
        auto.devices = "wlan0".into();
        let s = Settings { interfaces: vec![tcp("transport node", "rns.example.org", 4242), auto] };
        validate(&s).unwrap();
        let r = render(&s);
        assert!(r.starts_with("[interfaces]\n"));
        assert!(r.contains("  [[transport node]]\n    type = TCPClientInterface\n    enabled = yes\n    target_host = rns.example.org\n    target_port = 4242\n"));
        assert!(r.contains("  [[Hotspot LAN]]\n    type = AutoInterface\n    enabled = yes\n    devices = wlan0\n"));

        for bad in [
            tcp("x", "evil\n[reticulum]", 1),
            tcp("x", "host = other", 1),
            tcp("a]]", "h", 1),
            tcp("", "h", 1),
            tcp("x", "h", 0),
            tcp("x", "", 1),
        ] {
            assert!(validate(&Settings { interfaces: vec![bad.clone()] }).is_err(), "{bad:?}");
        }
        assert!(validate(&Settings { interfaces: vec![tcp("a", "h", 1), tcp("A", "h", 2)] }).is_err());
        let mut srv = tcp("srv", "", 4242);
        srv.kind = "tcp_server".into();
        assert!(
            render(&Settings { interfaces: vec![srv.clone()] }).contains("listen_ip = 0.0.0.0\n    listen_port = 4242")
        );
        srv.listen_ip = "0.0.0.0; rm".into();
        assert!(validate(&Settings { interfaces: vec![srv] }).is_err());
    }

    #[test]
    fn save_load_forget_markers() {
        let d = std::env::temp_dir().join(format!("dongie-lnsdcfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let s = Settings { interfaces: vec![tcp("node", "10.0.0.1", 4242)] };
        save(&d, &s).unwrap();
        assert_eq!(load(&d), Some(s));
        assert!(std::fs::read_to_string(d.join(CONF_FILE)).unwrap().contains("target_host = 10.0.0.1"));
        forget(&d).unwrap();
        assert!(load(&d).is_none() && !d.join(CONF_FILE).exists());
        assert_eq!(choice(&d), "auto");
        set_choice(&d, true).unwrap();
        assert_eq!(choice(&d), "on");
        set_choice(&d, false).unwrap();
        assert_eq!(choice(&d), "off");
        let _ = std::fs::remove_dir_all(&d);
    }
}
