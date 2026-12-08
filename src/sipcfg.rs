// SPDX-License-Identifier: EUPL-1.2
//! Phone apps: the settings dongie-ims' SIP server reads.
//!
//! dongie writes <state_dir>/ims-sip.json: on/off, the port and the accounts.
//! An account's password is not stored; SIP digest login only needs
//! HA1 = MD5("user:dongie:password"), so that is what the file holds. (Whoever
//! reads the file can still log in as that account, so it stays 0600.)
//! dongie-ims reads the accounts on every request; on/off and the port need
//! `POST /v1/sip/reload` and, for the port, the firewall rules.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "ims-sip.json";
pub const REALM: &str = "dongie";
pub const DEFAULT_PORT: u16 = 5060;
const MAX_ACCOUNTS: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub user: String,
    pub ha1: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub port: u16,
    pub accounts: Vec<Account>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, port: DEFAULT_PORT, accounts: Vec::new() }
    }
}

pub fn load(dir: &Path) -> Settings {
    let mut s: Settings =
        std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if s.port < 1024 {
        s.port = DEFAULT_PORT;
    }
    s
}

pub fn save(dir: &Path, s: &Settings) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let p = dir.join(FILE);
    let tmp = dir.join(".ims-sip.tmp");
    let body = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tmp);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &body))
        .and_then(|_| std::fs::rename(&tmp, &p))
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// The port to open in the firewall, when phone apps are on.
pub fn open_port(dir: &Path) -> Option<u16> {
    let s = load(dir);
    s.enabled.then_some(s.port)
}

pub fn valid_user(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 32
        && u.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        && u.as_bytes()[0].is_ascii_alphanumeric()
}

pub fn valid_port(p: u16) -> bool {
    // not the RTP range, and no privileged ports (dongie-ims refuses those too)
    p >= 1024 && !(40100..=40199).contains(&p)
}

/// Add an account or change its password.
pub fn set_account(s: &mut Settings, user: &str, password: &str) -> Result<(), String> {
    if !valid_user(user) {
        return Err("name: 1-32 of a-z, 0-9, . _ - (starting with a letter or digit)".into());
    }
    if password.len() < 10 || password.len() > 64 || !password.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("password: 10-64 characters, no spaces (the Generate button makes a good one)".into());
    }
    let ha1 = hex(&md5(format!("{user}:{REALM}:{password}").as_bytes()));
    if let Some(a) = s.accounts.iter_mut().find(|a| a.user == user) {
        a.ha1 = ha1;
    } else if s.accounts.len() >= MAX_ACCOUNTS {
        return Err(format!("at most {MAX_ACCOUNTS} accounts"));
    } else {
        s.accounts.push(Account { user: user.into(), ha1 });
    }
    Ok(())
}

pub fn remove_account(s: &mut Settings, user: &str) -> bool {
    let n = s.accounts.len();
    s.accounts.retain(|a| a.user != user);
    s.accounts.len() != n
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// MD5 (RFC 1321). Only here because SIP digest login is defined with it.
pub fn md5(msg: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14,
        20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6,
        10, 15, 21,
    ];
    let mut k = [0u32; 64];
    for (i, v) in k.iter_mut().enumerate() {
        *v = ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32;
    }
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut data = msg.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&((msg.len() as u64).wrapping_mul(8)).to_le_bytes());
    for chunk in data.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (i, v) in [a0, b0, c0, d0].iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_vectors() {
        // RFC 1321, appendix A.5
        for (msg, want) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ] {
            assert_eq!(hex(&md5(msg.as_bytes())), want, "{msg:?}");
        }
    }

    #[test]
    fn accounts() {
        let mut s = Settings::default();
        set_account(&mut s, "alice", "correct-horse-battery").unwrap();
        // what dongie-ims' test computes for the same login
        assert_eq!(s.accounts[0].ha1, hex(&md5(b"alice:dongie:correct-horse-battery")));
        let first = s.accounts[0].ha1.clone();
        set_account(&mut s, "alice", "another-password-1").unwrap();
        assert_eq!(s.accounts.len(), 1);
        assert_ne!(s.accounts[0].ha1, first);
        for (u, p) in [
            ("", "longenough1"),
            ("Alice", "longenough1"),
            ("a b", "longenough1"),
            ("-x", "longenough1"),
            ("ok", "short"),
            ("ok", "has a space in it"),
        ] {
            assert!(set_account(&mut s, u, p).is_err(), "{u:?} {p:?}");
        }
        for i in 0..7 {
            set_account(&mut s, &format!("app{i}"), "longenough1").unwrap();
        }
        assert!(set_account(&mut s, "onemore", "longenough1").is_err());
        assert!(remove_account(&mut s, "app3") && !remove_account(&mut s, "app3"));
        assert!(valid_port(5060) && !valid_port(80) && !valid_port(40150));
    }

    #[test]
    fn save_and_load() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("dongie-sipcfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(load(&d), Settings::default());
        assert_eq!(open_port(&d), None);
        let mut s = Settings { enabled: true, port: 5070, accounts: vec![] };
        set_account(&mut s, "alice", "correct-horse-battery").unwrap();
        save(&d, &s).unwrap();
        save(&d, &s).unwrap(); // overwriting works
        assert_eq!(load(&d), s);
        assert_eq!(open_port(&d), Some(5070));
        assert_eq!(std::fs::metadata(d.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&d);
    }
}
