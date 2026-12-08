// SPDX-License-Identifier: EUPL-1.2
//! Link watch: which uplink carries the traffic, a watchdog for the mobile
//! connection, and a warning when the month's data passes a limit.
//!
//! One loop (every 20 s) looks at the default routes and the modem state:
//! - **Uplink**: the default route with the lowest metric is the one in use.
//!   Every change is noted (Wi-Fi <-> LTE failover).
//! - **Watchdog** (off unless turned on): mobile data counts as down when the
//!   modem isn't connected, or when it says "connected" but nothing answers a
//!   ping sent out of the modem interface (one small ping per minute, about
//!   7 MB a month). After `after_secs` down it reconnects the LTE connection;
//!   if that didn't help after the same time again, it turns the modem's
//!   radio off and on. Then it waits `BACKOFF_SECS` before the next round. It
//!   never acts during a call, while the SIM is locked or missing, or while a
//!   manual network choice is being tried.
//! - **Data limit**: at 80 % and 100 % of the monthly limit a notification goes
//!   out (once each per month).
//!
//! Settings and the event list live in <state_dir>/linkwatch.json.

use crate::status::Status;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

const FILE: &str = "linkwatch.json";
const TICK_SECS: u64 = 20;
const PING_EVERY_SECS: u64 = 60;
const BACKOFF_SECS: u64 = 1800;
const MAX_EVENTS: usize = 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub watchdog: bool,
    /// seconds without mobile data before the first step
    pub after_secs: u64,
    /// also ping through the modem ("" = only look at the modem's state)
    pub ping_host: String,
    /// second step: radio off and on
    pub radio_cycle: bool,
    /// monthly data limit in MB, 0 = none
    pub data_limit_mb: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { watchdog: false, after_secs: 180, ping_host: "1.1.1.1".into(), radio_cycle: true, data_limit_mb: 0 }
    }
}

pub fn validate(s: &Settings) -> Result<(), String> {
    if !(60..=3600).contains(&s.after_secs) {
        return Err("wait 60-3600 s before acting".into());
    }
    let h = s.ping_host.trim();
    if h.len() > 100 || !h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c)) {
        return Err("ping target: a host name or IP address, or empty".into());
    }
    if s.data_limit_mb > 10_000_000 {
        return Err("data limit: at most 10000000 MB".into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub at: u64,
    /// uplink | down | action | up | data
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    settings: Settings,
    events: Vec<Event>,
    /// "YYYY-MM:level" of the last data warning sent
    warned: String,
}

/// What the UI shows.
#[derive(Debug, Clone, Default, Serialize)]
pub struct View {
    pub settings: Settings,
    /// interface carrying the traffic, and what it is: lte | wifi | usb | other
    pub uplink_dev: Option<String>,
    pub uplink_kind: Option<String>,
    pub uplink_since: u64,
    /// the other default routes, best first: [dev, kind]
    pub standby: Vec<(String, String)>,
    /// ok | down | acting | paused | off
    pub state: String,
    pub down_since: u64,
    pub last_ping_ok: u64,
    /// the ping has worked at least once, so a failing ping means something
    pub ping_trusted: bool,
    pub pause_reason: String,
    pub next_step_in: Option<u64>,
    pub events: Vec<Event>,
}

struct Inner {
    path: PathBuf,
    saved: Saved,
    view: View,
    dirty: bool,
}

#[derive(Clone)]
pub struct LinkWatch {
    inner: Arc<Mutex<Inner>>,
}

pub fn kind_of(dev: &str) -> &'static str {
    if dev.starts_with("wwan") || dev.starts_with("rmnet") {
        "lte"
    } else if dev.starts_with("wl") {
        "wifi"
    } else if dev.starts_with("usb") || dev.starts_with("eth") || dev.starts_with("en") || dev.starts_with("br") {
        "usb"
    } else {
        "other"
    }
}

pub fn kind_name(kind: &str) -> &'static str {
    match kind {
        "lte" => "mobile data",
        "wifi" => "Wi-Fi",
        "usb" => "USB / cable",
        _ => "another interface",
    }
}

/// Default routes from `ip -j route show default`, best (lowest metric) first.
pub fn parse_defaults(json: &str) -> Vec<(String, u64)> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut out: Vec<(String, u64)> = v
        .as_array()
        .map(|a| {
            a.iter().filter_map(|r| Some((r["dev"].as_str()?.to_string(), r["metric"].as_u64().unwrap_or(0)))).collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|r| r.1);
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// May the watchdog act at all right now? Err = why not.
pub fn may_act(
    modem_state: Option<&str>,
    failed_reason: Option<&str>,
    calls: bool,
    selecting: bool,
) -> Result<(), &'static str> {
    if calls {
        return Err("a call is up");
    }
    if selecting {
        return Err("a network choice is being tried");
    }
    match modem_state {
        None => Err("no modem"),
        Some("locked") => Err("the SIM is locked"),
        Some("failed") if failed_reason.is_some_and(|r| r.contains("sim")) => Err("no usable SIM"),
        Some("disabled") => Err("the modem is turned off"),
        _ => Ok(()),
    }
}

/// The step due after `down_for` seconds: 0 = wait, 1 = reconnect, 2 = radio off/on.
pub fn step_due(down_for: u64, after: u64, radio_cycle: bool, done: u8) -> u8 {
    if done == 0 && down_for >= after {
        1
    } else if done == 1 && radio_cycle && down_for >= 2 * after {
        2
    } else {
        0
    }
}

/// 0, 80 or 100: the warning level reached.
pub fn data_level(used: u64, limit_mb: u64) -> u8 {
    let limit = limit_mb.saturating_mul(1024 * 1024);
    if limit == 0 {
        0
    } else if used >= limit {
        100
    } else if used.saturating_mul(100) >= limit.saturating_mul(80) {
        80
    } else {
        0
    }
}

fn mb(bytes: u64) -> String {
    let m = bytes as f64 / 1048576.0;
    if m >= 1024.0 {
        format!("{:.1} GB", m / 1024.0)
    } else {
        format!("{m:.0} MB")
    }
}

fn span(secs: u64) -> String {
    if secs >= 3600 {
        format!("{} h {} min", secs / 3600, secs % 3600 / 60)
    } else if secs >= 60 {
        format!("{} min", secs / 60)
    } else {
        format!("{secs} s")
    }
}

impl LinkWatch {
    pub fn load(dir: &Path) -> LinkWatch {
        let path = dir.join(FILE);
        let saved: Saved = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let view = View {
            settings: saved.settings.clone(),
            events: saved.events.clone(),
            state: "off".into(),
            ..Default::default()
        };
        LinkWatch { inner: Arc::new(Mutex::new(Inner { path, saved, view, dirty: false })) }
    }

    pub async fn view(&self) -> View {
        self.inner.lock().await.view.clone()
    }

    pub async fn set(&self, s: Settings) -> Result<(), String> {
        validate(&s)?;
        let mut i = self.inner.lock().await;
        i.saved.settings = Settings { ping_host: s.ping_host.trim().to_string(), ..s };
        i.view.settings = i.saved.settings.clone();
        i.dirty = true;
        save(&mut i)
    }

    async fn note(&self, kind: &str, text: String) {
        eprintln!("linkwatch: {kind}: {text}");
        let mut i = self.inner.lock().await;
        i.saved.events.insert(0, Event { at: crate::cmd::now(), kind: kind.into(), text });
        i.saved.events.truncate(MAX_EVENTS);
        i.view.events = i.saved.events.clone();
        i.dirty = true;
        let _ = save(&mut i);
    }

    /// The loop. `calls` says whether a call is up, `selecting` whether a manual
    /// network choice is being tried.
    pub async fn run(
        self,
        status: Arc<RwLock<Status>>,
        ims: crate::ims::Ims,
        netsel: crate::netsel::NetSel,
        lte_conn: String,
        events: Option<crate::notify::Sender>,
    ) {
        let started = crate::cmd::now();
        let (mut last_uplink, mut uplink_since): (Option<String>, u64) = (None, started);
        let (mut down_since, mut done, mut round_end): (u64, u8, u64) = (0, 0, 0);
        let (mut last_ping, mut last_ping_ok, mut ping_trusted) = (0u64, 0u64, false);
        loop {
            tokio::time::sleep(Duration::from_secs(TICK_SECS)).await;
            let now = crate::cmd::now();
            let st = status.read().await.clone();
            let cfg = self.inner.lock().await.saved.settings.clone();
            if st.updated == 0 {
                continue; // nothing collected yet
            }

            // ---- uplink
            let routes = match crate::cmd::run("ip", &["-j", "route", "show", "default"]).await {
                Some(j) => parse_defaults(&j),
                None => Vec::new(),
            };
            let uplink = routes.first().map(|r| r.0.clone());
            if uplink != last_uplink {
                if now - started > 2 * TICK_SECS || last_uplink.is_some() {
                    let name = |d: &Option<String>| {
                        d.as_deref()
                            .map(|d| format!("{} ({d})", kind_name(kind_of(d))))
                            .unwrap_or_else(|| "no uplink".into())
                    };
                    self.note("uplink", format!("{} → {}", name(&last_uplink), name(&uplink))).await;
                }
                last_uplink = uplink.clone();
                uplink_since = now;
            }
            let lte_dev = routes.iter().find(|r| kind_of(&r.0) == "lte").map(|r| r.0.clone());

            // ---- is mobile data working?
            let modem = st.lte.state.as_deref();
            let connected = modem == Some("connected");
            if connected && !cfg.ping_host.is_empty() && cfg.watchdog && now - last_ping >= PING_EVERY_SECS {
                last_ping = now;
                if let Some(dev) = &lte_dev {
                    let ok = crate::cmd::run_any_t("ping", &["-n", "-c", "1", "-W", "5", "-I", dev, &cfg.ping_host], 8)
                        .await
                        .is_some_and(|r| r.0);
                    if ok {
                        last_ping_ok = now;
                        ping_trusted = true;
                    }
                }
            }
            // a ping that never worked says nothing (blocked target, no permission)
            let ping_bad =
                cfg.watchdog && !cfg.ping_host.is_empty() && ping_trusted && now - last_ping_ok > 3 * PING_EVERY_SECS;
            let down = !connected || ping_bad;

            // ---- watchdog
            let calls = ims.calls.lock().await.iter().any(|c| !c.ended);
            let selecting = netsel.pending.lock().await.as_ref().is_some_and(|p| p.result.is_none());
            let allowed = may_act(modem, st.lte.failed_reason.as_deref(), calls, selecting);
            let mut state = "ok";
            let mut next = None;
            if !down {
                if down_since != 0 {
                    let helped = match done {
                        1 => " after a reconnect",
                        2 => " after turning the radio off and on",
                        _ => " by itself",
                    };
                    let text = format!("Mobile data is back{helped}, it was down for {}", span(now - down_since));
                    self.note("up", text.clone()).await;
                    if let Some(tx) = &events {
                        let _ = tx.send(crate::notify::Event::Link { text });
                    }
                }
                down_since = 0;
                done = 0;
            } else {
                state = "down";
                if down_since == 0 {
                    down_since = now;
                    let why = if !connected {
                        format!("modem is {}", modem.unwrap_or("gone"))
                    } else {
                        format!("no answer from {} through the modem", cfg.ping_host)
                    };
                    self.note("down", format!("Mobile data down: {why}")).await;
                }
                if !cfg.watchdog {
                    // only watching
                } else if allowed.is_err() || now < round_end {
                    state = "paused";
                } else {
                    let for_ = now - down_since;
                    match step_due(for_, cfg.after_secs, cfg.radio_cycle, done) {
                        1 => {
                            state = "acting";
                            self.note("action", format!("Down for {}: reconnecting {lte_conn}", span(for_))).await;
                            let _ = crate::cmd::run_any_t("nmcli", &["con", "down", &lte_conn], 30).await;
                            let r = crate::cmd::run_any_t("nmcli", &["con", "up", &lte_conn], 60).await;
                            if r.as_ref().is_some_and(|r| !r.0) {
                                eprintln!("linkwatch: nmcli con up: {}", r.map(|r| r.2).unwrap_or_default().trim());
                            }
                            done = 1;
                            if !cfg.radio_cycle {
                                round_end = now + BACKOFF_SECS;
                            }
                        }
                        2 => {
                            state = "acting";
                            self.note(
                                "action",
                                format!("Still down after {}: turning the modem's radio off and on", span(for_)),
                            )
                            .await;
                            let _ = crate::cmd::run_any_t("mmcli", &["-m", "any", "--disable"], 45).await;
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            let _ = crate::cmd::run_any_t("mmcli", &["-m", "any", "--enable"], 45).await;
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            let _ = crate::cmd::run_any_t("nmcli", &["con", "up", &lte_conn], 60).await;
                            done = 2;
                            round_end = now + BACKOFF_SECS;
                        }
                        _ => {
                            let at = if done == 0 { cfg.after_secs } else { 2 * cfg.after_secs };
                            next = (done < 2 && (done == 0 || cfg.radio_cycle)).then(|| at.saturating_sub(for_));
                        }
                    }
                    if done == 2 || (done == 1 && !cfg.radio_cycle) {
                        // a new round after the pause, as long as it stays down
                        if now >= round_end {
                            done = 0;
                            down_since = now;
                        }
                    }
                }
            }

            // ---- data limit
            let used = st.usage.month_rx + st.usage.month_tx;
            let level = data_level(used, cfg.data_limit_mb);
            if level > 0 && st.usage.available {
                let (y, m, _) = crate::cmd::ymd(now);
                let mark = format!("{y:04}-{m:02}:{level}");
                let mut i = self.inner.lock().await;
                let already = i.saved.warned == mark || (level == 80 && i.saved.warned == format!("{y:04}-{m:02}:100"));
                if !already {
                    i.saved.warned = mark;
                    i.dirty = true;
                    drop(i);
                    let text =
                        format!("{} of the {} monthly data limit used", mb(used), mb(cfg.data_limit_mb * 1048576));
                    self.note("data", text.clone()).await;
                    if let Some(tx) = &events {
                        let _ = tx.send(crate::notify::Event::DataUsage { percent: level, text });
                    }
                }
            }

            let mut i = self.inner.lock().await;
            i.view.uplink_kind = uplink.as_deref().map(|d| kind_of(d).to_string());
            i.view.uplink_dev = uplink;
            i.view.uplink_since = uplink_since;
            i.view.standby = routes.iter().skip(1).map(|r| (r.0.clone(), kind_of(&r.0).to_string())).collect();
            i.view.state = if !cfg.watchdog && state != "down" { "off".into() } else { state.into() };
            i.view.down_since = down_since;
            i.view.last_ping_ok = last_ping_ok;
            i.view.ping_trusted = ping_trusted;
            i.view.pause_reason = match (&allowed, now < round_end) {
                (Err(e), _) => e.to_string(),
                (_, true) => format!("next try in {}", span(round_end - now)),
                _ => String::new(),
            };
            i.view.next_step_in = next;
        }
    }
}

fn save(i: &mut Inner) -> Result<(), String> {
    let tmp = i.path.with_extension("tmp");
    let body = serde_json::to_vec(&i.saved).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body)
        .and_then(|_| std::fs::rename(&tmp, &i.path))
        .map_err(|e| format!("{}: {e}", i.path.display()))?;
    i.dirty = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_and_kinds() {
        let j = r#"[{"dst":"default","gateway":"10.0.0.1","dev":"wwan0","protocol":"static","metric":700,"flags":[]},
                    {"dst":"default","gateway":"192.168.1.1","dev":"wlan0","protocol":"dhcp","metric":600,"flags":[]}]"#;
        assert_eq!(parse_defaults(j), vec![("wlan0".to_string(), 600), ("wwan0".to_string(), 700)]);
        assert!(parse_defaults("").is_empty() && parse_defaults("[]").is_empty());
        assert_eq!(kind_of("wwan0"), "lte");
        assert_eq!(kind_of("wlan0"), "wifi");
        assert_eq!(kind_of("usb0"), "usb");
        assert_eq!(kind_of("tailscale0"), "other");
    }

    #[test]
    fn watchdog_rules() {
        assert_eq!(step_due(100, 180, true, 0), 0);
        assert_eq!(step_due(180, 180, true, 0), 1);
        assert_eq!(step_due(300, 180, true, 1), 0);
        assert_eq!(step_due(360, 180, true, 1), 2);
        assert_eq!(step_due(9999, 180, false, 1), 0); // radio step turned off
        assert_eq!(step_due(9999, 180, true, 2), 0); // both done: wait for the next round
        assert!(may_act(Some("registered"), None, false, false).is_ok());
        assert!(may_act(Some("connected"), None, false, false).is_ok());
        assert_eq!(may_act(Some("registered"), None, true, false), Err("a call is up"));
        assert_eq!(may_act(Some("registered"), None, false, true), Err("a network choice is being tried"));
        assert_eq!(may_act(Some("locked"), None, false, false), Err("the SIM is locked"));
        assert_eq!(may_act(Some("failed"), Some("sim-missing"), false, false), Err("no usable SIM"));
        assert!(may_act(Some("failed"), Some("unknown"), false, false).is_ok());
        assert_eq!(may_act(None, None, false, false), Err("no modem"));
    }

    #[test]
    fn data_levels_and_settings() {
        let mbs = 1048576;
        assert_eq!(data_level(0, 0), 0);
        assert_eq!(data_level(799 * mbs, 1000), 0);
        assert_eq!(data_level(800 * mbs, 1000), 80);
        assert_eq!(data_level(1000 * mbs, 1000), 100);
        assert_eq!(mb(1536 * mbs), "1.5 GB");
        assert_eq!(span(3700), "1 h 1 min");
        validate(&Settings::default()).unwrap();
        assert!(!Settings::default().watchdog);
        assert!(validate(&Settings { after_secs: 10, ..Default::default() }).is_err());
        assert!(validate(&Settings { ping_host: "1.1.1.1; reboot".into(), ..Default::default() }).is_err());
        validate(&Settings { ping_host: String::new(), ..Default::default() }).unwrap();
    }

    #[tokio::test]
    async fn settings_are_kept() {
        let d = std::env::temp_dir().join(format!("dongie-linkwatch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let w = LinkWatch::load(&d);
        assert_eq!(w.view().await.state, "off");
        w.set(Settings { watchdog: true, data_limit_mb: 5000, ..Default::default() }).await.unwrap();
        w.note("uplink", "Wi-Fi (wlan0) → mobile data (wwan0)".into()).await;
        let again = LinkWatch::load(&d).view().await;
        assert!(again.settings.watchdog && again.settings.data_limit_mb == 5000);
        assert_eq!(again.events.len(), 1);
        assert!(w.set(Settings { after_secs: 5, ..Default::default() }).await.is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
