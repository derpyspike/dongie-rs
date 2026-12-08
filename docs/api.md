# API

All responses are JSON. Errors look like `{"error": "…"}`.

**Open port (8041, no login):**

| Method + path | |
|---|---|
| `GET /` | endpoint list + version |
| `GET /api/status` | full status, guest view |
| `GET /api/history?range=SECS&points=N` | bucketed history (range 60–86400 s, 10–600 points) + band times |
| `GET /api/messages` | SMS in RAM, newest first (`api_allow_sms`) |
| `POST /api/messages` `{"to":"+34…","text":"…"}` | send an SMS, returns `202 {"id":…}`; state follows in `GET` (`api_allow_sms`) |
| `GET /api/calls` | Wi-Fi calling call log from dongie-ims, newest first (`api_allow_sms`, contains numbers) |

```bash
curl -s http://mystick:8041/api/status | jq .lte.rsrp
curl -s -X POST http://mystick:8041/api/messages -H 'Content-Type: application/json' \
     -d '{"to":"+34600000000","text":"Hola desde dongie"}'
```

**Web port (8040, session cookie; POST/DELETE need `X-Dongie: 1`):**
`/api/me`, `/api/login`, `/api/logout`, `/api/status`, `/api/history`, `/api/net`,
`/api/messages` (+ `/read`, `/{id}`), `/api/network` (+ `/select` `{"network": "21401" | ""}`), `/api/calls` (+ `/{id}/reject`, `/{id}/answer` `{"sdp"}`, `/{id}/hangup`, `/{id}/dtmf` `{"digits"}`, `/dial` `{"to","sdp"}`), `/api/action/{hotspot-on|hotspot-off|lte-reconnect|reboot}`,
`/api/wifi/{hotspot,scan,connect,activate,forget}`, `/api/wireguard/{import,action}`, `/api/wireguard/config/{name}` (GET: interface + peers, keys only as "set"; POST `{listen_port, mtu, addresses[], private_key?: null|"generate"|key, peers[{public_key, endpoint, allowed_ips[], keepalive, psk?: null|""|key}]}`, re-activates an active tunnel), `/api/wireguard/create` (`{name, …same}`, own key pair unless given); peers take an optional `name`, stored in the connection's NetworkManager user data (`dongie.peer-name.<hex key>`),
`/api/mesh` (muxtastic's node, apps, heard nodes; messages, positions and addresses admin-only), `/api/mesh/config` (admin; GET, POST `{node_host, node_port, allow_admin_from[], retention_days}` → muxtastic.toml, restarts muxtastic), `/api/mesh/service` (admin; `{"action": "start"|"stop"|"restart"}`), `/api/update` (installed/latest version; guests only `{current, latest, newer}`), `/api/update/check` (admin, POST: ask GitHub now), `/api/update/apply` (admin, POST: download, verify, install through `dongie-update.service`), `/api/reticulum/config` (admin; GET `{settings, choice, active, enabled_at_boot}`, `settings` null while /etc/lnsd/config is edited by hand; POST `{interfaces: [{name, kind: tcp_client|tcp_server|auto, enabled, host, port, listen_ip, devices, group_id}]}` or `{forget: true}`: writes `<state_dir>/lnsd-interfaces.{json,conf}`, which lnsd-setup puts into /etc/lnsd/config at lnsd's next start, and restarts a running lnsd), `/api/reticulum/service` (admin, POST `{"action": "start"|"stop"}`, remembered across reboots with the `lnsd-on`/`lnsd-off` markers), `/api/nettest`, `/api/settings` (GET; POST `{"changes":{key: value | null}}`, admin; restarts dongie), `/api/settings/confirm`, `/api/contacts` (GET → `{contacts, home_cc}`, the SIM's country calling code used for matching; POST `{"number","name"}`, empty name deletes; every change also rewrites `<state_dir>/ims-known.json` for dongie-ims), `/api/linkwatch` (GET `{settings, uplink_dev, uplink_kind: lte|wifi|usb|other, uplink_since, standby, state: ok|down|acting|paused|off, down_since, last_ping_ok, ping_trusted, pause_reason, next_step_in, events}`; guests get no events and no ping target; POST `{watchdog, after_secs, ping_host, radio_cycle, data_limit_mb}`, admin: the mobile-data watchdog and the monthly data limit, kept in `<state_dir>/linkwatch.json`), `/api/ims/sip` (admin; GET `{config: {enabled, port, accounts[]}, status, realm}`, `status` from dongie-ims: `{listening, port, error, apps: [{user, agent, addr, transport, expires}], call, call_user}`; POST `{enabled, port}`: writes `<state_dir>/ims-sip.json` for dongie-ims' SIP server and reloads the firewall rules), `/api/ims/sip/account` (admin, POST `{user, password}`: add an account or set a new password; only the SIP digest hash is stored), `/api/ims/sip/account/{user}` (admin, DELETE), `/api/ims/voicemail` (admin: recordings, settings, greeting file), `/api/ims/voicemail/config` (admin, POST `{mode: off|delay|now, delay_secs, greeting: none|beep|modem|fax|file, max_secs, unknown_only}`; `unknown_only` leaves calls from contacts to the carrier's voicemail), `/api/ims/voicemail/{id}[.wav]` (admin: GET the recording, DELETE), `/api/ims/greeting` (admin: GET/POST/DELETE your own greeting WAV), `/api/ims/greeting/{modem|fax}` (admin: preview of the built-in greetings), `/api/notify` + `/api/notify/test[?index=N]`, `/api/features` (admin: `{serve: {available, on, url, target, funnel, need_operator, other}, vowifi: {installed, choice, active, enabled_at_boot}}`), `/api/features/{serve|vowifi}` (admin, POST `{"on": bool}`), `/api/ims/mode` (admin, POST `{"mode": "off"|"vowifi"|"volte"|"volte+vowifi"|"vowifi+volte"}`: writes `<state_dir>/ims-mode` for dongie-ims and applies it; `off` stops dongie-ims), `/api/sim` (admin: `{modem, lock, pin_retries, puk_retries, iccid, saved, auto}`), `/api/sim/unlock` (admin, POST `{"pin", "puk"?, "save", "last_try"}`; `puk` set = PUK + new PIN; `last_try` required when one attempt is left), `/api/sim/forget` (admin, POST: delete the saved PIN), `/api/ussd/{initiate|respond|cancel}` (`{"code":"*138#"}` / `{"text":"1"}`, admin only; returns `{"reply","state"}`). The guest/admin split is described under [Features](features.md).

On the web port, JSON and the page are sent gzip-compressed when the browser asks for it, and API answers carry a weak `ETag` (`Cache-Control: private, no-cache`), so a poll whose answer hasn't changed gets `304 Not Modified` with no body. `/api/net` is shared by all clients for 8 s (it reads NetworkManager, WireGuard and tailscaled); admins can add `?fresh=1` to skip that, as the page does after a change. The page stops polling while its tab is in the background, except for a slow check of calls (10 s) and SMS (30 s).

---
[← back to README](../README.md) · [docs index](README.md)
