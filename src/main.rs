// ukqms backend (Rust port of server.js): Axum + socketioxide + oracledb + web-push(no VAPID).
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxPath, Request, State as AxState};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{TimeZone, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use socketioxide::extract::{Data, SocketRef, State as SState};
use socketioxide::SocketIo;
use tower_http::cors::CorsLayer;

type HmacSha256 = Hmac<Sha256>;
const COUNTER_COUNT: i64 = 10;
const ONLINE_MS: i64 = 45_000;
const DAY_MS: i64 = 86_400_000;
const STATUSES: [&str; 8] = ["WAITING", "CALLED", "HELD", "RETURNED", "DONE", "AWAY", "CANCELLED", "REJECT"];
const CHECKLIST_KEYS: [&str; 4] = ["reservation_check", "checklist", "additional_docs", "extra_service"];

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}
fn counter_name(c: i64) -> Option<&'static str> {
    match c {
        1 => Some("ID DESK"),
        2 => Some("LOUNGE"),
        9 => Some("Counter 9"),
        10 => Some("Counter 10"),
        _ => None,
    }
}
fn is_token(s: &str) -> bool {
    s.starts_with("v_") && (10..=40).contains(&(s.len() - 2)) && s[2..].chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}
fn is_id(s: &str) -> bool {
    s.len() == 12 && s.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}
fn is_country(s: &str) -> bool {
    s.len() == 3 && s.chars().all(|c| c.is_ascii_uppercase())
}
fn is_entry(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 17 && b[0..8].iter().all(|c| c.is_ascii_digit()) && b[8] == b'-' && b[9..17].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}
fn rand_bytes(n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    buf
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}
fn safe_equal(a: &str, b: &str) -> bool {
    let (ha, hb) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= ha[i] ^ hb[i];
    }
    diff == 0
}
fn esc_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

// ---------- config ----------
fn parse_env(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(i) = line.find('=') else { continue };
        if i < 1 {
            continue;
        }
        let k = line[..i].trim().to_string();
        let mut v = line[i + 1..].trim().to_string();
        if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
            v = v[1..v.len() - 1].to_string();
        }
        out.insert(k, v);
    }
    out
}
fn normalize_base(b: &str) -> String {
    let mut s = String::new();
    for c in b.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '/' {
            s.push(c);
        }
    }
    let s = s.trim_matches('/').to_string();
    if s.is_empty() { String::new() } else { format!("/{s}") }
}
#[derive(Clone)]
struct Config {
    port: u16,
    admin_password: String,
    report_admin: String,
    trust_proxy: bool,
    tz_offset_min: i64,
    root: PathBuf,
    history_days: i64,
    default_pp_sec: i64,
    support_phone: String,
    support_hours: String,
    base: String,
    api_public_base: String,
    cors_origins: Vec<String>,
    report_environment: String,
    countries: Vec<String>,
    require_entry: bool,
    admin_session_ms: i64,
    entry_secret: String,
    db_user: String,
    db_password: String,
    db_connect: String,
    db_config_dir: String,
    db_wallet_password: String,
    eta_db_days: i64,
    eta_db_refresh_min: i64,
}
impl Config {
    fn state_path(&self) -> PathBuf { self.root.join("state.json") }
    fn history_path(&self) -> PathBuf { self.root.join("history.json") }
    fn push_path(&self) -> PathBuf { self.root.join("push-subs.json") }
    fn pub_dir(&self) -> PathBuf { self.root.join("public") }
    fn shifted(&self, ts: i64) -> chrono::DateTime<Utc> {
        Utc.timestamp_millis_opt(ts + self.tz_offset_min * 60_000).single().unwrap_or_else(|| Utc.timestamp_millis_opt(0).single().unwrap())
    }
    fn today_key(&self) -> String { self.shifted(now_ms()).format("%Y%m%d").to_string() }
    fn date_key_days_ago(&self, days: i64) -> String {
        self.shifted(now_ms() - (days - 1) * DAY_MS).format("%Y%m%d").to_string()
    }
    fn entry_token(&self, date_key: &str) -> String {
        format!("{date_key}-{}", &sha256_hex(format!("{date_key}{}", self.entry_secret).as_bytes())[..8])
    }
}
fn load_config() -> Config {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let env_path = root.join(".env");
    let env_text = std::fs::read_to_string(&env_path).unwrap_or_default();
    let file_env = parse_env(&env_text);
    let env = |k: &str, d: &str| -> String {
        std::env::var(k).unwrap_or_else(|_| file_env.get(k).cloned().unwrap_or_else(|| d.to_string()))
    };
    let parse_i64 = |k: &str, d: &str| env(k, d).trim().parse::<i64>().unwrap_or_else(|_| d.parse().unwrap_or(0));
    let base = normalize_base(&env("BASE_PATH", "/ukqms"));
    let api_public_base = { let v = env("PUBLIC_API_BASE", ""); if v.is_empty() { base.clone() } else { v } };
    let mut countries: Vec<String> = Vec::new();
    for c in env("COUNTRIES", "GBR").split(',') {
        let c = c.trim().to_uppercase();
        if is_country(&c) && !countries.contains(&c) { countries.push(c); }
    }
    if countries.is_empty() { countries.push("GBR".into()); }
    let mut entry_secret = env("ENTRY_SECRET", "");
    if entry_secret.is_empty() {
        entry_secret = hex(&rand_bytes(24));
        let prefix = if !env_text.is_empty() && !env_text.ends_with('\n') { "\n" } else { "" };
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new().append(true).mode(0o600).open(&env_path) {
                Ok(mut f) => { let _ = write!(f, "{prefix}ENTRY_SECRET={entry_secret}\n"); }
                Err(e) => eprintln!("[env] could not persist ENTRY_SECRET: {e}"),
            }
        }
        #[cfg(not(unix))]
        { let _ = std::fs::write(&env_path, format!("{env_text}{prefix}ENTRY_SECRET={entry_secret}\n")); }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let raw_tns = env("TNS_ADMIN", &format!("{home}/wallet"));
    let config_dir = if let Some(rest) = raw_tns.strip_prefix('~') {
        if rest.is_empty() { home.clone() } else if let Some(r) = rest.strip_prefix('/') { format!("{home}/{r}") } else { raw_tns.clone() }
    } else { raw_tns };
    let cfg = Config {
        port: env("PORT", "3003").trim().parse().unwrap_or(3003),
        admin_password: env("ADMIN_PASSWORD", "counter"),
        report_admin: env("REPORT_ADMIN", ""),
        trust_proxy: env("TRUST_PROXY", "0") == "1",
        tz_offset_min: parse_i64("TZ_OFFSET_MIN", "540"),
        root,
        history_days: { let v = parse_i64("HISTORY_DAYS", "365"); if v == 0 { 365 } else { v } },
        default_pp_sec: { let v = parse_i64("DEFAULT_SEC_PER_PERSON", "240"); if v == 0 { 240 } else { v } },
        support_phone: env("SUPPORT_PHONE", ""),
        support_hours: env("SUPPORT_HOURS", ""),
        base: base.clone(),
        api_public_base,
        cors_origins: env("CORS_ORIGINS", "https://vfskorea-tech.github.io,https://www.qrqms.co.uk,https://qrqms.co.uk,https://abccqms.duckdns.com").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        report_environment: if base == "/uat" { "UAT".into() } else { "PROD".into() },
        countries,
        require_entry: env("REQUIRE_ENTRY", "0") == "1",
        admin_session_ms: ((env("ADMIN_SESSION_HOURS", "24").trim().parse::<f64>().unwrap_or(24.0)) * 3600_000.0) as i64,
        entry_secret,
        db_user: env("DB_USER", "APPUSER"),
        db_password: env("DB_PASSWORD", ""),
        db_connect: env("DB_CONNECT_STRING", ""),
        db_config_dir: config_dir,
        db_wallet_password: env("DB_WALLET_PASSWORD", ""),
        eta_db_days: parse_i64("ETA_DB_DAYS", "7").clamp(1, 90),
        eta_db_refresh_min: parse_i64("ETA_DB_REFRESH_MIN", "5").max(1),
    };
    if cfg.admin_password == "counter" { eprintln!("\u{5b}security] ADMIN_PASSWORD is the default \"counter\""); }
    if cfg.report_admin.is_empty() { eprintln!("[security] REPORT_ADMIN is not configured; report login is disabled"); }
    cfg
}

// ---------- limiter ----------
struct Limiter {
    max: usize,
    window_ms: i64,
    hits: Mutex<HashMap<String, VecDeque<i64>>>,
}
impl Limiter {
    fn new(max: usize, window_ms: i64) -> Self { Self { max, window_ms, hits: Mutex::new(HashMap::new()) } }
    fn hit(&self, key: &str) -> bool {
        let now = now_ms();
        let mut hits = self.hits.lock().unwrap();
        let a = hits.entry(key.to_string()).or_default();
        while matches!(a.front(), Some(&t) if now - t > self.window_ms) { a.pop_front(); }
        if a.len() >= self.max { return false; }
        a.push_back(now);
        true
    }
    fn prune(&self) {
        let now = now_ms();
        let mut hits = self.hits.lock().unwrap();
        hits.retain(|_, a| {
            while matches!(a.front(), Some(&t) if now - t > self.window_ms) { a.pop_front(); }
            !a.is_empty()
        });
    }
}

// ---------- models ----------
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct Visitor {
    id: String,
    #[serde(rename = "sessionToken")]
    session_token: String,
    country: String,
    number: i64,
    status: String,
    joined_at: i64,
    issued_at: i64,
    ahead_at_join: i64,
    called_at: Option<i64>,
    held_at: Option<i64>,
    returned_at: Option<i64>,
    first_called_at: Option<i64>,
    completed_at: Option<i64>,
    stepped_at: Option<i64>,
    assigned_counter: Option<i64>,
    last_ping: i64,
    #[serde(default)]
    checklist: Value,
    #[serde(default)]
    reservation_checked: Value,
    #[serde(default)]
    extra_service: String,
    #[serde(default)]
    lang: String,
}
impl Visitor {
    fn label(&self) -> String { format!("{}{}", self.country, self.number) }
    fn online(&self, now: i64) -> bool { now - self.last_ping < ONLINE_MS }
    fn end_at(&self) -> Option<i64> {
        match self.status.as_str() {
            "DONE" | "CANCELLED" => self.completed_at,
            "HELD" => self.held_at,
            "CALLED" => self.called_at,
            "AWAY" => self.stepped_at,
            _ => None,
        }
    }
}
#[derive(Serialize, Deserialize, Clone)]
struct StateFile {
    #[serde(rename = "dateKey")]
    date_key: String,
    #[serde(rename = "entryToken")]
    entry_token: String,
    seqs: HashMap<String, i64>,
    visitors: Vec<Visitor>,
    counters: HashMap<String, Option<String>>,
}
#[derive(Clone)]
struct ForceClosed {
    visitor_id: String,
    counter: i64,
    label: String,
    timestamp: i64,
}
type Sample = (i64, String, i64); // ts, country, per-person sec

fn sanitize_visitor(v: &Value) -> Option<Visitor> {
    let o = v.as_object()?;
    let id = o.get("id")?.as_str()?;
    if !is_id(id) { return None; }
    let tok = o.get("sessionToken")?.as_str()?;
    if !is_token(tok) { return None; }
    let number = o.get("number")?.as_i64()?;
    if number < 1 { return None; }
    let status = o.get("status")?.as_str()?;
    if !STATUSES.contains(&status) { return None; }
    let joined_at = o.get("joinedAt")?.as_i64()?;
    let num_ts = |k: &str| o.get(k).and_then(|x| x.as_i64());
    let country_raw = o.get("country").and_then(|x| x.as_str()).unwrap_or("");
    let assigned = o.get("assignedCounter").and_then(|x| x.as_i64()).filter(|c| (1..=COUNTER_COUNT).contains(c));
    let checklist = o.get("checklist").and_then(|x| x.as_object()).map(|m| Value::Object(m.clone())).unwrap_or_else(|| json!({}));
    let reservation_checked = if status == "WAITING" { json!(false) } else { o.get("reservationChecked").cloned().unwrap_or(Value::Null) };
    let ahead = o.get("aheadAtJoin").and_then(|x| x.as_i64()).filter(|a| *a >= 0).unwrap_or(0);
    Some(Visitor {
        id: id.into(), session_token: tok.into(),
        country: if is_country(country_raw) { country_raw.into() } else { String::new() },
        number, status: status.into(), joined_at,
        issued_at: num_ts("issuedAt").unwrap_or(joined_at),
        ahead_at_join: ahead,
        called_at: num_ts("calledAt"), held_at: num_ts("heldAt"), returned_at: num_ts("returnedAt"),
        first_called_at: num_ts("firstCalledAt").or_else(|| num_ts("calledAt")),
        completed_at: num_ts("completedAt"), stepped_at: num_ts("steppedAt"),
        assigned_counter: assigned, last_ping: 0, checklist, reservation_checked,
        extra_service: o.get("extraService").and_then(|x| x.as_str()).unwrap_or("").into(),
        lang: norm_lang(o.get("lang").and_then(|x| x.as_str()).unwrap_or("en")).into(),
    })
}
fn fresh_state(cfg: &Config, date_key: &str) -> StateFile {
    let mut counters = HashMap::new();
    for i in 1..=COUNTER_COUNT { counters.insert(i.to_string(), None); }
    let mut seqs = HashMap::new();
    for c in &cfg.countries { seqs.insert(c.clone(), 0); }
    StateFile { date_key: date_key.into(), entry_token: cfg.entry_token(date_key), seqs, visitors: Vec::new(), counters }
}
fn write_atomic(path: &Path, text: &str) {
    let tmp = path.with_extension("json.tmp");
    let res = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
            f.write_all(text.as_bytes())?;
        }
        #[cfg(not(unix))]
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = res { eprintln!("[state] save failed: {e}"); }
}
fn load_state(cfg: &Config) -> StateFile {
    let today = cfg.today_key();
    let path = cfg.state_path();
    let raw = match std::fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound { eprintln!("[state] read failed: {e}"); }
            return fresh_state(cfg, &today);
        }
    };
    let parsed: Result<Value, _> = serde_json::from_str(&raw);
    let corrupt = |msg: &str| {
        let bak = path.with_extension(format!("json.corrupt-{}", now_ms()));
        eprintln!("[state] corrupt state.json ({msg}); moved to {}", bak.file_name().unwrap_or_default().to_string_lossy());
        let _ = std::fs::rename(&path, &bak);
        fresh_state(cfg, &today)
    };
    let Ok(s) = parsed else { return corrupt("bad json") };
    let Some(o) = s.as_object() else { return corrupt("bad shape") };
    let Some(vis) = o.get("visitors").and_then(|v| v.as_array()) else { return corrupt("bad shape") };
    if o.get("dateKey").and_then(|v| v.as_str()) != Some(today.as_str()) {
        println!("[state] stored day {:?} != today {today}; starting fresh", o.get("dateKey"));
        return fresh_state(cfg, &today);
    }
    let mut st = fresh_state(cfg, &today);
    st.visitors = vis.iter().filter_map(sanitize_visitor).collect();
    for c in &cfg.countries {
        let stored = o.get("seqs").and_then(|v| v.as_object()).and_then(|m| m.get(c)).and_then(|v| v.as_i64()).unwrap_or(0);
        let max_num = st.visitors.iter().filter(|v| &v.country == c).map(|v| v.number).max().unwrap_or(0);
        st.seqs.insert(c.clone(), stored.max(max_num));
    }
    if let Some(counters) = o.get("counters").and_then(|v| v.as_object()) {
        for i in 1..=COUNTER_COUNT {
            let id = counters.get(&i.to_string()).and_then(|v| v.as_str()).filter(|s| is_id(s));
            st.counters.insert(i.to_string(), id.map(|s| s.to_string()));
        }
    }
    st
}
fn load_history(cfg: &Config) -> Vec<Sample> {
    let path = cfg.history_path();
    let raw = match std::fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) => { if e.kind() != std::io::ErrorKind::NotFound { eprintln!("[history] read failed: {e}"); } return Vec::new(); }
    };
    let Ok(j) = serde_json::from_str::<Value>(&raw) else {
        let bak = path.with_extension(format!("json.corrupt-{}", now_ms()));
        eprintln!("[history] corrupt; moved to {}", bak.file_name().unwrap_or_default().to_string_lossy());
        let _ = std::fs::rename(&path, &bak);
        return Vec::new();
    };
    let cutoff = now_ms() - cfg.history_days * DAY_MS;
    let samples = j.get("samples").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let is_new = samples.first().and_then(|s| s.as_array()).map(|a| a.len() == 3).unwrap_or(false);
    let mut out = Vec::new();
    for s in &samples {
        let Some(a) = s.as_array() else { continue };
        let Some(ts) = a.first().and_then(|v| v.as_i64()) else { continue };
        if ts <= cutoff { continue; }
        if is_new {
            if let (Some(c), Some(pp)) = (a.get(1).and_then(|v| v.as_str()), a.get(2).and_then(|v| v.as_i64())) {
                out.push((ts, c.to_string(), pp));
            }
        } else if let Some(pp) = a.get(1).and_then(|v| v.as_i64()) {
            out.push((ts, String::new(), pp));
        }
    }
    println!("[history] loaded {} samples (new: {is_new})", out.len());
    out
}

// ---------- tokens ----------
fn hmac_hex(key: &str, msg: &str) -> String {
    let mut m = HmacSha256::new_from_slice(key.as_bytes()).expect("hmac key");
    m.update(msg.as_bytes());
    hex(&m.finalize().into_bytes())
}
impl Config {
    fn admin_sig(&self, exp: i64) -> String { hmac_hex(&format!("{}|{}", self.entry_secret, self.admin_password), &format!("admin|{exp}")) }
    fn report_sig(&self, exp: i64) -> String { hmac_hex(&format!("{}|{}", self.entry_secret, self.report_admin), &format!("report|{exp}")) }
    fn make_admin_token(&self) -> String { let exp = now_ms() + self.admin_session_ms; format!("{exp}.{}", self.admin_sig(exp)) }
    fn make_report_token(&self) -> String { let exp = now_ms() + self.admin_session_ms; format!("{exp}.{}", self.report_sig(exp)) }
    fn check_token(&self, t: &Value, admin: bool) -> bool {
        if !admin && self.report_admin.is_empty() { return false; }
        let Some(t) = t.as_str() else { return false };
        if t.len() > 120 { return false; }
        let Some(i) = t.find('.') else { return false };
        let Ok(exp) = t[..i].parse::<i64>() else { return false };
        if exp < now_ms() { return false; }
        safe_equal(&t[i + 1..], &(if admin { self.admin_sig(exp) } else { self.report_sig(exp) }))
    }
}

// ---------- Oracle store (sync driver, run via spawn_blocking) ----------
const CREATE_TABLE_SQL: &str = r#"
  CREATE TABLE UKQMS_TICKET_REPORT (
    TICKET_ID VARCHAR2(12) PRIMARY KEY,
    ENVIRONMENT VARCHAR2(8) NOT NULL,
    TICKET_DATE CHAR(8) NOT NULL,
    TICKET_NUMBER NUMBER(6) NOT NULL,
    COUNTRY_CODE CHAR(3) NOT NULL,
    ISSUED_AT_MS NUMBER(13) NOT NULL,
    FIRST_CALLED_AT_MS NUMBER(13),
    COMPLETED_AT_MS NUMBER(13),
    COUNTER_NO NUMBER(2),
    STATUS VARCHAR2(12) NOT NULL,
    IS_VISIBLE NUMBER(1) DEFAULT 1 NOT NULL,
    UPDATED_AT_MS NUMBER(13) NOT NULL,
    CONSTRAINT UQ_UKQMS_TICK_DAY UNIQUE (ENVIRONMENT, TICKET_DATE, COUNTRY_CODE, TICKET_NUMBER),
    CONSTRAINT CK_UKQMS_TICK_STATUS CHECK (
      STATUS IN ('WAITING', 'CALLED', 'HELD', 'RETURNED', 'DONE', 'AWAY', 'CANCELLED', 'REJECT')
    ),
    CONSTRAINT CK_UKQMS_TICK_ENV CHECK (ENVIRONMENT IN ('UAT', 'PROD')),
    CONSTRAINT CK_UKQMS_TICK_VISIBLE CHECK (IS_VISIBLE IN (0, 1))
  )
"#;
const STATUS_MIGRATION_SQL: &str = r#"DECLARE
  constraint_count NUMBER;
BEGIN
  SELECT COUNT(*) INTO constraint_count FROM USER_CONSTRAINTS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND CONSTRAINT_NAME = 'CK_UKQMS_TICK_STATUS_V2';
  IF constraint_count = 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT ADD CONSTRAINT CK_UKQMS_TICK_STATUS_V2 CHECK (STATUS IN (''WAITING'', ''CALLED'', ''HELD'', ''RETURNED'', ''DONE'', ''AWAY'', ''CANCELLED'', ''REJECT''))';
  END IF;
  SELECT COUNT(*) INTO constraint_count FROM USER_CONSTRAINTS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND CONSTRAINT_NAME = 'CK_UKQMS_TICK_STATUS';
  IF constraint_count > 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT DROP CONSTRAINT CK_UKQMS_TICK_STATUS';
  END IF;
END;"#;
const VISIBLE_MIGRATION_SQL: &str = r#"DECLARE
  column_count NUMBER;
  constraint_count NUMBER;
BEGIN
  SELECT COUNT(*) INTO column_count FROM USER_TAB_COLUMNS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND COLUMN_NAME = 'IS_VISIBLE';
  IF column_count = 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT ADD (IS_VISIBLE NUMBER(1) DEFAULT 1 NOT NULL)';
  END IF;
  SELECT COUNT(*) INTO constraint_count FROM USER_CONSTRAINTS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND CONSTRAINT_NAME = 'CK_UKQMS_TICK_VISIBLE';
  IF constraint_count = 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT ADD CONSTRAINT CK_UKQMS_TICK_VISIBLE CHECK (IS_VISIBLE IN (0, 1))';
  END IF;
END;"#;
const UPSERT_SQL: &str = r#"
  MERGE INTO UKQMS_TICKET_REPORT dst
  USING (SELECT :ticketId AS TICKET_ID FROM DUAL) src
  ON (dst.TICKET_ID = src.TICKET_ID)
  WHEN MATCHED THEN UPDATE SET
    dst.TICKET_DATE = :ticketDate,
    dst.ENVIRONMENT = :environment,
    dst.TICKET_NUMBER = :ticketNumber,
    dst.COUNTRY_CODE = :countryCode,
    dst.ISSUED_AT_MS = :issuedAtMs,
    dst.FIRST_CALLED_AT_MS = COALESCE(dst.FIRST_CALLED_AT_MS, :firstCalledAtMs),
    dst.COMPLETED_AT_MS = :completedAtMs,
    dst.COUNTER_NO = :counterNo,
    dst.STATUS = :status,
    dst.UPDATED_AT_MS = :updatedAtMs
  WHEN NOT MATCHED THEN INSERT (
    TICKET_ID, ENVIRONMENT, TICKET_DATE, TICKET_NUMBER, COUNTRY_CODE, ISSUED_AT_MS,
    FIRST_CALLED_AT_MS, COMPLETED_AT_MS, COUNTER_NO, STATUS, UPDATED_AT_MS
  ) VALUES (
    :ticketId, :environment, :ticketDate, :ticketNumber, :countryCode, :issuedAtMs,
    :firstCalledAtMs, :completedAtMs, :counterNo, :status, :updatedAtMs
  )
"#;
const RECENT_WAIT_SQL: &str = r#"
  SELECT COUNTRY_CODE, ISSUED_AT_MS, FIRST_CALLED_AT_MS, AHEAD_COUNT FROM (
    SELECT COUNTRY_CODE, ISSUED_AT_MS, FIRST_CALLED_AT_MS,
           COUNT(FIRST_CALLED_AT_MS) OVER (
             PARTITION BY TICKET_DATE ORDER BY ISSUED_AT_MS, TICKET_ID
             ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
           ) AS AHEAD_COUNT
    FROM UKQMS_TICKET_REPORT
    WHERE IS_VISIBLE = 1 AND ENVIRONMENT = :environment AND TICKET_DATE >= :fromDate
  ) WHERE FIRST_CALLED_AT_MS IS NOT NULL AND ISSUED_AT_MS IS NOT NULL AND FIRST_CALLED_AT_MS > ISSUED_AT_MS
"#;
const SELECT_TICKETS_SQL: &str = r#"
  SELECT TICKET_ID, TICKET_DATE, TICKET_NUMBER, COUNTRY_CODE, ISSUED_AT_MS,
         FIRST_CALLED_AT_MS, COMPLETED_AT_MS, COUNTER_NO, STATUS
  FROM UKQMS_TICKET_REPORT
  WHERE IS_VISIBLE = 1 AND ENVIRONMENT = :environment AND TICKET_DATE BETWEEN :fromDate AND :toDate
  ORDER BY ISSUED_AT_MS, TICKET_ID
"#;

#[derive(Clone)]
struct Ticket {
    id: String,
    environment: String,
    date_key: String,
    number: i64,
    country: String,
    issued_at: i64,
    first_called_at: Option<i64>,
    completed_at: Option<i64>,
    counter_no: Option<i64>,
    status: String,
}
#[derive(Clone)]
struct ReportRow {
    ticket_id: String,
    date: String,
    number: i64,
    country: String,
    issued_at: i64,
    first_called_at: Option<i64>,
    completed_at: Option<i64>,
    counter_no: Option<i64>,
    status: String,
}
struct Db {
    pool: Option<oracledb::Pool>,
    environment: String,
    missing: Vec<String>,
    schema_done: Mutex<bool>,
    lock: Mutex<()>, // serializes all DB work (JS writeQueue)
}
impl Db {
    fn new(cfg: &Config) -> Self {
        let mut missing = Vec::new();
        if cfg.db_password.is_empty() { missing.push("DB_PASSWORD"); }
        if cfg.db_connect.is_empty() { missing.push("DB_CONNECT_STRING"); }
        if cfg.db_config_dir.is_empty() { missing.push("TNS_ADMIN"); }
        let pool = if missing.is_empty() {
            let pc = oracledb::PoolConfig::default()
                .set_credentials(&cfg.db_user, &cfg.db_password)
                .set_config_dir(&cfg.db_config_dir)
                .set_wallet_location(cfg.db_config_dir.clone());
            let pc = if cfg.db_wallet_password.is_empty() { pc } else { pc.set_wallet_password(&cfg.db_wallet_password) };
            let pc = pc.set_min_connections(0).set_max_connections(4).set_connection_increment(1);
            match pc.set_connect_string(&cfg.db_connect) {
                Ok(pc) => match oracledb::create_pool(pc) {
                    Ok(p) => Some(p),
                    Err(e) => { eprintln!("[report] pool create failed: {e}"); None }
                },
                Err(e) => { eprintln!("[report] pool config failed: {e}"); None }
            }
        } else { None };
        Self { pool, environment: cfg.report_environment.clone(), missing: missing.iter().map(|s| s.to_string()).collect(), schema_done: Mutex::new(false), lock: Mutex::new(()) }
    }
    fn missing_err(&self) -> String { format!("Missing Oracle settings: {}", self.missing.join(", ")) }
    fn with_conn<R>(&self, f: impl FnOnce(&oracledb::Connection) -> Result<R, oracledb::Error>) -> Result<R, String> {
        if !self.missing.is_empty() { return Err(self.missing_err()); }
        let pool = self.pool.as_ref().ok_or_else(|| "Oracle pool unavailable".to_string())?;
        let _g = self.lock.lock().unwrap();
        let conn = pool.acquire().map_err(|e| e.to_string())?;
        self.ensure_schema(&conn)?;
        let r = f(&conn).map_err(|e| e.to_string())?;
        Ok(r)
    }
    fn ensure_schema(&self, conn: &oracledb::Connection) -> Result<(), String> {
        let mut done = self.schema_done.lock().unwrap();
        if *done { return Ok(()); }
        match conn.execute(CREATE_TABLE_SQL, &[]) {
            Ok(_) => {}
            Err(e) => {
                let code955 = matches!(e.kind(), oracledb::ErrorKind::DbError(d) if d.code() == 955);
                if !code955 { return Err(e.to_string()); }
            }
        }
        conn.execute(STATUS_MIGRATION_SQL, &[]).map_err(|e| e.to_string())?;
        conn.execute(VISIBLE_MIGRATION_SQL, &[]).map_err(|e| e.to_string())?;
        *done = true;
        Ok(())
    }
    fn check_connection(&self) -> Result<String, String> {
        self.with_conn(|c| { let row = c.query_row("SELECT USER FROM DUAL", &[])?; row.get::<String>(0) })
    }
    fn save_ticket(&self, t: &Ticket) -> Result<(), String> {
        let updated = now_ms();
        self.with_conn(|c| {
            c.execute_named(UPSERT_SQL, &[
                ("ticketId", &t.id as &dyn oracledb::ToDbValue),
                ("environment", &t.environment as &dyn oracledb::ToDbValue),
                ("ticketDate", &t.date_key as &dyn oracledb::ToDbValue),
                ("ticketNumber", &t.number as &dyn oracledb::ToDbValue),
                ("countryCode", &t.country as &dyn oracledb::ToDbValue),
                ("issuedAtMs", &t.issued_at as &dyn oracledb::ToDbValue),
                ("firstCalledAtMs", &t.first_called_at as &dyn oracledb::ToDbValue),
                ("completedAtMs", &t.completed_at as &dyn oracledb::ToDbValue),
                ("counterNo", &t.counter_no as &dyn oracledb::ToDbValue),
                ("status", &t.status as &dyn oracledb::ToDbValue),
                ("updatedAtMs", &updated as &dyn oracledb::ToDbValue),
            ])?;
            c.commit()?;
            Ok(())
        })
    }
    fn list_tickets(&self, from: &str, to: &str) -> Result<Vec<ReportRow>, String> {
        self.with_conn(|c| {
            let cur = c.query_named(SELECT_TICKETS_SQL, &[
                ("environment", &self.environment as &dyn oracledb::ToDbValue),
                ("fromDate", &from as &dyn oracledb::ToDbValue),
                ("toDate", &to as &dyn oracledb::ToDbValue),
            ])?;
            let mut out = Vec::new();
            for row in cur {
                let row = row?;
                out.push(ReportRow {
                    ticket_id: row.get::<String>(0)?,
                    date: row.get::<String>(1)?,
                    number: row.get::<i64>(2)?,
                    country: row.get::<String>(3)?,
                    issued_at: row.get::<i64>(4)?,
                    first_called_at: row.get::<Option<i64>>(5)?,
                    completed_at: row.get::<Option<i64>>(6)?,
                    counter_no: row.get::<Option<i64>>(7)?,
                    status: row.get::<String>(8)?,
                });
            }
            Ok(out)
        })
    }
    fn recent_wait_samples(&self, from: &str) -> Result<Vec<(String, i64, i64, i64)>, String> {
        self.with_conn(|c| {
            let cur = c.query_named(RECENT_WAIT_SQL, &[
                ("environment", &self.environment as &dyn oracledb::ToDbValue),
                ("fromDate", &from as &dyn oracledb::ToDbValue),
            ])?;
            let mut out = Vec::new();
            for row in cur {
                let row = row?;
                out.push((row.get::<String>(0)?, row.get::<i64>(1)?, row.get::<i64>(2)?, row.get::<i64>(3)?));
            }
            Ok(out)
        })
    }
    fn hide_tickets(&self, ids: &[String]) -> Result<u64, String> {
        self.with_conn(|c| {
            let mut total = 0u64;
            for id in ids {
                let r = c.execute_named("UPDATE UKQMS_TICKET_REPORT SET IS_VISIBLE = 0 WHERE TICKET_ID = :ticketId AND ENVIRONMENT = :environment AND IS_VISIBLE = 1", &[
                    ("ticketId", &id.as_str() as &dyn oracledb::ToDbValue),
                    ("environment", &self.environment as &dyn oracledb::ToDbValue),
                ])?;
                total += r.rows_affected();
            }
            c.commit()?;
            Ok(total)
        })
    }
}

// ---------- app ----------
#[derive(Serialize, Deserialize, Clone)]
struct PushSub {
    endpoint: String,
    keys: Map<String, Value>,
    #[serde(default = "default_role")]
    role: String,
    #[serde(default)]
    token: Option<String>,
}
fn default_role() -> String { "security".into() }

struct Inner {
    state: StateFile,
    save_dirty: bool,
    active_counters: HashMap<i64, String>,
    last_force_closed: Option<ForceClosed>,
}
struct DbSamples {
    samples: Vec<Sample>,
    at: i64,
    loading: bool,
    pending_force: bool,
}
struct App {
    cfg: Config,
    inner: Mutex<Inner>,
    eta_cache: Mutex<HashMap<String, (i64, f64)>>,
    db_samples: Mutex<DbSamples>,
    history: Mutex<Vec<Sample>>,
    history_dirty: std::sync::atomic::AtomicBool,
    db: Arc<Db>,
    pending_reports: Mutex<VecDeque<Ticket>>,
    flushing: std::sync::atomic::AtomicBool,
    push_subs: Mutex<Vec<PushSub>>,
    push_dirty: std::sync::atomic::AtomicBool,
    join_limiter: Limiter,
    login_limiter: Limiter,
    db_check_limiter: Limiter,
    report_limiter: Limiter,
    report_login_limiter: Limiter,
    tts_limiter: Limiter,
    io: OnceLock<SocketIo>,
    http_client: reqwest::Client,
}
type Shared = Arc<App>;
impl App {
    fn io(&self) -> Option<SocketIo> { self.io.get().cloned() }
    fn mark_save(&self, inner: &mut Inner) { inner.save_dirty = true; }
    fn ticket_of(&self, v: &Visitor) -> Ticket {
        Ticket {
            id: v.id.clone(),
            environment: self.cfg.report_environment.clone(),
            date_key: self.cfg.shifted(v.issued_at).format("%Y%m%d").to_string(),
            number: v.number, country: v.country.clone(), issued_at: v.issued_at,
            first_called_at: v.first_called_at, completed_at: v.completed_at,
            counter_no: v.assigned_counter, status: v.status.clone(),
        }
    }
    fn persist(self: &Arc<Self>, v: &Visitor) {
        let t = self.ticket_of(v);
        {
            let mut q = self.pending_reports.lock().unwrap();
            if let Some(slot) = q.iter_mut().find(|x| x.id == t.id) { *slot = t; } else { q.push_back(t); }
        }
        let app = self.clone();
        tokio::spawn(async move { flush_reports(app).await });
    }
    fn save_state_now(&self) {
        let text = { let inner = self.inner.lock().unwrap(); serde_json::to_string(&inner.state).unwrap_or_default() };
        write_atomic(&self.cfg.state_path(), &text);
    }
    fn save_history_now(&self) {
        let text = {
            let hist = self.history.lock().unwrap();
            let samples: Vec<Value> = hist.iter().map(|s| json!([s.0, s.1, s.2])).collect();
            json!({"v": 1, "samples": samples}).to_string()
        };
        write_atomic(&self.cfg.history_path(), &text);
    }
    fn save_push_now(&self) {
        let subs = self.push_subs.lock().unwrap().clone();
        write_atomic(&self.cfg.push_path(), &serde_json::to_string(&subs).unwrap_or_default());
    }
    fn prune_history(&self) {
        let cutoff = now_ms() - self.cfg.history_days * DAY_MS;
        let changed = { let mut hist = self.history.lock().unwrap(); let before = hist.len(); hist.retain(|s| s.0 > cutoff); hist.len() != before };
        if changed { self.eta_cache.lock().unwrap().clear(); self.history_dirty.store(true, std::sync::atomic::Ordering::SeqCst); }
    }
    fn per_person_sec(&self, now: i64, country: &str) -> f64 {
        let key = if country.is_empty() { "_global".to_string() } else { country.to_string() };
        {
            let cache = self.eta_cache.lock().unwrap();
            if let Some(&(at, pp)) = cache.get(&key) {
                if now - at < 60_000 { return pp; }
            }
        }
        let off = self.cfg.tz_offset_min * 60_000;
        let day_of = |ts: i64| (ts + off).div_euclid(DAY_MS);
        let hour_of = |ts: i64| ((ts + off).rem_euclid(DAY_MS)) / 3_600_000;
        let wday_of = |ts: i64| (day_of(ts) + 4).rem_euclid(7);
        let mut pp = self.cfg.default_pp_sec as f64;
        let source: Vec<Sample> = {
            let db = self.db_samples.lock().unwrap();
            if !db.samples.is_empty() { db.samples.clone() } else { drop(db); self.history.lock().unwrap().clone() }
        };
        let samples: Vec<&Sample> = if country.is_empty() { source.iter().collect() } else { source.iter().filter(|s| s.1 == country).collect() };
        let n = samples.len();
        if n >= 3 {
            let days: HashSet<i64> = samples.iter().map(|s| day_of(s.0)).collect();
            let today = day_of(now);
            let h0 = hour_of(now);
            let wd0 = wday_of(now);
            let after_off0 = !days.contains(&(today - 1));
            let (mut sw, mut sv) = (0f64, 0f64);
            for s in &samples {
                let ts = s.0;
                let d = day_of(ts);
                let dh = (hour_of(ts) - h0).abs();
                let hd = dh.min(24 - dh);
                let mut w = if hd == 0 { 4.0 } else if hd == 1 { 2.0 } else if hd == 2 { 1.0 } else { 0.3 };
                if wday_of(ts) == wd0 { w *= 2.0; }
                if (!days.contains(&(d - 1))) == after_off0 { w *= 1.5; }
                if d == today { w *= 2.0; }
                if now - ts > 180 * DAY_MS { w *= 0.7; }
                sw += w;
                sv += w * s.2 as f64;
            }
            if sw > 0.0 { pp = sv / sw; }
            if n < 20 { pp = (pp * n as f64 + self.cfg.default_pp_sec as f64 * (20 - n) as f64) / 20.0; }
        }
        self.eta_cache.lock().unwrap().insert(key, (now, pp));
        pp
    }
    fn record_sample(&self, v: &Visitor, now: i64) {
        let wait_ms = now - v.joined_at;
        if wait_ms < 3_000 { return; }
        let pp = (wait_ms / 1000 / (v.ahead_at_join + 1)).clamp(10, 3600);
        self.history.lock().unwrap().push((now, v.country.clone(), pp));
        self.history_dirty.store(true, std::sync::atomic::Ordering::SeqCst);
        self.eta_cache.lock().unwrap().remove(&v.country);
    }
}
async fn flush_reports(app: Shared) {
    use std::sync::atomic::Ordering;
    if app.flushing.swap(true, Ordering::SeqCst) { return; }
    loop {
        let ticket = { app.pending_reports.lock().unwrap().front().cloned() };
        let Some(ticket) = ticket else { break };
        let db = app.db.clone();
        let id = ticket.id.clone();
        let res = tokio::task::spawn_blocking(move || db.save_ticket(&ticket)).await;
        match res {
            Ok(Ok(())) => {
                let mut q = app.pending_reports.lock().unwrap();
                if q.front().map(|t| &t.id) == Some(&id) { q.pop_front(); }
            }
            Ok(Err(e)) => {
                eprintln!("[report] ticket {id} save failed: {e}");
                app.flushing.store(false, Ordering::SeqCst);
                return; // ticker retries flush every 30s
            }
            Err(e) => {
                eprintln!("[report] flush task failed: {e}");
                app.flushing.store(false, Ordering::SeqCst);
                return;
            }
        }
    }
    app.flushing.store(false, Ordering::SeqCst);
}
async fn refresh_db_samples(app: Shared, mut force: bool) {
    loop {
        let was_loading = {
            let mut st = app.db_samples.lock().unwrap();
            if st.loading {
                if force { st.pending_force = true; }
                true
            } else if !force && now_ms() - st.at < app.cfg.eta_db_refresh_min * 60_000 {
                return;
            } else {
                st.loading = true;
                false
            }
        };
        if was_loading {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        let from = app.cfg.date_key_days_ago(app.cfg.eta_db_days);
        let db = app.db.clone();
        let res = tokio::task::spawn_blocking(move || db.recent_wait_samples(&from)).await;
        let mut retry = false;
        match res {
            Ok(Ok(rows)) => {
                let mut next = Vec::new();
                for (country, issued, called, ahead) in rows {
                    if called <= issued { continue; }
                    let per = (called - issued) as f64 / 1000.0 / ((ahead.max(0)) + 1) as f64;
                    next.push((issued, country, per.round().clamp(10.0, 3600.0) as i64));
                }
                println!("[eta] {} wait samples from last {}d in Oracle (hidden rows excluded)", next.len(), app.cfg.eta_db_days);
                let mut st = app.db_samples.lock().unwrap();
                st.samples = next;
                st.at = now_ms();
                retry = st.pending_force;
                st.pending_force = false;
                st.loading = false;
                drop(st);
                app.eta_cache.lock().unwrap().clear();
            }
            Ok(Err(e)) => {
                eprintln!("[eta] Oracle average unavailable; using history.json: {e}");
                let mut st = app.db_samples.lock().unwrap();
                retry = st.pending_force;
                st.pending_force = false;
                st.loading = false;
            }
            Err(e) => {
                eprintln!("[eta] refresh task failed: {e}");
                app.db_samples.lock().unwrap().loading = false;
            }
        }
        if !retry { return; }
        force = true;
    }
}

// ---------- queue flows (called with Inner locked where noted) ----------
fn new_token(inner: &Inner) -> String {
    loop {
        let n = u128::from_be_bytes(rand_bytes(16).try_into().unwrap());
        let mut x = n;
        let mut s = String::new();
        while x > 0 { s.push(std::char::from_digit((x % 36) as u32, 36).unwrap()); x /= 36; }
        let t = format!("v_{s}");
        if is_token(&t) && !inner.state.visitors.iter().any(|v| v.session_token == t) { return t; }
    }
}
fn new_id(inner: &Inner) -> String {
    loop {
        let id = hex(&rand_bytes(6));
        if !inner.state.visitors.iter().any(|v| v.id == id) { return id; }
    }
}
fn norm_lang(s: &str) -> &'static str {
    match s.trim().to_ascii_lowercase().as_str() {
        "ko" => "ko", "zh" => "zh", "ru" => "ru", _ => "en",
    }
}
fn create_visitor(app: &Shared, inner: &mut Inner, country: &str, lang: &str) -> Visitor {
    let now = now_ms();
    let ahead = inner.state.visitors.iter().filter(|v| v.status == "WAITING").count() as i64;
    let number = { let seq = inner.state.seqs.entry(country.to_string()).or_insert(0); *seq += 1; *seq };
    let v = Visitor {
        id: new_id(inner), session_token: new_token(inner), country: country.into(), number,
        status: "WAITING".into(), joined_at: now, issued_at: now, ahead_at_join: ahead,
        called_at: None, held_at: None, returned_at: None, first_called_at: None,
        completed_at: None, stepped_at: None, assigned_counter: None, last_ping: now,
        checklist: json!({"reservation_check": false, "checklist": false, "additional_docs": false, "extra_service": false}),
        reservation_checked: json!(false), extra_service: String::new(), lang: norm_lang(lang).to_string(),
    };
    inner.state.visitors.push(v.clone());
    app.mark_save(inner);
    app.persist(&v);
    v
}
fn rejoin_queue(inner: &mut Inner, v: &mut Visitor) {
    // v is a clone; operate on the stored copy by id
    let idx = inner.state.visitors.iter().position(|x| x.id == v.id);
    if let Some(i) = idx { let mut stored = inner.state.visitors.remove(i); inner.state.visitors.push(std::mem::replace(&mut stored, v.clone())); }
    let ahead = inner.state.visitors.iter().filter(|x| x.id != v.id && x.status == "WAITING").count() as i64;
    let stored = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
    stored.status = "WAITING".into();
    stored.joined_at = now_ms();
    stored.stepped_at = None;
    stored.ahead_at_join = ahead;
}
fn counter_busy(inner: &mut Inner, c: i64) -> bool {
    let key = c.to_string();
    let Some(Some(id)) = inner.state.counters.get(&key).cloned() else { return false };
    let busy = inner.state.visitors.iter().any(|v| v.id == id && v.status == "CALLED" && v.assigned_counter == Some(c));
    if !busy { inner.state.counters.insert(key, None); }
    busy
}
fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}
fn checklist_of(v: &Visitor) -> Value {
    let src = v.checklist.as_object().cloned().unwrap_or_default();
    let mut out = Map::new();
    for k in CHECKLIST_KEYS {
        let cv = src.get(k);
        let val = match cv {
            Some(Value::Object(m)) => json!({"checked": truthy(m.get("checked")), "text": m.get("text").and_then(|x| x.as_str()).unwrap_or("")}),
            _ => json!(truthy(cv)),
        };
        out.insert(k.into(), val);
    }
    Value::Object(out)
}
fn ranked(inner: &Inner) -> (HashMap<String, i64>, i64) {
    let mut rank = HashMap::new();
    let mut idx = 0i64;
    for v in &inner.state.visitors {
        if v.status == "WAITING" { rank.insert(v.id.clone(), idx); idx += 1; }
    }
    (rank, idx)
}
fn visitor_payload(app: &Shared, inner: &Inner, token: &str, now: i64, silent: bool) -> Value {
    let Some(v) = inner.state.visitors.iter().find(|x| x.session_token == token) else {
        return json!({"expired": true, "me": null, "now": now, "silent": silent});
    };
    let (rank, _) = ranked(inner);
    let ahead = if v.status == "WAITING" { rank.get(&v.id).copied().unwrap_or(0) } else { 0 };
    let (eta, progress): (Option<i64>, Option<i64>) = if v.status == "WAITING" {
        let pp = app.per_person_sec(now, &v.country);
        let mut m = (((ahead + 1) as f64 * pp) / 60.0).round() as i64;
        if m < 1 { m = 1; }
        if m >= 10 { m = (m / 5) * 5; }
        let total = v.ahead_at_join + 1;
        let prog = (100 * (v.ahead_at_join - ahead) + 50).div_euclid(total);
        (Some(m), Some(prog.clamp(5, 95)))
    } else if v.status == "CALLED" || v.status == "DONE" {
        (None, Some(100))
    } else { (None, None) };
    json!({
        "me": {
            "number": v.number, "country": v.country, "label": v.label(), "status": v.status,
            "joinedAt": v.joined_at, "endAt": v.end_at(),
            "assignedCounter": if v.status == "CALLED" { v.assigned_counter } else { None },
            "counterName": if v.status == "CALLED" { v.assigned_counter.and_then(counter_name) } else { None },
            "checklist": checklist_of(v),
        },
        "ahead": ahead, "eta": eta, "progress": progress, "now": now, "silent": silent,
    })
}
fn admin_payload(inner: &Inner, now: i64, silent: bool) -> Value {
    let visitors: Vec<Value> = inner.state.visitors.iter().map(|v| json!({
        "id": v.id, "number": v.number, "country": v.country, "label": v.label(), "status": v.status,
        "joinedAt": v.joined_at, "calledAt": v.called_at, "heldAt": v.held_at, "returnedAt": v.returned_at,
        "completedAt": v.completed_at, "steppedAt": v.stepped_at, "endAt": v.end_at(),
        "assignedCounter": v.assigned_counter, "online": v.online(now),
        "counterName": v.assigned_counter.and_then(counter_name),
        "checklist": checklist_of(v),
    })).collect();
    let mut names = Map::new();
    for c in [1i64, 2, 9, 10] { names.insert(c.to_string(), json!(counter_name(c).unwrap())); }
    json!({
        "visitors": visitors, "counters": inner.state.counters, "counterNames": names,
        "entry": inner.state.entry_token, "now": now, "silent": silent,
    })
}

// ---------- broadcast / push ----------
struct Conn {
    ip: String,
    token: Mutex<Option<String>>,
    counter: Mutex<Option<i64>>,
    staff: Mutex<bool>,
    staff_limiter: Limiter,
}
fn get_conn(app: &Shared, socket: &SocketRef) -> Arc<Conn> {
    if let Some(c) = socket.extensions.get::<Arc<Conn>>() { return c.clone(); }
    let c = Arc::new(Conn { ip: client_ip(app, socket), token: Mutex::new(None), counter: Mutex::new(None), staff: Mutex::new(false), staff_limiter: Limiter::new(60, 60_000) });
    socket.extensions.insert(c.clone());
    c
}
fn v_err(socket: &SocketRef, key: &str) { let _ = socket.emit("visitor-error", &json!({"key": key})); }
fn a_err(socket: &SocketRef, key: &str) { let _ = socket.emit("server-error", &json!({"key": key})); }

async fn ensure_today(app: &Shared) -> bool {
    let today = app.cfg.today_key();
    let rolled = {
        let mut inner = app.inner.lock().unwrap();
        if inner.state.date_key == today { false } else {
            println!("[rollover] {} -> {today}", inner.state.date_key);
            inner.state = fresh_state(&app.cfg, &today);
            inner.save_dirty = true;
            true
        }
    };
    if rolled {
        app.save_state_now();
        app.prune_history();
        broadcast(app, false).await;
    }
    rolled
}
async fn broadcast(app: &Shared, silent: bool) {
    let Some(io) = app.io() else { return };
    let now = now_ms();
    let (admin_p, display_p) = { let inner = app.inner.lock().unwrap(); (admin_payload(&inner, now, silent), display_payload(&inner, now)) };
    let _ = io.to("admins").emit("sync-state", &admin_p).await;
    let _ = io.to("displays").emit("display-state", &display_p).await;
    for s in io.sockets() {
        let conn = get_conn(app, &s);
        let Some(tok) = conn.token.lock().unwrap().clone() else { continue };
        let payload = { let inner = app.inner.lock().unwrap(); visitor_payload(app, &inner, &tok, now, silent) };
        let expired = payload.get("expired").and_then(|v| v.as_bool()).unwrap_or(false);
        let _ = s.emit("sync-state", &payload);
        if expired {
            s.leave(format!("v:{tok}"));
            *conn.token.lock().unwrap() = None;
        }
    }
}
fn send_visitor_state(app: &Shared, socket: &SocketRef) {
    let conn = get_conn(app, socket);
    let now = now_ms();
    let payload = {
        let inner = app.inner.lock().unwrap();
        match conn.token.lock().unwrap().clone() {
            Some(tok) => visitor_payload(app, &inner, &tok, now, true),
            None => json!({"expired": true, "me": null, "now": now, "silent": true}),
        }
    };
    let _ = socket.emit("sync-state", &payload);
}
fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> Vec<u8> { let mut m = HmacSha256::new_from_slice(salt).expect("hmac salt"); m.update(ikm); m.finalize().into_bytes().to_vec() }
fn hkdf_expand(prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::new(); let mut t: Vec<u8> = Vec::new(); let mut counter = 1u8;
    while out.len() < len { let mut m = HmacSha256::new_from_slice(prk).expect("hmac prk"); m.update(&t); m.update(info); m.update(&[counter]); t = m.finalize().into_bytes().to_vec(); out.extend_from_slice(&t); counter += 1; }
    out.truncate(len); out
}
fn push_encrypt(sub: &PushSub, payload: &[u8]) -> Option<Vec<u8>> {
    use aes_gcm::{aead::Aead, Aes128Gcm, KeyInit, Nonce};
    use p256::ecdh::EphemeralSecret;
    use p256::elliptic_curve::rand_core::OsRng;
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    use p256::PublicKey;
    let receiver_bytes = URL_SAFE_NO_PAD.decode(sub.keys.get("p256dh")?.as_str()?).ok()?;
    let auth = URL_SAFE_NO_PAD.decode(sub.keys.get("auth")?.as_str()?).ok()?;
    let receiver_pub = PublicKey::from_sec1_bytes(&receiver_bytes).ok()?;
    let eph = EphemeralSecret::random(&mut OsRng);
    let shared = eph.diffie_hellman(&receiver_pub);
    let sender_owned = eph.public_key().to_encoded_point(false);
    let sender_bytes = sender_owned.as_bytes();
    let salt = rand_bytes(16);
    let mut info = b"WebPushInfo\0".to_vec(); info.extend_from_slice(&receiver_bytes); info.extend_from_slice(sender_bytes);
    let ikm = hkdf_expand(&hkdf_extract(&auth, shared.raw_secret_bytes()), &info, 32);
    let prk2 = hkdf_extract(&salt, &ikm);
    let cek = hkdf_expand(&prk2, b"Content-Encoding: aes128gcm\0", 16);
    let nonce = hkdf_expand(&prk2, b"Content-Encoding: nonce\0", 12);
    let cipher = Aes128Gcm::new_from_slice(&cek).ok()?;
    let mut plain = payload.to_vec(); plain.push(0x02);
    let enc = cipher.encrypt(&Nonce::clone_from_slice(&nonce), plain.as_ref()).ok()?;
    let mut body = salt; body.extend_from_slice(&4096u32.to_be_bytes()); body.push(sender_bytes.len() as u8); body.extend_from_slice(sender_bytes); body.extend_from_slice(&enc);
    Some(body)
}
fn send_push_to_token(app: &Shared, token: &str, payload: &str) {
    let targets: Vec<PushSub> = app.push_subs.lock().unwrap().iter().filter(|s| s.token.as_deref() == Some(token)).cloned().collect();
    if targets.is_empty() { return; }
    let client = app.http_client.clone();
    let payload = payload.to_string();
    tokio::spawn(async move {
        for sub in targets {
            let Some(body) = push_encrypt(&sub, payload.as_bytes()) else { continue };
            // No VAPID Authorization (excluded by design): plain aes128gcm POST.
            let resp = client.post(&sub.endpoint)
                .header("Content-Encoding", "aes128gcm")
                .header("TTL", "120")
                .header("Urgency", "high")
                .body(body)
                .send().await;
            if let Ok(r) = &resp {
                if matches!(r.status().as_u16(), 404 | 410) { /* dead sub; cleanup left to next subscribe */ }
            }
        }
    });
}
fn start_push_repeat(app: &Shared, snap: &Visitor) {
    let (id, tok, called_at, label) = (snap.id.clone(), snap.session_token.clone(), snap.called_at, snap.label());
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(40)).await;
            let alive = {
                let inner = app.inner.lock().unwrap();
                inner.state.visitors.iter().any(|v| v.id == id && v.status == "CALLED" && v.called_at == called_at)
            };
            if !alive { break; }
            let payload = json!({"title": "Please go to the counter", "body": format!("Ticket {label} \u{2014} please proceed now."), "url": format!("{}/", app.cfg.base), "tag": format!("ukq-call-{id}")}).to_string();
            send_push_to_token(&app, &tok, &payload);
        }
    });
}
async fn call_visitor(app: &Shared, visitor_id: &str, counter: i64) -> Option<Visitor> {
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        let idx = inner.state.visitors.iter().position(|v| v.id == visitor_id)?;
        let now = now_ms();
        if inner.state.visitors[idx].status == "WAITING" {
            let vclone = inner.state.visitors[idx].clone();
            app.record_sample(&vclone, now);
        }
        inner.save_dirty = true;
        inner.state.counters.insert(counter.to_string(), Some(visitor_id.to_string()));
        let v = &mut inner.state.visitors[idx];
        v.status = "CALLED".into();
        v.called_at = Some(now);
        if v.first_called_at.is_none() { v.first_called_at = Some(now); }
        v.assigned_counter = Some(counter);
        v.clone()
    };
    app.persist(&snap);
    if let Some(io) = app.io() {
        let _ = io.to(format!("v:{}", snap.session_token)).emit("called", &json!({"id": snap.id, "counter": counter})).await;
    }
    let payload = json!({"title": "Please go to the counter", "body": format!("Ticket {} \u{2014} please proceed now.", snap.label()), "url": format!("{}/", app.cfg.base), "tag": format!("ukq-call-{}", snap.id)}).to_string();
    send_push_to_token(app, &snap.session_token, &payload);
    start_push_repeat(app, &snap);
    broadcast(app, false).await;
    Some(snap)
}
fn valid_counter(p: &Value) -> Option<i64> {
    let c = p.get("counter")?;
    let n = c.as_i64().or_else(|| c.as_f64().map(|f| f.round() as i64))?;
    (1..=COUNTER_COUNT).contains(&n).then_some(n)
}
fn admin_ok(app: &Shared, socket: &SocketRef, conn: &Arc<Conn>, counter: i64) {
    {
        let mut c = conn.counter.lock().unwrap();
        if let Some(prev) = *c {
            if prev != counter {
                let mut inner = app.inner.lock().unwrap();
                if inner.active_counters.get(&prev).map(|s| s.as_str()) == Some(socket.id.to_string().as_str()) { inner.active_counters.remove(&prev); }
            }
        }
        *c = Some(counter);
    }
    socket.join("admins");
    app.inner.lock().unwrap().active_counters.insert(counter, socket.id.to_string());
    let _ = socket.emit("admin-login-result", &json!({"ok": true, "counter": counter, "token": app.cfg.make_admin_token()}));
    let now = now_ms();
    let p = { let inner = app.inner.lock().unwrap(); admin_payload(&inner, now, true) };
    let _ = socket.emit("sync-state", &p);
}
fn kick_existing(app: &Shared, counter: i64, self_socket: &SocketRef) {
    let Some(io) = app.io() else { return };
    let existing_id = app.inner.lock().unwrap().active_counters.get(&counter).cloned();
    let Some(existing_id) = existing_id else { return };
    if existing_id == self_socket.id.to_string() { return; }
    for s in io.sockets() {
        if s.id.to_string() == existing_id {
            let _ = s.emit("force-logout", &json!({"reason": "duplicate_login"}));
            let _ = s.disconnect();
            break;
        }
    }
}
fn login_common(app: &Shared, socket: &SocketRef, p: &Value) -> Option<i64> {
    let conn = get_conn(app, socket);
    if !app.login_limiter.hit(&conn.ip) {
        let _ = socket.emit("admin-login-result", &json!({"ok": false, "key": "rate_limited"}));
        return None;
    }
    let counter = if p.is_object() { valid_counter(p) } else { None };
    let password = p.get("password").and_then(|v| v.as_str());
    match (counter, password) {
        (Some(c), Some(pw)) if pw.len() <= 200 => {
            if !safe_equal(pw, &app.cfg.admin_password) {
                let _ = socket.emit("admin-login-result", &json!({"ok": false, "key": "login_failed"}));
                return None;
            }
            Some(c)
        }
        _ => {
            let _ = socket.emit("admin-login-result", &json!({"ok": false, "key": "invalid_request"}));
            None
        }
    }
}

// ---------- socket handlers ----------
async fn h_visitor_join(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let conn = get_conn(&app, &socket);
    let Some(p) = data.as_object() else { return v_err(&socket, "invalid_request") };
    let session_token = p.get("sessionToken");
    if let Some(t) = session_token {
        if t.as_str().map(is_token) != Some(true) { return v_err(&socket, "invalid_request"); }
    }
    let country = p.get("country");
    if let Some(c) = country {
        if c.as_str().map(|s| app.cfg.countries.iter().any(|x| x == s)) != Some(true) { return v_err(&socket, "invalid_request"); }
    }
    // resolve existing
    let existing_token = session_token.and_then(|t| t.as_str()).map(|t| t.to_string());
    let found: Option<Visitor> = {
        let inner = app.inner.lock().unwrap();
        existing_token.as_ref().and_then(|tok| inner.state.visitors.iter().find(|v| &v.session_token == tok).cloned())
    };
    let (visitor, created) = if let Some(v) = found {
        (v, false)
    } else {
        let join_country: Option<String> = match country.and_then(|c| c.as_str()) {
            Some(c) => Some(c.to_string()),
            None if app.cfg.countries.len() == 1 => Some(app.cfg.countries[0].clone()),
            None => None,
        };
        let Some(jc) = join_country else { return v_err(&socket, "pick_country") };
        if app.cfg.require_entry {
            let entry_ok = {
                let inner = app.inner.lock().unwrap();
                p.get("entry").and_then(|e| e.as_str()).map(|e| is_entry(e) && safe_equal(e, &inner.state.entry_token)) == Some(true)
            };
            if !entry_ok {
                let has_entry = p.get("entry").map(|e| !e.is_null()).unwrap_or(false);
                return v_err(&socket, if has_entry { "qr_expired" } else { "scan_required" });
            }
        }
        if !app.join_limiter.hit(&conn.ip) { return v_err(&socket, "rate_limited"); }
        let vlang = norm_lang(p.get("lang").and_then(|l| l.as_str()).unwrap_or("en"));
        let (v, ) = {
            let mut inner = app.inner.lock().unwrap();
            (create_visitor(&app, &mut inner, &jc, vlang),)
        };
        (v, true)
    };
    // bind socket
    {
        let mut tok = conn.token.lock().unwrap();
        if let Some(old) = tok.clone() {
            if old != visitor.session_token { socket.leave(format!("v:{old}")); }
        }
        *tok = Some(visitor.session_token.clone());
    }
    socket.join(format!("v:{}", visitor.session_token));
    let state_payload = {
        let mut inner = app.inner.lock().unwrap();
        let was_online = inner.state.visitors.iter().find(|v| v.id == visitor.id).map(|v| v.online(now_ms())).unwrap_or(false);
        if let Some(stored) = inner.state.visitors.iter_mut().find(|v| v.id == visitor.id) { stored.last_ping = now_ms(); }
        let p = visitor_payload(&app, &inner, &visitor.session_token, now_ms(), true);
        (was_online, p)
    };
    let _ = socket.emit("visitor-joined", &json!({"sessionToken": visitor.session_token, "number": visitor.number, "label": visitor.label(), "created": created, "state": state_payload.1}));
    if created {
        if let Some(io) = app.io() { let _ = io.to("admins").emit("arrived", &json!({"id": visitor.id, "label": visitor.label()})).await; }
        broadcast(&app, false).await;
    } else if !state_payload.0 {
        broadcast(&app, true).await;
    }
}
fn own_visitor(app: &Shared, socket: &SocketRef, p: &Value) -> Option<Visitor> {
    let tok = p.get("sessionToken")?.as_str()?;
    if !is_token(tok) { return None; }
    let conn = get_conn(app, socket);
    if conn.token.lock().unwrap().as_deref() != Some(tok) { return None; }
    let inner = app.inner.lock().unwrap();
    inner.state.visitors.iter().find(|v| v.session_token == tok).cloned()
}
async fn h_visitor_return(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    {
    let Some(v) = own_visitor(&app, &socket, &data) else { return v_err(&socket, "invalid_request") };
    if v.status != "HELD" { return send_visitor_state(&app, &socket); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.status = "RETURNED".into(); s.returned_at = Some(now_ms()); s.clone()
    };
    app.persist(&snap);
    if let Some(io) = app.io() { let _ = io.to("admins").emit("returned", &json!({"id": snap.id, "label": snap.label()})).await; }
    broadcast(&app, false).await;
}
}

async fn h_visitor_step_away(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    {
    let Some(v) = own_visitor(&app, &socket, &data) else { return v_err(&socket, "invalid_request") };
    if v.status != "WAITING" { return send_visitor_state(&app, &socket); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.status = "AWAY".into(); s.stepped_at = Some(now_ms()); s.clone()
    };
    app.persist(&snap);
    broadcast(&app, false).await;
}
}

async fn h_visitor_return_from_away(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    {
    let Some(v) = own_visitor(&app, &socket, &data) else { return v_err(&socket, "invalid_request") };
    if v.status != "AWAY" { return send_visitor_state(&app, &socket); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        rejoin_queue(&mut inner, &mut v.clone());
        inner.save_dirty = true;
        inner.state.visitors.iter().find(|x| x.id == v.id).unwrap().clone()
    };
    app.persist(&snap);
    broadcast(&app, false).await;
}
}

async fn h_visitor_cancel(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    {
    let Some(v) = own_visitor(&app, &socket, &data) else { return v_err(&socket, "invalid_request") };
    if !["WAITING", "AWAY", "HELD", "RETURNED"].contains(&v.status.as_str()) { return send_visitor_state(&app, &socket); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.status = "CANCELLED".into(); s.completed_at = Some(now_ms()); s.clone()
    };
    app.persist(&snap);
    if let Some(io) = app.io() { let _ = io.to("admins").emit("cancelled", &json!({"id": snap.id, "label": snap.label()})).await; }
    broadcast(&app, false).await;
}
}

async fn h_visitor_ping(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    {
    let Some(v) = own_visitor(&app, &socket, &data) else { return };
    let was_online = {
        let mut inner = app.inner.lock().unwrap();
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        let was = s.online(now_ms());
        s.last_ping = now_ms();
        was
    };
    if !was_online { broadcast(&app, true).await; }
}
}

async fn h_visitor_checklist(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    {
    let Some(v) = own_visitor(&app, &socket, &data) else { return v_err(&socket, "invalid_request") };
    let cl = data.get("checklist").and_then(|c| c.as_object()).cloned().unwrap_or_default();
    let mut next = Map::new();
    for k in CHECKLIST_KEYS {
        let cv = cl.get(k);
        let val = match cv {
            Some(Value::Object(m)) => json!({"checked": truthy(m.get("checked")), "text": m.get("text").and_then(|x| x.as_str()).unwrap_or("")}),
            _ => json!(truthy(cv)),
        };
        next.insert(k.into(), val);
    }
    {
        let mut inner = app.inner.lock().unwrap();
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.checklist = Value::Object(next);
    }
    broadcast(&app, true).await;
}
}

async fn h_admin_login(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let conn = get_conn(&app, &socket);
    let Some(counter) = login_common(&app, &socket, &data) else { return };
    let existing_id = { app.inner.lock().unwrap().active_counters.get(&counter).cloned() };
    if let Some(eid) = existing_id { if eid != socket.id.to_string() {
        let exists = app.io().map(|io| io.sockets().iter().any(|sk| sk.id.to_string() == eid)).unwrap_or(false);
        if exists { let _ = socket.emit("admin-login-result", &json!({"ok": false, "key": "counter_busy"})); return; }
    } }
    admin_ok(&app, &socket, &conn, counter);
}
async fn h_admin_force_login(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let conn = get_conn(&app, &socket);
    let Some(counter) = login_common(&app, &socket, &data) else { return };
    kick_existing(&app, counter, &socket);
    admin_ok(&app, &socket, &conn, counter);
}
async fn h_admin_resume(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let conn = get_conn(&app, &socket);
    let counter = if data.is_object() { valid_counter(&data) } else { None };
    let tok = data.get("token").cloned().unwrap_or(Value::Null);
    if counter.is_none() || !app.cfg.check_token(&tok, true) {
        if !app.login_limiter.hit(&conn.ip) {
            let _ = socket.emit("admin-login-result", &json!({"ok": false, "key": "rate_limited"}));
        } else {
            let _ = socket.emit("admin-login-result", &json!({"ok": false, "key": "admin_session_expired"}));
        }
        return;
    }
    let counter = counter.unwrap();
    kick_existing(&app, counter, &socket);
    admin_ok(&app, &socket, &conn, counter);
}
async fn h_staff_login(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let conn = get_conn(&app, &socket);
    if !app.login_limiter.hit(&conn.ip) { let _ = socket.emit("staff-login-result", &json!({"ok": false, "key": "rate_limited"})); return; }
    let pw = data.get("password").and_then(|v| v.as_str());
    match pw {
        Some(pw) if pw.len() <= 200 && safe_equal(pw, &app.cfg.admin_password) => {
            *conn.staff.lock().unwrap() = true;
            let _ = socket.emit("staff-login-result", &json!({"ok": true}));
        }
        _ => { let _ = socket.emit("staff-login-result", &json!({"ok": false, "key": "login_failed"})); }
    }
}
async fn h_staff_issue(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let conn = get_conn(&app, &socket);
    if !*conn.staff.lock().unwrap() { return a_err(&socket, "err_not_logged_in"); }
    if !conn.staff_limiter.hit(&conn.ip) { return a_err(&socket, "rate_limited"); }
    let country = data.get("country").and_then(|c| c.as_str()).filter(|c| app.cfg.countries.iter().any(|x| x == c)).unwrap_or(&app.cfg.countries[0]).to_string();
    let v = { let mut inner = app.inner.lock().unwrap(); create_visitor(&app, &mut inner, &country, "en") };
    let _ = socket.emit("staff-issued", &json!({"number": v.number, "label": v.label(), "country": v.country}));
    if let Some(io) = app.io() { let _ = io.to("admins").emit("arrived", &json!({"id": v.id, "label": v.label()})).await; }
    broadcast(&app, false).await;
}
fn admin_counter_of(app: &Shared, socket: &SocketRef) -> Option<i64> { get_conn(app, socket).counter.lock().unwrap().clone() }
fn visitor_by_id(inner: &Inner, p: &Value) -> Option<Visitor> {
    let id = p.get("id")?.as_str()?;
    if !is_id(id) { return None; }
    inner.state.visitors.iter().find(|v| v.id == id).cloned()
}
async fn h_admin_set_counter(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let Some(nc) = (if data.is_object() { valid_counter(&data) } else { None }) else { return a_err(&socket, "invalid_request") };
    let busy = {
        let inner = app.inner.lock().unwrap();
        inner.active_counters.get(&nc).map(|id| id != &socket.id.to_string()).unwrap_or(false)
    };
    if busy {
        let exists = { let inner = app.inner.lock().unwrap(); let eid = inner.active_counters.get(&nc).cloned().unwrap_or_default(); drop(inner); app.io().map(|io| io.sockets().iter().any(|s| s.id.to_string() == eid)).unwrap_or(false) };
        if exists { return a_err(&socket, "err_counter_busy_session"); }
    }
    {
        let mut inner = app.inner.lock().unwrap();
        if inner.active_counters.get(&c).map(|s| s.as_str()) == Some(socket.id.to_string().as_str()) { inner.active_counters.remove(&c); }
        inner.active_counters.insert(nc, socket.id.to_string());
    }
    *get_conn(&app, &socket).counter.lock().unwrap() = Some(nc);
    let _ = socket.emit("admin-counter", &json!({"counter": nc}));
}
}

async fn h_admin_next(socket: SocketRef, Data(_data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let next_id = {
        let mut inner = app.inner.lock().unwrap();
        if counter_busy(&mut inner, c) { return a_err(&socket, "err_counter_busy"); }
        inner.state.visitors.iter().find(|v| v.status == "WAITING").map(|v| v.id.clone())
    };
    let Some(id) = next_id else { return a_err(&socket, "err_no_waiting") };
    call_visitor(&app, &id, c).await;
}
}

async fn h_admin_call(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let v = { let inner = app.inner.lock().unwrap(); visitor_by_id(&inner, &data) };
    let Some(v) = v else { return a_err(&socket, "err_not_found") };
    if !["WAITING", "HELD", "RETURNED"].contains(&v.status.as_str()) { return a_err(&socket, "err_bad_state"); }
    { let mut inner = app.inner.lock().unwrap(); if counter_busy(&mut inner, c) { return a_err(&socket, "err_counter_busy"); } }
    call_visitor(&app, &v.id, c).await;
}
}

async fn h_admin_recall(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let v = { let inner = app.inner.lock().unwrap(); visitor_by_id(&inner, &data) };
    let Some(v) = v else { return a_err(&socket, "err_not_found") };
    if v.status != "CALLED" { return a_err(&socket, "err_bad_state"); }
    if v.assigned_counter != Some(c) { return a_err(&socket, "err_wrong_counter"); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.called_at = Some(now_ms());
        s.clone()
    };
    app.persist(&snap);
    if let Some(io) = app.io() {
        let _ = io.to(format!("v:{}", snap.session_token)).emit("called", &json!({"id": snap.id, "counter": c})).await;
    }
    let payload = json!({"title": "Please go to the counter", "body": format!("Ticket {} \u{2014} please proceed now.", snap.label()), "url": format!("{}/", app.cfg.base), "tag": format!("ukq-call-{}", snap.id)}).to_string();
    send_push_to_token(&app, &snap.session_token, &payload);
    start_push_repeat(&app, &snap);
    broadcast(&app, false).await;
}
}

async fn h_admin_hold(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let v = { let inner = app.inner.lock().unwrap(); visitor_by_id(&inner, &data) };
    let Some(v) = v else { return a_err(&socket, "err_not_found") };
    if v.status == "CALLED" {
        if v.assigned_counter != Some(c) { return a_err(&socket, "err_wrong_counter"); }
    } else if v.status != "WAITING" { return a_err(&socket, "err_bad_state"); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        if inner.state.counters.get(&c.to_string()).cloned().flatten().as_deref() == Some(v.id.as_str()) { inner.state.counters.insert(c.to_string(), None); }
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.status = "HELD".into(); s.held_at = Some(now_ms()); s.clone()
    };
    app.persist(&snap);
    broadcast(&app, false).await;
}
}

async fn h_admin_done(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let v = { let inner = app.inner.lock().unwrap(); visitor_by_id(&inner, &data) };
    let Some(v) = v else { return a_err(&socket, "err_not_found") };
    if v.status != "CALLED" { return a_err(&socket, "err_bad_state"); }
    if v.assigned_counter != Some(c) { return a_err(&socket, "err_wrong_counter"); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        if inner.state.counters.get(&c.to_string()).cloned().flatten().as_deref() == Some(v.id.as_str()) { inner.state.counters.insert(c.to_string(), None); }
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.status = "DONE".into(); s.completed_at = Some(now_ms()); s.clone()
    };
    app.persist(&snap);
    broadcast(&app, false).await;
}
}

async fn h_admin_reject(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let v = { let inner = app.inner.lock().unwrap(); visitor_by_id(&inner, &data) };
    let Some(v) = v else { return a_err(&socket, "err_not_found") };
    if v.status != "CALLED" { return a_err(&socket, "err_bad_state"); }
    if v.assigned_counter != Some(c) { return a_err(&socket, "err_wrong_counter"); }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        if inner.state.counters.get(&c.to_string()).cloned().flatten().as_deref() == Some(v.id.as_str()) { inner.state.counters.insert(c.to_string(), None); }
        inner.save_dirty = true;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
        s.status = "REJECT".into(); s.completed_at = Some(now_ms()); s.clone()
    };
    app.persist(&snap);
    broadcast(&app, false).await;
}
}

async fn h_admin_force_close(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let v = { let inner = app.inner.lock().unwrap(); visitor_by_id(&inner, &data) };
    let Some(v) = v else { return a_err(&socket, "err_not_found") };
    if v.status == "CALLED" {
        if v.assigned_counter != Some(c) { return a_err(&socket, "err_wrong_counter"); }
        let snap = {
            let mut inner = app.inner.lock().unwrap();
            inner.save_dirty = true;
            if inner.state.counters.get(&c.to_string()).cloned().flatten().as_deref() == Some(v.id.as_str()) { inner.state.counters.insert(c.to_string(), None); }
            inner.last_force_closed = Some(ForceClosed { visitor_id: v.id.clone(), counter: c, label: v.label(), timestamp: now_ms() });
            let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
            s.status = "DONE".into(); s.completed_at = Some(now_ms());
            s.clone()
        };
        app.persist(&snap);
        broadcast(&app, false).await;
        let _ = socket.emit("force-closed", &json!({"label": snap.label()}));
        return;
    }
    if ["WAITING", "RETURNED", "HELD", "AWAY"].contains(&v.status.as_str()) && !v.online(now_ms()) {
        let snap = {
            let mut inner = app.inner.lock().unwrap();
            inner.save_dirty = true;
            let s = inner.state.visitors.iter_mut().find(|x| x.id == v.id).unwrap();
            s.status = "CANCELLED".into(); s.completed_at = Some(now_ms()); s.clone()
        };
        app.persist(&snap);
        broadcast(&app, false).await;
        return;
    }
    a_err(&socket, "err_bad_state");
}
}

async fn h_admin_undo_close(socket: SocketRef, Data(_data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(_c) = admin_counter_of(&app, &socket) else { return a_err(&socket, "err_not_logged_in") };
    {
    let fc = { app.inner.lock().unwrap().last_force_closed.clone() };
    let Some(fc) = fc else { return a_err(&socket, "err_not_found") };
    if now_ms() - fc.timestamp > 30_000 {
        app.inner.lock().unwrap().last_force_closed = None;
        return a_err(&socket, "err_not_found");
    }
    let v = { let inner = app.inner.lock().unwrap(); inner.state.visitors.iter().find(|x| x.id == fc.visitor_id).cloned() };
    let Some(v) = v else { app.inner.lock().unwrap().last_force_closed = None; return a_err(&socket, "err_bad_state") };
    if v.status != "DONE" { app.inner.lock().unwrap().last_force_closed = None; return a_err(&socket, "err_bad_state"); }
    { let mut inner = app.inner.lock().unwrap(); if counter_busy(&mut inner, fc.counter) { return a_err(&socket, "err_counter_busy"); } }
    let snap = {
        let mut inner = app.inner.lock().unwrap();
        inner.save_dirty = true;
        inner.state.counters.insert(fc.counter.to_string(), Some(fc.visitor_id.clone()));
        inner.last_force_closed = None;
        let s = inner.state.visitors.iter_mut().find(|x| x.id == fc.visitor_id).unwrap();
        s.status = "CALLED".into(); s.called_at = Some(now_ms()); s.completed_at = None; s.assigned_counter = Some(fc.counter);
        s.clone()
    };
    app.persist(&snap);
    if let Some(io) = app.io() { let _ = io.to(format!("v:{}", snap.session_token)).emit("called", &json!({"id": snap.id, "counter": fc.counter})).await; }
    broadcast(&app, false).await;
    if let Some(io) = app.io() { let _ = io.to("admins").emit("undo-success", &json!({"label": fc.label})).await; }
}
}

async fn h_subscribe_push(socket: SocketRef, Data(data): Data<Value>, app: SState<Shared>) {
    ensure_today(&app).await;
    let Some(endpoint) = data.get("endpoint").and_then(|v| v.as_str()) else { return };
    let Some(keys) = data.get("keys").and_then(|v| v.as_object()).cloned() else { return };
    // JS only stored on socket.data; here actually register (linked to current visitor token if joined)
    let conn = get_conn(&app, &socket);
    let token = conn.token.lock().unwrap().clone();
    let role = data.get("role").and_then(|v| v.as_str()).unwrap_or("security").to_string();
    let mut subs = app.push_subs.lock().unwrap();
    subs.retain(|s| s.endpoint != endpoint);
    subs.push(PushSub { endpoint: endpoint.into(), keys, role, token });
    app.push_dirty.store(true, std::sync::atomic::Ordering::SeqCst);
}
async fn h_disconnect(s: SocketRef, app: SState<Shared>) {
    if let Some(conn) = s.extensions.get::<Arc<Conn>>() {
        if let Some(counter) = conn.counter.lock().unwrap().clone() {
            let mut inner = app.inner.lock().unwrap();
            if inner.active_counters.get(&counter).map(|id| id.as_str()) == Some(s.id.to_string().as_str()) { inner.active_counters.remove(&counter); }
        }
    }
}
async fn on_connect(socket: SocketRef, app: SState<Shared>) {
    let ip = client_ip(&app, &socket);
    socket.extensions.insert(Arc::new(Conn {
        ip, token: Mutex::new(None), counter: Mutex::new(None), staff: Mutex::new(false),
        staff_limiter: Limiter::new(60, 60_000),
    }));
    socket.on("visitor-join", h_visitor_join);
    socket.on("visitor-return", h_visitor_return);
    socket.on("visitor-step-away", h_visitor_step_away);
    socket.on("visitor-return-from-away", h_visitor_return_from_away);
    socket.on("visitor-cancel", h_visitor_cancel);
    socket.on("visitor-ping", h_visitor_ping);
    socket.on("visitor-checklist", h_visitor_checklist);
    socket.on("admin-login", h_admin_login);
    socket.on("admin-force-login", h_admin_force_login);
    socket.on("admin-resume", h_admin_resume);
    socket.on("staff-login", h_staff_login);
    socket.on("staff-issue", h_staff_issue);
    socket.on("admin-set-counter", h_admin_set_counter);
    socket.on("admin-next", h_admin_next);
    socket.on("admin-call", h_admin_call);
    socket.on("admin-call-again", h_admin_call);
    socket.on("admin-recall", h_admin_recall);
    socket.on("admin-hold", h_admin_hold);
    socket.on("admin-done", h_admin_done);
    socket.on("admin-reject", h_admin_reject);
    socket.on("admin-force-close", h_admin_force_close);
    socket.on("admin-undo-close", h_admin_undo_close);
    socket.on("subscribe-push", h_subscribe_push);
    socket.on("display-subscribe", h_display_subscribe);
    socket.on_disconnect(h_disconnect);

}
fn client_ip(app: &Shared, socket: &SocketRef) -> String {
    let parts = socket.req_parts();
    if app.cfg.trust_proxy {
        if let Some(xf) = parts.headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(last) = xf.rsplit(',').next() {
                let last = last.trim();
                if !last.is_empty() { return last.to_string(); }
            }
        }
    }
    if let Some(ci) = parts.extensions.get::<ConnectInfo<SocketAddr>>() {
        return ci.0.ip().to_string();
    }
    "unknown".into()
}

// ---------- HTTP ----------
fn req_ip(app: &Shared, headers: &HeaderMap, conn: ConnectInfo<SocketAddr>) -> String {
    if app.cfg.trust_proxy {
        if let Some(xf) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(last) = xf.rsplit(',').next().map(|s| s.trim()).filter(|s| !s.is_empty()) { return last.to_string(); }
        }
    }
    conn.0.ip().to_string()
}
async fn security_headers(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let is_vfs_proxy = path.contains("/display/vfs/");
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    if !is_vfs_proxy {
        h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    }
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    res
}

// ---------- public display ----------
const VFS_ORIGIN: &str = "https://iqms.vfsglobal.com";

fn display_payload(inner: &Inner, now: i64) -> Value {
    let waiting = inner.state.visitors.iter().filter(|v| v.status == "WAITING").count();
    let mut called: Vec<&Visitor> = inner.state.visitors.iter()
        .filter(|v| v.status == "CALLED" && v.assigned_counter.is_some())
        .collect();
    called.sort_by(|a, b| b.called_at.unwrap_or(0).cmp(&a.called_at.unwrap_or(0)));
    let tickets: Vec<Value> = called.into_iter().take(12).map(|v| {
        let c = v.assigned_counter.unwrap_or(0);
        json!({
            "id": v.id, "label": v.label(), "country": v.country, "number": v.number,
            "counter": c,
            "counterName": counter_name(c).map(|s| s.to_string()).unwrap_or_else(|| format!("Counter {c}")),
            "calledAt": v.called_at,
            "lang": norm_lang(&v.lang),
        })
    }).collect();
    json!({"now": now, "waiting": waiting, "tickets": tickets})
}

async fn h_display_state(app: AxState<Shared>) -> Response {
    ensure_today(&app).await;
    let payload = { let inner = app.inner.lock().unwrap(); display_payload(&inner, now_ms()) };
    let mut res = (StatusCode::OK, Json(payload)).into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn tts_voice(lang: &str) -> &'static str {
    match norm_lang(lang) {
        "ko" => "ko-KR-SunHiNeural",
        "zh" => "zh-CN-XiaoxiaoNeural",
        "ru" => "ru-RU-SvetlanaNeural",
        _ => "en-GB-SoniaNeural",
    }
}
fn announce_text(lang: &str, label: &str, counter: i64) -> String {
    let name = counter_name(counter);
    match norm_lang(lang) {
        "ko" => {
            let target = name.map(|s| s.to_string()).unwrap_or_else(|| format!("카운터 {counter}"));
            format!("{label} 호출되었습니다. 다음의 카운터로 와주세요. {target}.")
        }
        "zh" => {
            let target = name.map(|s| s.to_string()).unwrap_or_else(|| format!("{counter} 号柜台"));
            format!("{label} 号已呼叫。请前往 {target}。")
        }
        "ru" => match name {
            Some(n) => format!("Талон {label} вызван. Пожалуйста, подойдите к стойке {n}."),
            None => format!("Талон {label} вызван. Пожалуйста, подойдите к окну {counter}."),
        },
        _ => {
            let target = name.map(|s| s.to_string()).unwrap_or_else(|| format!("counter {counter}"));
            format!("Ticket {label} has been called. Please proceed to {target}.")
        }
    }
}
async fn edge_tts(text: &str, voice: &str) -> Result<Vec<u8>, String> {
    use msedge_tts::tts::client::tokio_runtime::connect_async;
    use msedge_tts::tts::SpeechConfig;
    let cfg = SpeechConfig {
        voice_name: voice.to_string(),
        audio_format: "audio-24khz-48kbitrate-mono-mp3".to_string(),
        pitch: 0, rate: 0, volume: 0,
    };
    let work = async move {
        let mut client = connect_async().await?;
        client.synthesize(text, &cfg).await
    };
    let audio = match tokio::time::timeout(Duration::from_secs(15), work).await {
        Err(_) => return Err("timeout".to_string()),
        Ok(Err(e)) => return Err(format!("edge-tts failed: {e}")),
        Ok(Ok(a)) => a,
    };
    if audio.audio_bytes.is_empty() { return Err("edge-tts sent no audio".to_string()); }
    Ok(audio.audio_bytes)
}
fn tts_cache() -> &'static Mutex<HashMap<String, Vec<u8>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}
fn tts_cache_file(root: &Path, lang: &str, label: &str, counter: i64) -> PathBuf {
    let safe: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    root.join("tts-cache").join(format!("{lang}-{counter}-{safe}.mp3"))
}
fn tts_mp3_response(bytes: Vec<u8>) -> Response {
    let mut res = Response::new(Body::from(bytes));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=86400"));
    res
}
async fn h_display_tts(app: AxState<Shared>, conn: ConnectInfo<SocketAddr>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let ip = req_ip(&app, &headers, conn);
    if !app.tts_limiter.hit(&ip) {
        return no_store(json_err(StatusCode::TOO_MANY_REQUESTS, "Too many voice requests. Try again in a minute."));
    }
    let label = body.get("label").and_then(|v| v.as_str()).unwrap_or("").trim();
    let counter = body.get("counter").and_then(|v| v.as_i64()).unwrap_or(0);
    let lang = norm_lang(body.get("lang").and_then(|v| v.as_str()).unwrap_or("en"));
    if label.is_empty() || label.len() > 20 || !(1..=COUNTER_COUNT).contains(&counter) {
        return no_store(json_err(StatusCode::BAD_REQUEST, "invalid_request"));
    }
    let key = format!("{lang}|{label}|{counter}");
    if let Some(bytes) = tts_cache().lock().unwrap().get(&key).cloned() {
        return tts_mp3_response(bytes);
    }
    let file = tts_cache_file(&app.cfg.root, lang, label, counter);
    if let Ok(bytes) = tokio::fs::read(&file).await {
        if !bytes.is_empty() {
            let mut cache = tts_cache().lock().unwrap();
            if cache.len() >= 400 { cache.clear(); }
            cache.insert(key, bytes.clone());
            return tts_mp3_response(bytes);
        }
    }
    let text = announce_text(lang, label, counter);
    match edge_tts(&text, tts_voice(lang)).await {
        Ok(bytes) => {
            {
                let mut cache = tts_cache().lock().unwrap();
                if cache.len() >= 400 { cache.clear(); }
                cache.insert(key, bytes.clone());
            }
            if let Some(dir) = file.parent() {
                if tokio::fs::create_dir_all(dir).await.is_ok() {
                    if let Err(e) = tokio::fs::write(&file, &bytes).await {
                        eprintln!("[tts] could not save cache file: {e}");
                    }
                }
            }
            tts_mp3_response(bytes)
        }
        Err(e) => {
            eprintln!("[tts] {e}");
            no_store(json_err(StatusCode::SERVICE_UNAVAILABLE, "tts_unavailable"))
        }
    }
}

async fn h_display_subscribe(socket: SocketRef, app: SState<Shared>) {
    ensure_today(&app).await;
    socket.join("displays");
    let payload = { let inner = app.inner.lock().unwrap(); display_payload(&inner, now_ms()) };
    let _ = socket.emit("display-state", &payload);
}

async fn h_vfs_proxy(app: AxState<Shared>, method: Method, uri: Uri, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let mut path = uri.path();
    if !app.cfg.base.is_empty() {
        if let Some(rest) = path.strip_prefix(app.cfg.base.as_str()) { path = rest; }
    }
    let Some(sub) = path.strip_prefix("/display/vfs") else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    if !sub.starts_with("/iTokenDisplay/") {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let mut target = format!("{VFS_ORIGIN}{sub}");
    if let Some(q) = uri.query() { target.push('?'); target.push_str(q); }
    let rmethod = reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = app.http_client.request(rmethod, &target)
        .header(reqwest::header::ACCEPT, headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("*/*"))
        .header(reqwest::header::USER_AGENT, "ukqms-display-proxy")
        .timeout(Duration::from_secs(15));
    if let Some(ct) = headers.get(header::CONTENT_TYPE) {
        if let Ok(ct) = ct.to_str() { req = req.header(reqwest::header::CONTENT_TYPE, ct); }
    }
    if method == Method::POST { req = req.body(body.to_vec()); }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("VFS display unavailable: {e}")).into_response(),
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let ct = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("VFS display read failed: {e}")).into_response(),
    };
    let is_text = ct.contains("text/html") || ct.contains("text/css") || ct.contains("javascript")
        || ct.contains("application/json") || ct.contains("xml") || ct.contains("text/plain");
    let body_bytes: Vec<u8> = if is_text {
        let text = String::from_utf8_lossy(&bytes);
        let prefix = format!("{}/display/vfs", app.cfg.base);
        text.replace("/iTokenDisplay/", &format!("{prefix}/iTokenDisplay/")).into_bytes()
    } else { bytes.to_vec() };
    let mut res = Response::new(Body::from(body_bytes));
    *res.status_mut() = status;
    if let Ok(v) = HeaderValue::from_str(if ct.is_empty() { "application/octet-stream" } else { &ct }) {
        res.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}
fn send_page(app: &Shared, name: &str) -> Response {
    let path = app.cfg.pub_dir().join(name);
    match std::fs::read_to_string(&path) {
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Page unavailable").into_response(),
        Ok(html) => {
            let today = app.cfg.today_key();
            let today_d = format!("{}-{}-{}", &today[0..4], &today[4..6], &today[6..8]);
            let html = html
                .replace("__API_BASE__", &app.cfg.api_public_base)
                .replace("__BASE__", &app.cfg.base)
                .replace("__TODAY__", &today_d)
                .replace("__COUNTRIES__", &app.cfg.countries.join(","))
                .replace("__SUPPORT_PHONE__", &esc_attr(&app.cfg.support_phone))
                .replace("__SUPPORT_HOURS__", &esc_attr(&app.cfg.support_hours));
            let mut res = (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response();
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
    }
}
fn is_report_date(v: &str) -> bool {
    let b = v.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' { return false; }
    if !v.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) { return false; }
    chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").map(|d| d.format("%Y-%m-%d").to_string() == v).unwrap_or(false)
}
fn is_report_range(from: &str, to: &str) -> bool {
    if !is_report_date(from) || !is_report_date(to) || from > to { return false; }
    let p = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
    p(to) - p(from) <= 365 * DAY_MS
}
fn format_report_time(app: &Shared, v: Option<i64>) -> String {
    match v {
        None => String::new(),
        Some(ts) => app.cfg.shifted(ts).format("%H:%M").to_string(),
    }
}
fn format_duration(start: i64, end: Option<i64>) -> String {
    match end {
        None => String::new(),
        Some(e) => {
            let secs = ((e - start) / 1000).max(0);
            format!("{:02}:{:02}", secs / 60, secs % 60)
        }
    }
}
fn format_ticket_report(app: &Shared, r: &ReportRow) -> Value {
    let country = r.country.trim().to_string();
    let date = r.date.trim();
    let date_fmt = if date.len() >= 8 { format!("{}-{}-{}", &date[0..4], &date[4..6], &date[6..8]) } else { date.to_string() };
    json!({
        "id": r.ticket_id, "date": date_fmt, "country": country, "number": r.number,
        "ticket": format!("{country}{}", r.number),
        "issuedAt": format_report_time(app, Some(r.issued_at)),
        "calledAt": format_report_time(app, r.first_called_at),
        "waitingTime": format_duration(r.issued_at, r.first_called_at),
        "counterNo": r.counter_no.map(|n| json!(n)).unwrap_or(json!("")),
        "completedAt": format_report_time(app, r.completed_at),
        "serviceTime": format_duration(r.first_called_at.unwrap_or(0), r.completed_at).if_null(r.first_called_at),
        "status": if r.status == "REJECT" { "Reject".to_string() } else { r.status.clone() },
    })
}
trait IfNull { fn if_null(self, cond: Option<i64>) -> String; }
impl IfNull for String {
    fn if_null(self, cond: Option<i64>) -> String { if cond.is_none() { String::new() } else { self } }
}
fn json_err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"ok": false, "message": msg}))).into_response()
}
fn require_report_auth(app: &Shared, ip: &str, body: &Value) -> Result<(), Response> {
    if !app.report_limiter.hit(ip) {
        return Err(json_err(StatusCode::TOO_MANY_REQUESTS, "Too many attempts. Try again shortly."));
    }
    if app.cfg.report_admin.is_empty() {
        return Err(json_err(StatusCode::SERVICE_UNAVAILABLE, "REPORT_ADMIN is not configured on the server."));
    }
    let tok = body.get("token").cloned().unwrap_or(Value::Null);
    if !body.is_object() || !app.cfg.check_token(&tok, false) {
        return Err(json_err(StatusCode::UNAUTHORIZED, "Report login required."));
    }
    Ok(())
}
async fn load_report_tickets(app: &Shared, ip: &str, body: &Value) -> Result<Vec<Value>, Response> {
    require_report_auth(app, ip, body)?;
    let from = body.get("from").and_then(|v| v.as_str()).unwrap_or("");
    let to = body.get("to").and_then(|v| v.as_str()).unwrap_or("");
    if !is_report_range(from, to) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Choose a valid date range of up to 366 days."));
    }
    let (from_c, to_c) = (from.replace('-', ""), to.replace('-', ""));
    let db = app.db.clone();
    let rows = tokio::task::spawn_blocking(move || db.list_tickets(&from_c, &to_c)).await
        .map_err(|e| { eprintln!("[reports] task failed: {e}"); json_err(StatusCode::SERVICE_UNAVAILABLE, "Report query failed. Check server logs.") })?
        .map_err(|e| { eprintln!("[reports] ticket query failed: {e}"); json_err(StatusCode::SERVICE_UNAVAILABLE, "Report query failed. Check server logs.") })?;
    Ok(rows.iter().map(|r| format_ticket_report(app, r)).collect())
}
fn no_store(mut res: Response) -> Response {
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn h_db_check(app: AxState<Shared>, conn: ConnectInfo<SocketAddr>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let ip = req_ip(&app, &headers, conn);
    no_store_check(app.0.clone(), &ip, &body).await
}
async fn no_store_check(app: Shared, ip: &str, body: &Value) -> Response {
    if !app.db_check_limiter.hit(ip) { return no_store(json_err(StatusCode::TOO_MANY_REQUESTS, "Too many attempts. Try again shortly.")); }
    let pw = body.get("password").and_then(|v| v.as_str());
    if !body.is_object() || pw.map(|p| p.len() > 200).unwrap_or(true) || !pw.map(|p| safe_equal(p, &app.cfg.admin_password)).unwrap_or(false) {
        return no_store(json_err(StatusCode::UNAUTHORIZED, "Invalid UKQMS admin password."));
    }
    let db = app.db.clone();
    match tokio::task::spawn_blocking(move || db.check_connection()).await {
        Ok(Ok(user)) => no_store((StatusCode::OK, Json(json!({"ok": true, "user": user}))).into_response()),
        Ok(Err(e)) => {
            eprintln!("[db-check] Oracle connection failed: {e}");
            if e.starts_with("Missing Oracle settings:") {
                no_store(json_err(StatusCode::SERVICE_UNAVAILABLE, &e))
            } else {
                no_store(json_err(StatusCode::SERVICE_UNAVAILABLE, "Oracle connection failed. Check server logs."))
            }
        }
        Err(e) => { eprintln!("[db-check] task failed: {e}"); no_store(json_err(StatusCode::SERVICE_UNAVAILABLE, "Oracle connection failed. Check server logs.")) }
    }
}
async fn h_report_login(app: AxState<Shared>, conn: ConnectInfo<SocketAddr>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let ip = req_ip(&app, &headers, conn);
    if !app.report_login_limiter.hit(&ip) { return no_store(json_err(StatusCode::TOO_MANY_REQUESTS, "Too many login attempts. Try again shortly.")); }
    if app.cfg.report_admin.is_empty() { return no_store(json_err(StatusCode::SERVICE_UNAVAILABLE, "REPORT_ADMIN is not configured on the server.")); }
    let pw = body.get("password").and_then(|v| v.as_str());
    if !body.is_object() || pw.map(|p| p.len() > 200).unwrap_or(true) || !pw.map(|p| safe_equal(p, &app.cfg.report_admin)).unwrap_or(false) {
        return no_store(json_err(StatusCode::UNAUTHORIZED, "Invalid report password."));
    }
    no_store((StatusCode::OK, Json(json!({"ok": true, "token": app.cfg.make_report_token()}))).into_response())
}
async fn h_report_tickets(app: AxState<Shared>, conn: ConnectInfo<SocketAddr>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let ip = req_ip(&app, &headers, conn);
    match load_report_tickets(&app, &ip, &body).await {
        Ok(tickets) => no_store((StatusCode::OK, Json(json!({"tickets": tickets}))).into_response()),
        Err(r) => no_store(r),
    }
}
async fn h_report_delete(app: AxState<Shared>, conn: ConnectInfo<SocketAddr>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let ip = req_ip(&app, &headers, conn);
    if let Err(r) = require_report_auth(&app, &ip, &body) { return no_store(r); }
    let ids_v = body.get("ids").cloned().unwrap_or(Value::Null);
    let valid = match &ids_v {
        Value::Array(a) => {
            !a.is_empty() && a.len() <= 50_000
                && a.iter().all(|i| i.as_str().map(is_id).unwrap_or(false))
                && { let set: HashSet<&str> = a.iter().filter_map(|i| i.as_str()).collect(); set.len() == a.len() }
        }
        _ => false,
    };
    if !valid { return no_store(json_err(StatusCode::BAD_REQUEST, "Choose valid report rows to delete.")); }
    let ids: Vec<String> = ids_v.as_array().unwrap().iter().filter_map(|i| i.as_str().map(|s| s.to_string())).collect();
    let db = app.db.clone();
    let res = tokio::task::spawn_blocking(move || db.hide_tickets(&ids)).await;
    match res {
        Ok(Ok(hidden)) => {
            if hidden > 0 { refresh_db_samples(app.0.clone(), true).await; }
            no_store((StatusCode::OK, Json(json!({"ok": true, "hidden": hidden}))).into_response())
        }
        Ok(Err(e)) => { eprintln!("[reports] ticket hide failed: {e}"); no_store(json_err(StatusCode::SERVICE_UNAVAILABLE, "Report update failed. Check server logs.")) }
        Err(e) => { eprintln!("[reports] task failed: {e}"); no_store(json_err(StatusCode::SERVICE_UNAVAILABLE, "Report update failed. Check server logs.")) }
    }
}
async fn h_report_csv(app: AxState<Shared>, conn: ConnectInfo<SocketAddr>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let ip = req_ip(&app, &headers, conn);
    let tickets = match load_report_tickets(&app, &ip, &body).await {
        Ok(t) => t,
        Err(r) => return no_store(r),
    };
    let cols: [(&str, &str); 9] = [("Date", "date"), ("Token", "ticket"), ("Counter", "counterNo"), ("Issued", "issuedAt"), ("Waiting time", "waitingTime"), ("Called", "calledAt"), ("Served", "serviceTime"), ("Completed", "completedAt"), ("Status", "status")];
    let cell = |v: &Value| -> String {
        let mut text = match v {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let trimmed = text.trim_start_matches(['\t', '\r', '\n', ' ']);
        if matches!(trimmed.chars().next(), Some('=' | '+' | '-' | '@')) { text = format!("'{text}"); }
        format!("\"{}\"", text.replace('"', "\"\""))
    };
    let mut csv = cols.iter().map(|(l, _)| cell(&json!(l))).collect::<Vec<_>>().join(",");
    for t in &tickets {
        csv.push_str("\r\n");
        csv.push_str(&cols.iter().map(|(_, k)| cell(t.get(*k).unwrap_or(&Value::Null))).collect::<Vec<_>>().join(","));
    }
    let stamp = app.cfg.shifted(now_ms()).format("%Y%m%d-%H%M%S%3f").to_string();
    let mut res = (StatusCode::OK, [(header::CONTENT_TYPE, "text/csv; charset=utf-8")], format!("\u{feff}{csv}")).into_response();
    res.headers_mut().insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&format!("attachment; filename=\"ukqms-report-{stamp}.csv\"")).unwrap());
    no_store(res)
}
async fn page(app: AxState<Shared>, name: &'static str) -> Response { send_page(&app, name) }
async fn h_static(app: AxState<Shared>, uri: Uri) -> Response {
    // uri.path() includes BASE when nested; strip it
    let mut p = uri.path().to_string();
    if !app.cfg.base.is_empty() {
        if let Some(rest) = p.strip_prefix(&app.cfg.base) { p = rest.to_string(); }
    }
    let rel = p.trim_start_matches('/');
    if rel.is_empty() || rel.contains("..") {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let path = app.cfg.pub_dir().join(rel);
    if !path.is_file() { return (StatusCode::NOT_FOUND, "Not found").into_response(); }
    let Ok(bytes) = std::fs::read(&path) else { return (StatusCode::INTERNAL_SERVER_ERROR, "Page unavailable").into_response() };
    let ctype = match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    };
    let mut res = Response::new(Body::from(bytes));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(match ctype {
        "text/javascript; charset=utf-8" => "text/javascript; charset=utf-8",
        "text/html; charset=utf-8" => "text/html; charset=utf-8",
        "text/css; charset=utf-8" => "text/css; charset=utf-8",
        "application/json" => "application/json",
        "image/svg+xml" => "image/svg+xml",
        "image/png" => "image/png",
        "image/x-icon" => "image/x-icon",
        _ => "application/octet-stream",
    }));
    if rel.ends_with("sw.js") || rel.ends_with("i18n.js") {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}
const SOCKET_IO_CLIENT: &str = include_str!("../assets/socket.io.js");

#[tokio::main]
async fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cfg = load_config();
    let state = load_state(&cfg);
    let history = load_history(&cfg);
    let push_subs: Vec<PushSub> = std::fs::read_to_string(cfg.push_path()).ok()
        .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    for v in &state.visitors {
        // persist on startup like JS (below, after App built)
        let _ = v;
    }
    let app: Shared = Arc::new(App {
        cfg: cfg.clone(),
        inner: Mutex::new(Inner {
            state: state.clone(), save_dirty: false,
            active_counters: HashMap::new(), last_force_closed: None,
        }),
        eta_cache: Mutex::new(HashMap::new()),
        history: Mutex::new(history),
        history_dirty: std::sync::atomic::AtomicBool::new(false),
        db_samples: Mutex::new(DbSamples { samples: Vec::new(), at: 0, loading: false, pending_force: false }),
        db: Arc::new(Db::new(&cfg)),
        pending_reports: Mutex::new(VecDeque::new()),
        flushing: std::sync::atomic::AtomicBool::new(false),
        push_subs: Mutex::new(push_subs),
        push_dirty: std::sync::atomic::AtomicBool::new(false),
        join_limiter: Limiter::new(10, 60_000),
        login_limiter: Limiter::new(10, 60_000),
        db_check_limiter: Limiter::new(5, 60_000),
        report_limiter: Limiter::new(20, 60_000),
        report_login_limiter: Limiter::new(5, 60_000),
        tts_limiter: Limiter::new(120, 60_000),
        io: OnceLock::new(),
        http_client: reqwest::Client::new(),
    });
    for v in state.visitors.iter() { app.persist(v); }

    let socket_path = format!("{}/socket.io", cfg.base);
    let (layer, io) = SocketIo::builder()
        .req_path(socket_path.clone())
        .max_payload(10 * 1024)
        .with_state(app.clone())
        .build_layer();
    let _ = app.io.set(io.clone());
    io.ns("/", on_connect);

    let b = cfg.base.clone();
    let mut inner_router: Router<Shared> = Router::new()
        .route(&format!("{b}/"), get(|s: AxState<Shared>| page(s, "index.html")))
        .route(&format!("{b}/admin"), get(|s: AxState<Shared>| page(s, "admin.html")))
        .route(&format!("{b}/db-check"), get(|s: AxState<Shared>| page(s, "db-check.html")))
        .route(&format!("{b}/api/db-check"), post(h_db_check).layer(DefaultBodyLimit::max(1024)))
        .route(&format!("{b}/reports"), get(|s: AxState<Shared>| page(s, "reports.html")))
        .route(&format!("{b}/api/reports/login"), post(h_report_login).layer(DefaultBodyLimit::max(1024)))
        .route(&format!("{b}/api/reports/tickets"), post(h_report_tickets).layer(DefaultBodyLimit::max(2048)))
        .route(&format!("{b}/api/reports/tickets/delete"), post(h_report_delete).layer(DefaultBodyLimit::max(1024 * 1024)))
        .route(&format!("{b}/api/reports/tickets.csv"), post(h_report_csv).layer(DefaultBodyLimit::max(2048)))
        .route(&format!("{b}/staff"), get(|s: AxState<Shared>| page(s, "staff.html")))
        .route(&format!("{b}/display"), get(|s: AxState<Shared>| page(s, "display.html")))
        .route(&format!("{b}/api/display-state"), get(h_display_state))
        .route(&format!("{b}/api/display-tts"), post(h_display_tts).layer(DefaultBodyLimit::max(1024)))
        .route(&format!("{b}/display/vfs"), get(h_vfs_proxy).post(h_vfs_proxy))
        .route(&format!("{b}/display/vfs/{{*path}}"), get(h_vfs_proxy).post(h_vfs_proxy))
        .route(&format!("{b}/q/{{token}}"), get(|s: AxState<Shared>, AxPath(tok): AxPath<String>| async move {
            if !is_token(&tok) { return (StatusCode::NOT_FOUND, "Not found").into_response(); }
            page(s, "index.html").await
        }))
        .fallback(h_static);
    if !b.is_empty() {
        inner_router = inner_router.route(&b, get(|s: AxState<Shared>| page(s, "index.html")));
    }
    let inner_router: Router<()> = inner_router.with_state(app.clone());
    let cors_layer = {
        let origins: Vec<HeaderValue> = cfg.cors_origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()).collect();
        CorsLayer::new().allow_origin(origins).allow_methods([Method::GET, Method::POST])
    };
    let sio_js_path = format!("{b}/socket.io/socket.io.js");
    let app_router: Router<()> = inner_router.layer(layer).layer(cors_layer)
        .layer(middleware::from_fn_with_state(sio_js_path, |AxState(path): AxState<String>, req: Request, next: Next| async move {
            if req.method() == Method::GET && req.uri().path() == path {
                let mut res = (StatusCode::OK, [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], SOCKET_IO_CLIENT).into_response();
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                return res;
            }
            next.run(req).await
        }))
        .layer(middleware::from_fn(security_headers));


    // ticker
    {
        let app = app.clone();
        tokio::spawn(async move {
            let mut tick: i64 = 0;
            let mut last_online_sig = String::new();
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                tick += 1;
                if ensure_today(&app).await { continue; }
                // debounced saves (~1s ticker vs JS 300ms/2s timers)
                let sd = app.inner.lock().unwrap().save_dirty;
                if sd { app.save_state_now(); app.inner.lock().unwrap().save_dirty = false; }
                if app.history_dirty.swap(false, std::sync::atomic::Ordering::SeqCst) { app.save_history_now(); }
                if app.push_dirty.swap(false, std::sync::atomic::Ordering::SeqCst) { app.save_push_now(); }
                if tick % 60 == 0 {
                    let app2 = app.clone();
                    tokio::spawn(async move { refresh_db_samples(app2, false).await });
                }
                if tick % 30 == 0 {
                    let app2 = app.clone();
                    tokio::spawn(async move { flush_reports(app2).await });
                }
                if tick % 10 == 0 {
                    app.join_limiter.prune();
                    app.login_limiter.prune();
                    app.db_check_limiter.prune();
                    app.report_limiter.prune();
                    app.report_login_limiter.prune();
                    app.tts_limiter.prune();
                    let now = now_ms();
                    let sig = {
                        let inner = app.inner.lock().unwrap();
                        inner.state.visitors.iter().filter(|v| v.status != "DONE" && v.status != "CANCELLED")
                            .map(|v| if v.online(now) { '1' } else { '0' }).collect::<String>()
                    };
                    if sig != last_online_sig { last_online_sig = sig; broadcast(&app, true).await; }
                }
                if tick % 3600 == 0 { app.prune_history(); }
            }
        });
    }

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", cfg.port)).await.expect("bind");
    println!("[ukqms] listening on :{} (base: {}, countries: {})", cfg.port, if cfg.base.is_empty() { "/" } else { &cfg.base }, cfg.countries.join(","));
    let app2 = app.clone();
    tokio::spawn(async move { refresh_db_samples(app2, true).await });
    let svc = app_router.into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, svc).await.expect("serve");
    let _ = app2;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validators() {
        assert!(is_token("v_abc123def456"));
        assert!(!is_token("v_short"));
        assert!(!is_token("abc123def4567"));
        assert!(is_id("0123456789ab"));
        assert!(!is_id("0123456789AB"));
        assert!(is_entry("20260101-deadbeef"));
        assert!(!is_entry("20260101-DEADBEEF"));
        assert!(safe_equal("counter", "counter"));
        assert!(!safe_equal("counter", "counteR"));
    }
    #[test]
    fn checklist_truthiness() {
        let v = Visitor {
            id: "0123456789ab".into(), session_token: "v_abc123def456".into(), country: "GBR".into(),
            number: 1, status: "WAITING".into(), joined_at: 0, issued_at: 0, ahead_at_join: 0,
            called_at: None, held_at: None, returned_at: None, first_called_at: None,
            completed_at: None, stepped_at: None, assigned_counter: None, last_ping: 0,
            checklist: json!({"reservation_check": {"checked": true, "text": "x"}, "checklist": true, "additional_docs": false}),
            reservation_checked: json!(false), extra_service: String::new(),
        };
        let c = checklist_of(&v);
        assert_eq!(c["reservation_check"], json!({"checked": true, "text": "x"}));
        assert_eq!(c["checklist"], json!(true));
        assert_eq!(c["additional_docs"], json!(false));
        assert_eq!(c["extra_service"], json!(false));
    }
}
