'use strict';
const fs = require('fs');
const path = require('path');
const http = require('http');
const crypto = require('crypto');
const os = require('os');
const express = require('express');
const { Server } = require('socket.io');
const webPush = require('web-push');
const { createTicketReportStore } = require('./ticket-report-store');

const ENV_PATH = path.join(__dirname, '.env');
function parseEnv(text) {
  const out = {};
  for (const raw of String(text || '').split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const i = line.indexOf('=');
    if (i < 1) continue;
    const k = line.slice(0, i).trim();
    let v = line.slice(i + 1).trim();
    if (v.length >= 2 && ((v[0] === '"' && v[v.length - 1] === '"') || (v[0] === "'" && v[v.length - 1] === "'"))) v = v.slice(1, -1);
    out[k] = v;
  }
  return out;
}
let envText = '';
try { envText = fs.readFileSync(ENV_PATH, 'utf8'); } catch (_) {}
const fileEnv = parseEnv(envText);
const env = (k, d) => process.env[k] !== undefined ? process.env[k] : fileEnv[k] !== undefined ? fileEnv[k] : d;

const PORT = parseInt(env('PORT', '3003'), 10) || 3003;
const ADMIN_PASSWORD = env('ADMIN_PASSWORD', 'counter');
const REPORT_ADMIN = env('REPORT_ADMIN', '');
const TRUST_PROXY = env('TRUST_PROXY', '0') === '1';
const TZ_OFFSET_MIN = parseInt(env('TZ_OFFSET_MIN', '540'), 10);
const STATE_PATH = path.join(__dirname, 'state.json');
const HISTORY_PATH = path.join(__dirname, 'history.json');
const HISTORY_DAYS = parseInt(env('HISTORY_DAYS', '365'), 10) || 365;
const DEFAULT_PP_SEC = parseInt(env('DEFAULT_SEC_PER_PERSON', '240'), 10) || 240;
const SUPPORT_PHONE = env('SUPPORT_PHONE', '');
const SUPPORT_HOURS = env('SUPPORT_HOURS', '');
const BASE = normalizeBase(env('BASE_PATH', '/ukqms'));
// Origin the browser bundle talks to. Empty means "same origin as the page"; set it when the
// frontend is hosted elsewhere (e.g. GitHub Pages) and must reach this server cross-origin.
const API_PUBLIC_BASE = env('PUBLIC_API_BASE', '') || BASE;
const CORS_ORIGINS = env('CORS_ORIGINS', 'https://vfskorea-tech.github.io,https://www.qrqms.co.uk,https://qrqms.co.uk,https://abccqms.duckdns.com')
  .split(',').map((s) => s.trim()).filter(Boolean);
const REPORT_ENVIRONMENT = BASE === '/uat' ? 'UAT' : 'PROD';
const ticketReportStore = createTicketReportStore({
  user: env('DB_USER', 'APPUSER'),
  password: env('DB_PASSWORD', ''),
  connectString: env('DB_CONNECT_STRING', ''),
  configDir: env('TNS_ADMIN', path.join(os.homedir(), 'wallet')).replace(/^~(?=\/|$)/, os.homedir()),
  walletPassword: env('DB_WALLET_PASSWORD', ''),
  environment: REPORT_ENVIRONMENT,
});

function normalizeBase(b) {
  let s = String(b == null ? '' : b).trim();
  if (!s || s === '/') return '';
  s = s.replace(/[^A-Za-z0-9_\-\/]/g, '');
  s = '/' + s.replace(/^\/+|\/+$/g, '');
  return s === '/' ? '' : s;
}

const COUNTRIES = Array.from(new Set(
  String(env('COUNTRIES', 'GBR')).split(',').map((s) => s.trim().toUpperCase()).filter((s) => /^[A-Z]{3}$/.test(s))
));
if (!COUNTRIES.length) COUNTRIES.push('GBR');

const REQUIRE_ENTRY = env('REQUIRE_ENTRY', '0') === '1';
const ADMIN_SESSION_MS = (parseFloat(env('ADMIN_SESSION_HOURS', '24')) || 24) * 3600 * 1000;

let ENTRY_SECRET = env('ENTRY_SECRET', '');
if (!ENTRY_SECRET) {
  ENTRY_SECRET = crypto.randomBytes(24).toString('hex');
  try {
    const prefix = envText && !envText.endsWith('\n') ? '\n' : '';
    fs.appendFileSync(ENV_PATH, `${prefix}ENTRY_SECRET=${ENTRY_SECRET}\n`, { mode: 0o600 });
  } catch (e) { console.warn('[env] could not persist ENTRY_SECRET:', e.message); }
}
if (ADMIN_PASSWORD === 'counter') console.warn('[security] ADMIN_PASSWORD is the default "counter"');
if (!REPORT_ADMIN) console.warn('[security] REPORT_ADMIN is not configured; report login is disabled');

const COUNTER_COUNT = 10;
const COUNTER_NAMES = { 1: 'ID DESK', 2: 'LOUNGE', 9: 'Counter 9', 10: 'Counter 10' };
const ONLINE_MS = 45 * 1000;
const STATUSES = new Set(['WAITING', 'CALLED', 'HELD', 'RETURNED', 'DONE', 'AWAY', 'CANCELLED', 'REJECT']);
const TOKEN_RE = /^v_[a-z0-9]{10,40}$/;
const ENTRY_RE = /^\d{8}-[0-9a-f]{8}$/;
const ID_RE = /^[0-9a-f]{12}$/;
const COUNTRY_RE = /^[A-Z]{3}$/;
const DAY_MS = 86400000;

const isObj = (v) => v !== null && typeof v === 'object' && !Array.isArray(v);
const escAttr = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

function safeEqual(a, b) {
  const ha = crypto.createHash('sha256').update(String(a)).digest();
  const hb = crypto.createHash('sha256').update(String(b)).digest();
  return crypto.timingSafeEqual(ha, hb);
}

function makeLimiter(max, windowMs) {
  const hits = new Map();
  return {
    hit(key) {
      const now = Date.now();
      let a = hits.get(key);
      if (!a) { a = []; hits.set(key, a); }
      while (a.length && now - a[0] > windowMs) a.shift();
      if (a.length >= max) return false;
      a.push(now);
      return true;
    },
    prune() {
      const now = Date.now();
      for (const [k, a] of hits) {
        while (a.length && now - a[0] > windowMs) a.shift();
        if (!a.length) hits.delete(k);
      }
    },
  };
}
const joinLimiter = makeLimiter(10, 60 * 1000);
const loginLimiter = makeLimiter(10, 60 * 1000);
const dbCheckLimiter = makeLimiter(5, 60 * 1000);
const reportLimiter = makeLimiter(20, 60 * 1000);
const reportLoginLimiter = makeLimiter(5, 60 * 1000);

function adminSig(exp) {
  return crypto.createHmac('sha256', ENTRY_SECRET + '|' + ADMIN_PASSWORD).update('admin|' + exp).digest('hex');
}
function makeAdminToken() {
  const exp = Date.now() + ADMIN_SESSION_MS;
  return exp + '.' + adminSig(exp);
}
function checkAdminToken(t) {
  if (typeof t !== 'string' || t.length > 120) return false;
  const i = t.indexOf('.');
  if (i < 1) return false;
  const exp = Number(t.slice(0, i));
  if (!Number.isFinite(exp) || exp < Date.now()) return false;
  return safeEqual(t.slice(i + 1), adminSig(exp));
}
function reportSig(exp) {
  return crypto.createHmac('sha256', ENTRY_SECRET + '|' + REPORT_ADMIN).update('report|' + exp).digest('hex');
}
function makeReportToken() {
  const exp = Date.now() + ADMIN_SESSION_MS;
  return exp + '.' + reportSig(exp);
}
function checkReportToken(t) {
  if (!REPORT_ADMIN || typeof t !== 'string' || t.length > 120) return false;
  const i = t.indexOf('.');
  if (i < 1) return false;
  const exp = Number(t.slice(0, i));
  if (!Number.isFinite(exp) || exp < Date.now()) return false;
  return safeEqual(t.slice(i + 1), reportSig(exp));
}

function todayKey() {
  const d = new Date(Date.now() + TZ_OFFSET_MIN * 60000);
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getUTCFullYear()}${p(d.getUTCMonth() + 1)}${p(d.getUTCDate())}`;
}

function makeEntryToken(dateKey) {
  const h = crypto.createHash('sha256').update(dateKey + ENTRY_SECRET).digest('hex').slice(0, 8);
  return `${dateKey}-${h}`;
}

function freshState(dateKey) {
  const counters = {};
  for (let i = 1; i <= COUNTER_COUNT; i++) counters[String(i)] = null;
  const seqs = {};
  for (const c of COUNTRIES) seqs[c] = 0;
  return { dateKey, entryToken: makeEntryToken(dateKey), seqs, visitors: [], counters };
}

const labelOf = (v) => (v.country || '') + v.number;

function sanitizeVisitor(v) {
  if (!isObj(v)) return null;
  if (typeof v.id !== 'string' || !ID_RE.test(v.id)) return null;
  if (typeof v.sessionToken !== 'string' || !TOKEN_RE.test(v.sessionToken)) return null;
  if (!Number.isInteger(v.number) || v.number < 1) return null;
  if (!STATUSES.has(v.status)) return null;
  if (!Number.isFinite(v.joinedAt)) return null;
  const n = (x) => (Number.isFinite(x) ? x : null);
  return {
    id: v.id, sessionToken: v.sessionToken,
    country: typeof v.country === 'string' && COUNTRY_RE.test(v.country) ? v.country : '',
    number: v.number, status: v.status, joinedAt: v.joinedAt,
    issuedAt: n(v.issuedAt) || v.joinedAt,
    aheadAtJoin: Number.isInteger(v.aheadAtJoin) && v.aheadAtJoin >= 0 ? v.aheadAtJoin : 0,
    calledAt: n(v.calledAt), heldAt: n(v.heldAt), returnedAt: n(v.returnedAt),
    firstCalledAt: n(v.firstCalledAt) || n(v.calledAt),
    completedAt: n(v.completedAt), steppedAt: n(v.steppedAt),
    assignedCounter: Number.isInteger(v.assignedCounter) && v.assignedCounter >= 1 && v.assignedCounter <= COUNTER_COUNT ? v.assignedCounter : null,
    lastPing: 0,
    checklist: isObj(v.checklist) ? v.checklist : {},
    reservationChecked: v.status === 'WAITING' ? false : v.reservationChecked,
    extraService: typeof v.extraService === 'string' ? v.extraService : '',
  };
}

function loadState() {
  const today = todayKey();
  let raw;
  try { raw = fs.readFileSync(STATE_PATH, 'utf8'); } catch (e) {
    if (e.code !== 'ENOENT') console.error('[state] read failed:', e.message);
    return freshState(today);
  }
  try {
    const s = JSON.parse(raw);
    if (!isObj(s) || !Array.isArray(s.visitors)) throw new Error('bad shape');
    if (s.dateKey !== today) {
      console.log(`[state] stored day ${s.dateKey} != today ${today}; starting fresh`);
      return freshState(today);
    }
    const st = freshState(today);
    st.visitors = s.visitors.map(sanitizeVisitor).filter(Boolean);
    for (const c of COUNTRIES) {
      const stored = isObj(s.seqs) && Number.isInteger(s.seqs[c]) ? s.seqs[c] : 0;
      const maxNum = st.visitors.filter((v) => v.country === c).reduce((m, v) => Math.max(m, v.number), 0);
      st.seqs[c] = Math.max(stored, maxNum);
    }
    if (isObj(s.counters)) {
      for (let i = 1; i <= COUNTER_COUNT; i++) {
        const id = s.counters[String(i)];
        st.counters[String(i)] = typeof id === 'string' && ID_RE.test(id) ? id : null;
      }
    }
    return st;
  } catch (e) {
    const bak = `${STATE_PATH}.corrupt-${Date.now()}`;
    console.error(`[state] corrupt state.json (${e.message}); moved to ${path.basename(bak)}`);
    try { fs.renameSync(STATE_PATH, bak); } catch (_) {}
    return freshState(today);
  }
}

let state = loadState();
const byToken = new Map();
const byId = new Map();

function reindex() {
  byToken.clear(); byId.clear();
  for (const v of state.visitors) {
    byToken.set(v.sessionToken, v);
    byId.set(v.id, v);
  }
}
reindex();

let lastForceClosed = null;
const activeCounters = new Map();

function writeStateNow() {
  const tmp = `${STATE_PATH}.tmp`;
  try {
    fs.writeFileSync(tmp, JSON.stringify(state), { mode: 0o600 });
    fs.renameSync(tmp, STATE_PATH);
  } catch (e) { console.error('[state] save failed:', e.message); }
}

let saveTimer = null;
function scheduleSave() {
  if (saveTimer) return;
  saveTimer = setTimeout(() => { saveTimer = null; writeStateNow(); }, 300);
}
function flushSave() {
  if (saveTimer) { clearTimeout(saveTimer); saveTimer = null; }
  writeStateNow();
}

let history = [];
let historyTimer = null;
const etaCache = new Map();

// ETA averages are read from Oracle (UKQMS_TICKET_REPORT) over the last ETA_DB_DAYS days.
// history.json is only a fallback for when the database is unreachable.
const ETA_DB_DAYS = Math.min(90, Math.max(1, parseInt(env('ETA_DB_DAYS', '7'), 10) || 7));
const ETA_DB_REFRESH_MIN = Math.max(1, parseInt(env('ETA_DB_REFRESH_MIN', '5'), 10) || 5);
let dbSamples = [];
let dbSamplesAt = 0;
let dbSamplesLoading = null;

function dateKeyDaysAgo(days) {
  const d = new Date(Date.now() + TZ_OFFSET_MIN * 60000 - (days - 1) * DAY_MS);
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getUTCFullYear()}${p(d.getUTCMonth() + 1)}${p(d.getUTCDate())}`;
}

function refreshDbSamples(force) {
  if (dbSamplesLoading) {
    // A report deletion can race with a refresh already in flight: queue one more read after it.
    return force ? dbSamplesLoading.then(() => refreshDbSamples(true)) : dbSamplesLoading;
  }
  if (!force && Date.now() - dbSamplesAt < ETA_DB_REFRESH_MIN * 60000) return Promise.resolve(null);
  dbSamplesLoading = (async () => {
    try {
      const rows = await ticketReportStore.recentWaitSamples(dateKeyDaysAgo(ETA_DB_DAYS));
      const next = [];
      for (const row of rows) {
        const issued = Number(row.ISSUED_AT_MS);
        const called = Number(row.FIRST_CALLED_AT_MS);
        const ahead = Number(row.AHEAD_COUNT);
        if (!Number.isFinite(issued) || !Number.isFinite(called) || called <= issued) continue;
        const perPerson = (called - issued) / 1000 / ((Number.isFinite(ahead) && ahead > 0 ? ahead : 0) + 1);
        next.push([issued, String(row.COUNTRY_CODE || ''), Math.min(3600, Math.max(10, Math.round(perPerson)))]);
      }
      dbSamples = next;
      dbSamplesAt = Date.now();
      etaCache.clear();
      console.log(`[eta] ${next.length} wait samples from last ${ETA_DB_DAYS}d in Oracle (hidden rows excluded)`);
    } catch (error) {
      console.error('[eta] Oracle average unavailable; using history.json:', error.message);
    } finally {
      dbSamplesLoading = null;
    }
  })();
  return dbSamplesLoading;
}

function loadHistory() {
  let raw;
  try { raw = fs.readFileSync(HISTORY_PATH, 'utf8'); } catch (e) {
    if (e.code !== 'ENOENT') console.error('[history] read failed:', e.message);
    return;
  }
  try {
    const j = JSON.parse(raw);
    const cutoff = Date.now() - HISTORY_DAYS * DAY_MS;
    const isNew = Array.isArray(j.samples) && j.samples.length > 0 && Array.isArray(j.samples[0]) && j.samples[0].length === 3;
    history = (Array.isArray(j.samples) ? j.samples : [])
      .filter((s) => Array.isArray(s) && Number.isFinite(s[0]) && (isNew ? (typeof s[1] === 'string' && Number.isFinite(s[2])) : Number.isFinite(s[1])) && s[0] > cutoff)
      .map((s) => isNew ? [s[0], s[1], s[2]] : [s[0], '', s[1]]);
    console.log(`[history] loaded ${history.length} samples (new: ${isNew})`);
  } catch (e) {
    const bak = `${HISTORY_PATH}.corrupt-${Date.now()}`;
    console.error(`[history] corrupt (${e.message}); moved to ${path.basename(bak)}`);
    try { fs.renameSync(HISTORY_PATH, bak); } catch (_) {}
  }
}
loadHistory();

function writeHistoryNow() {
  const tmp = `${HISTORY_PATH}.tmp`;
  try {
    fs.writeFileSync(tmp, JSON.stringify({ v: 1, samples: history }), { mode: 0o600 });
    fs.renameSync(tmp, HISTORY_PATH);
  } catch (e) { console.error('[history] save failed:', e.message); }
}
function scheduleHistorySave() {
  if (historyTimer) return;
  historyTimer = setTimeout(() => { historyTimer = null; writeHistoryNow(); }, 2000);
}
function flushHistory() {
  if (historyTimer) { clearTimeout(historyTimer); historyTimer = null; writeHistoryNow(); }
}
function pruneHistory() {
  const cutoff = Date.now() - HISTORY_DAYS * DAY_MS;
  const before = history.length;
  history = history.filter((s) => s[0] > cutoff);
  if (history.length !== before) {
    etaCache.clear();
    scheduleHistorySave();
  }
}

function recordSample(v, now) {
  const waitMs = now - v.joinedAt;
  if (waitMs < 3000) return;
  const pp = Math.min(3600, Math.max(10, Math.round(waitMs / 1000 / (v.aheadAtJoin + 1))));
  history.push([now, v.country, pp]);
  etaCache.delete(v.country);
  scheduleHistorySave();
}

function perPersonSec(now, country) {
  const cacheKey = country || '_global';
  if (etaCache.has(cacheKey)) {
    const c = etaCache.get(cacheKey);
    if (now - c.at < 60000) return c.pp;
  }
  const off = TZ_OFFSET_MIN * 60000;
  const dayOf = (ts) => Math.floor((ts + off) / DAY_MS);
  const hourOf = (ts) => Math.floor(((ts + off) % DAY_MS) / 3600000);
  const wdayOf = (ts) => (dayOf(ts) + 4) % 7;
  let pp = DEFAULT_PP_SEC;
  const source = dbSamples.length ? dbSamples : history;
  const samples = country ? source.filter((s) => s[1] === country) : source;
  const n = samples.length;
  if (n >= 3) {
    const days = new Set();
    for (const s of samples) days.add(dayOf(s[0]));
    const today = dayOf(now), h0 = hourOf(now), wd0 = wdayOf(now), afterOff0 = !days.has(today - 1);
    let sw = 0, sv = 0;
    for (const s of samples) {
      const ts = s[0], d = dayOf(ts);
      const dh = Math.abs(hourOf(ts) - h0), hd = Math.min(dh, 24 - dh);
      let w = hd === 0 ? 4 : hd === 1 ? 2 : hd === 2 ? 1 : 0.3;
      if (wdayOf(ts) === wd0) w *= 2;
      if ((!days.has(d - 1)) === afterOff0) w *= 1.5;
      if (d === today) w *= 2;
      if (now - ts > 180 * DAY_MS) w *= 0.7;
      sw += w; sv += w * s[2];
    }
    if (sw > 0) pp = sv / sw;
    if (n < 20) pp = (pp * n + DEFAULT_PP_SEC * (20 - n)) / 20;
  }
  etaCache.set(cacheKey, { at: now, pp });
  return pp;
}

const PUB = path.join(__dirname, 'public');
const app = express();
app.disable('x-powered-by');
if (TRUST_PROXY) app.set('trust proxy', 1);
app.use((req, res, next) => {
  res.setHeader('X-Content-Type-Options', 'nosniff');
  if (!req.path.startsWith((BASE || '') + '/display/vfs')) res.setHeader('X-Frame-Options', 'DENY');
  res.setHeader('Referrer-Policy', 'no-referrer');
  next();
});
function sendPage(name) {
  return (req, res) => {
    fs.readFile(path.join(PUB, name), 'utf8', (err, html) => {
      if (err) return res.status(500).type('text/plain').send('Page unavailable');
      res.setHeader('Cache-Control', 'no-store');
      res.type('html').send(html
        .split('__API_BASE__').join(API_PUBLIC_BASE)
        .split('__BASE__').join(BASE)
        .split('__TODAY__').join(todayKey().replace(/^(\d{4})(\d{2})(\d{2})$/, '$1-$2-$3'))
        .split('__COUNTRIES__').join(COUNTRIES.join(','))
        .split('__SUPPORT_PHONE__').join(escAttr(SUPPORT_PHONE))
        .split('__SUPPORT_HOURS__').join(escAttr(SUPPORT_HOURS)));
    });
  };
}
const router = express.Router();
router.get('/', sendPage('index.html'));
router.get('/admin', sendPage('admin.html'));
router.get('/db-check', sendPage('db-check.html'));
router.post('/api/db-check', express.json({ limit: '1kb' }), async (req, res) => {
  res.setHeader('Cache-Control', 'no-store');
  if (!dbCheckLimiter.hit(req.ip)) return res.status(429).json({ ok: false, message: 'Too many attempts. Try again shortly.' });
  if (!isObj(req.body) || typeof req.body.password !== 'string' || req.body.password.length > 200 ||
      !safeEqual(req.body.password, ADMIN_PASSWORD)) {
    return res.status(401).json({ ok: false, message: 'Invalid UKQMS admin password.' });
  }

  try {
    const user = await ticketReportStore.checkConnection();
    return res.json({ ok: true, user });
  } catch (error) {
    console.error('[db-check] Oracle connection failed:', error.message);
    if (error.message.startsWith('Missing Oracle settings:')) {
      return res.status(503).json({ ok: false, message: error.message });
    }
    return res.status(503).json({ ok: false, message: 'Oracle connection failed. Check server logs.' });
  }
});
router.get('/reports', sendPage('reports.html'));

function isReportDate(value) {
  if (typeof value !== 'string' || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const parsed = new Date(`${value}T00:00:00.000Z`);
  return !Number.isNaN(parsed.getTime()) && parsed.toISOString().slice(0, 10) === value;
}
function isReportRange(from, to) {
  if (!isReportDate(from) || !isReportDate(to) || from > to) return false;
  return Date.parse(`${to}T00:00:00.000Z`) - Date.parse(`${from}T00:00:00.000Z`) <= 365 * DAY_MS;
}
function formatReportTime(value) {
  if (value == null) return '';
  const timestamp = Number(value);
  if (!Number.isFinite(timestamp)) return '';
  return new Date(timestamp + TZ_OFFSET_MIN * 60000).toISOString().slice(11, 16);
}
function formatDuration(start, end) {
  if (start == null || end == null) return '';
  const seconds = Math.max(0, Math.round((end - start) / 1000));
  return String(Math.floor(seconds / 60)).padStart(2, '0') + ':' + String(seconds % 60).padStart(2, '0');
}
function formatTicketReport(row) {
  const issuedAt = Number(row.ISSUED_AT_MS);
  const firstCalledAt = row.FIRST_CALLED_AT_MS == null ? null : Number(row.FIRST_CALLED_AT_MS);
  const completedAt = row.COMPLETED_AT_MS == null ? null : Number(row.COMPLETED_AT_MS);
  const country = String(row.COUNTRY_CODE).trim();
  const number = Number(row.TICKET_NUMBER);
  const date = String(row.TICKET_DATE);
  return {
    id: String(row.TICKET_ID),
    date: date.slice(0, 4) + '-' + date.slice(4, 6) + '-' + date.slice(6, 8),
    country,
    number,
    ticket: country + number,
    issuedAt: formatReportTime(issuedAt),
    calledAt: formatReportTime(firstCalledAt),
    waitingTime: formatDuration(issuedAt, firstCalledAt),
    counterNo: row.COUNTER_NO == null ? '' : Number(row.COUNTER_NO),
    completedAt: formatReportTime(completedAt),
    serviceTime: formatDuration(firstCalledAt, completedAt),
    status: String(row.STATUS) === 'REJECT' ? 'Reject' : String(row.STATUS),
  };
}
function requireReportAuth(req, res) {
  res.setHeader('Cache-Control', 'no-store');
  if (!reportLimiter.hit(req.ip)) {
    res.status(429).json({ ok: false, message: 'Too many attempts. Try again shortly.' });
    return false;
  }
  if (!REPORT_ADMIN) {
    res.status(503).json({ ok: false, message: 'REPORT_ADMIN is not configured on the server.' });
    return false;
  }
  if (!isObj(req.body) || !checkReportToken(req.body.token)) {
    res.status(401).json({ ok: false, message: 'Report login required.' });
    return false;
  }
  return true;
}
async function loadReportTickets(req, res) {
  if (!requireReportAuth(req, res)) return null;
  const { from, to } = req.body;
  if (!isReportRange(from, to)) {
    res.status(400).json({ ok: false, message: 'Choose a valid date range of up to 366 days.' });
    return null;
  }

  try {
    const rows = await ticketReportStore.listTickets(from.replace(/-/g, ''), to.replace(/-/g, ''));
    return rows.map(formatTicketReport);
  } catch (error) {
    console.error('[reports] ticket query failed:', error.message);
    res.status(503).json({ ok: false, message: 'Report query failed. Check server logs.' });
    return null;
  }
}
router.post('/api/reports/login', express.json({ limit: '1kb' }), (req, res) => {
  res.setHeader('Cache-Control', 'no-store');
  if (!reportLoginLimiter.hit(req.ip)) {
    return res.status(429).json({ ok: false, message: 'Too many login attempts. Try again shortly.' });
  }
  if (!REPORT_ADMIN) {
    return res.status(503).json({ ok: false, message: 'REPORT_ADMIN is not configured on the server.' });
  }
  if (!isObj(req.body) || typeof req.body.password !== 'string' || req.body.password.length > 200 ||
      !safeEqual(req.body.password, REPORT_ADMIN)) {
    return res.status(401).json({ ok: false, message: 'Invalid report password.' });
  }
  return res.json({ ok: true, token: makeReportToken() });
});
router.post('/api/reports/tickets', express.json({ limit: '2kb' }), async (req, res) => {
  const tickets = await loadReportTickets(req, res);
  if (!tickets) return;
  return res.json({ tickets });
});
router.post('/api/reports/tickets/delete', express.json({ limit: '1mb' }), async (req, res) => {
  if (!requireReportAuth(req, res)) return;
  const ids = req.body.ids;
  if (!Array.isArray(ids) || ids.length < 1 || ids.length > 50000 ||
      !ids.every((id) => typeof id === 'string' && ID_RE.test(id)) || new Set(ids).size !== ids.length) {
    return res.status(400).json({ ok: false, message: 'Choose valid report rows to delete.' });
  }
  try {
    const hidden = await ticketReportStore.hideTickets(ids);
    if (hidden > 0) await refreshDbSamples(true);
    return res.json({ ok: true, hidden });
  } catch (error) {
    console.error('[reports] ticket hide failed:', error.message);
    return res.status(503).json({ ok: false, message: 'Report update failed. Check server logs.' });
  }
});
router.post('/api/reports/tickets.csv', express.json({ limit: '2kb' }), async (req, res) => {
  const tickets = await loadReportTickets(req, res);
  if (!tickets) return;
  const columns = [
    ['Date', 'date'], ['Token', 'ticket'], ['Counter', 'counterNo'], ['Issued', 'issuedAt'],
    ['Waiting time', 'waitingTime'], ['Called', 'calledAt'], ['Served', 'serviceTime'],
    ['Completed', 'completedAt'], ['Status', 'status'],
  ];
  const csvCell = (value) => {
    let text = value == null ? '' : String(value);
    if (/^[\t\r\n ]*[=+\-@]/.test(text)) text = `'${text}`;
    return `"${text.replace(/"/g, '""')}"`;
  };
  const csv = [
    columns.map(([label]) => csvCell(label)).join(','),
    ...tickets.map((ticket) => columns.map(([, key]) => csvCell(ticket[key])).join(',')),
  ].join('\r\n');
  res.setHeader('Content-Type', 'text/csv; charset=utf-8');
  const reportNow = new Date(Date.now() + TZ_OFFSET_MIN * 60000);
  const pad = (value, size) => String(value).padStart(size || 2, '0');
  const reportStamp = String(reportNow.getUTCFullYear()) + pad(reportNow.getUTCMonth() + 1) + pad(reportNow.getUTCDate()) + '-' +
    pad(reportNow.getUTCHours()) + pad(reportNow.getUTCMinutes()) + pad(reportNow.getUTCSeconds()) + pad(reportNow.getUTCMilliseconds(), 3);
  res.setHeader('Content-Disposition', 'attachment; filename="ukqms-report-' + reportStamp + '.csv"');
  res.setHeader('Cache-Control', 'no-store');
  return res.send(`\uFEFF${csv}`);
});
router.get('/staff', sendPage('staff.html'));
router.get('/display', sendPage('display.html'));
router.get('/api/display-state', (req, res) => {
  res.setHeader('Cache-Control', 'no-store');
  res.json(displayPayload());
});
router.post('/api/display-tts', (req, res) => {
  // Edge TTS is served by the Rust backend. The display page falls back to the browser voice.
  res.status(503).json({ ok: false, message: 'tts_unavailable' });
});
const VFS_ORIGIN = 'https://iqms.vfsglobal.com';
function readSmallBody(req) {
  return new Promise((resolve, reject) => {
    let data = '';
    req.on('data', (chunk) => { data += chunk; if (data.length > 10000) req.destroy(); });
    req.on('end', () => resolve(data));
    req.on('error', reject);
  });
}
async function vfsProxy(req, res) {
  const rel = req.url.slice('/display/vfs'.length);
  if (!rel.startsWith('/iTokenDisplay/')) return res.status(404).type('text/plain').send('Not found');
  const headers = {};
  if (req.headers['content-type']) headers['content-type'] = req.headers['content-type'];
  headers.accept = req.headers.accept || '*/*';
  headers['user-agent'] = 'ukqms-display-proxy';
  try {
    const body = req.method === 'POST' ? await readSmallBody(req) : undefined;
    const upstream = await fetch(VFS_ORIGIN + rel, {
      method: req.method === 'POST' ? 'POST' : 'GET', headers, body,
      signal: AbortSignal.timeout(15000),
    });
    const ct = upstream.headers.get('content-type') || '';
    const isText = /text\/(html|css|plain)|javascript|application\/json|xml/.test(ct);
    let payload = Buffer.from(await upstream.arrayBuffer());
    if (isText) {
      const prefix = (BASE || '') + '/display/vfs';
      payload = Buffer.from(payload.toString('utf8').split('/iTokenDisplay/').join(prefix + '/iTokenDisplay/'), 'utf8');
    }
    res.status(upstream.status);
    res.setHeader('Content-Type', ct || 'application/octet-stream');
    res.setHeader('Cache-Control', 'no-store');
    res.send(payload);
  } catch (e) {
    res.status(502).type('text/plain').send('VFS display unavailable');
  }
}
router.get('/display/vfs', vfsProxy);
router.get('/display/vfs/*', vfsProxy);
router.post('/display/vfs/*', vfsProxy);
router.get('/q/:token', (req, res) => {
  if (!TOKEN_RE.test(req.params.token)) return res.status(404).type('text/plain').send('Not found');
  return sendPage('index.html')(req, res);
});
router.use(express.static(PUB, {
  index: false, extensions: [], setHeaders: (res, p) => { if (/(sw\.js|i18n\.js)$/.test(p)) res.setHeader('Cache-Control', 'no-cache'); },
}));
if (BASE) {
  app.get(BASE, (req, res, next) => {
    if (req.path === BASE) {
      const qs = req.originalUrl.indexOf('?') >= 0 ? req.originalUrl.slice(req.originalUrl.indexOf('?')) : '';
      return res.redirect(302, BASE + '/' + qs);
    }
    return next();
  });
}
app.use(BASE || '/', router);

const server = http.createServer(app);
const io = new Server(server, {
  path: BASE + '/socket.io', maxHttpBufferSize: 10 * 1024,
  cors: { origin: CORS_ORIGINS, methods: ['GET', 'POST'] },
});

function clientIp(socket) {
  if (TRUST_PROXY) {
    const xf = socket.handshake.headers['x-forwarded-for'];
    if (typeof xf === 'string' && xf) return xf.split(',').pop().trim();
  }
  return socket.handshake.address || 'unknown';
}
const isOnline = (v, now) => now - v.lastPing < ONLINE_MS;
function endAtOf(v) {
  switch (v.status) {
    case 'DONE': case 'CANCELLED': return v.completedAt;
    case 'HELD': return v.heldAt;
    case 'CALLED': return v.calledAt;
    case 'AWAY': return v.steppedAt;
    default: return null;
  }
}
function buildCtx() {
  const rank = new Map();
  let idx = 0;
  for (const v of state.visitors) if (v.status === 'WAITING') rank.set(v.id, idx++);
  const now = Date.now();
  return { rank, waitingCount: idx, now, pp: perPersonSec(now, '') };
}
function waitingBefore(v) {
  let c = 0;
  for (const x of state.visitors) {
    if (x === v) break;
    if (x.status === 'WAITING') c++;
  }
  return c;
}

const CHECKLIST_KEYS = ['reservation_check', 'checklist', 'additional_docs', 'extra_service'];
function checklistOf(v) {
  const src = isObj(v.checklist) ? v.checklist : {};
  const out = {};
  for (const k of CHECKLIST_KEYS) {
    const cv = src[k];
    const isObjV = typeof cv === 'object' && cv !== null;
    out[k] = isObjV ? { checked: !!cv.checked, text: typeof cv.text === 'string' ? cv.text : '' } : !!cv;
  }
  return out;
}
function visitorPayload(token, ctx, silent) {
  const v = byToken.get(token);
  if (!v) return { expired: true, me: null, now: ctx.now, silent: !!silent };
  const ahead = v.status === 'WAITING' ? ctx.rank.get(v.id) : 0;
  let eta = null, progress = null;
  if (v.status === 'WAITING') {
    const pp = perPersonSec(ctx.now, v.country);
    let m = Math.max(1, Math.round(((ahead + 1) * pp) / 60));
    if (m >= 10) m = Math.round(m / 5) * 5;
    eta = m;
    const total = v.aheadAtJoin + 1;
    progress = Math.min(95, Math.max(5, Math.round((100 * (v.aheadAtJoin - ahead + 0.5)) / total)));
  } else if (v.status === 'CALLED' || v.status === 'DONE') {
    progress = 100;
  }
  return {
    me: {
      number: v.number, country: v.country, label: labelOf(v), status: v.status,
      joinedAt: v.joinedAt, endAt: endAtOf(v),
      assignedCounter: v.status === 'CALLED' ? v.assignedCounter : null,
      counterName: v.status === 'CALLED' ? COUNTER_NAMES[v.assignedCounter] : null,
      checklist: checklistOf(v),
    },
    ahead, eta, progress,
    now: ctx.now, silent: !!silent,
  };
}
function adminPayload(ctx, silent) {
  return {
    visitors: state.visitors.map((v) => ({
      id: v.id, number: v.number, country: v.country, label: labelOf(v), status: v.status,
      joinedAt: v.joinedAt, calledAt: v.calledAt, heldAt: v.heldAt, returnedAt: v.returnedAt,
      completedAt: v.completedAt, steppedAt: v.steppedAt,
      endAt: endAtOf(v), assignedCounter: v.assignedCounter, online: isOnline(v, ctx.now),
      counterName: v.assignedCounter ? COUNTER_NAMES[v.assignedCounter] : null,
      checklist: checklistOf(v),
    })),
    counters: state.counters, counterNames: COUNTER_NAMES, entry: state.entryToken, now: ctx.now, silent: !!silent,
  };
}
function displayPayload() {
  const now = Date.now();
  const waiting = state.visitors.filter((v) => v.status === 'WAITING').length;
  const tickets = state.visitors
    .filter((v) => v.status === 'CALLED' && v.assignedCounter != null)
    .sort((a, b) => (b.calledAt || 0) - (a.calledAt || 0))
    .slice(0, 12)
    .map((v) => ({
      id: v.id, label: labelOf(v), country: v.country, number: v.number,
      counter: v.assignedCounter, counterName: COUNTER_NAMES[v.assignedCounter] || ('Counter ' + v.assignedCounter),
      calledAt: v.calledAt, lang: normLang(v.lang),
    }));
  return { now, waiting, tickets };
}
function broadcast(silent = false) {
  const ctx = buildCtx();
  io.to('admins').emit('sync-state', adminPayload(ctx, silent));
  io.to('displays').emit('display-state', displayPayload());
  for (const s of io.sockets.sockets.values()) {
    const tk = s.data.token;
    if (!tk) continue;
    const payload = visitorPayload(tk, ctx, silent);
    s.emit('sync-state', payload);
    if (payload.expired) { s.leave('v:' + tk); s.data.token = null; }
  }
}
function sendVisitorState(socket) {
  socket.emit('sync-state', visitorPayload(socket.data.token, buildCtx(), true));
}
function ensureToday() {
  const tk = todayKey();
  if (state.dateKey === tk) return false;
  console.log(`[rollover] ${state.dateKey} -> ${tk}`);
  state = freshState(tk);
  reindex();
  flushSave();
  pruneHistory();
  broadcast(false);
  return true;
}
function newToken() {
  for (;;) {
    const t = 'v_' + BigInt('0x' + crypto.randomBytes(16).toString('hex')).toString(36);
    if (!byToken.has(t)) return t;
  }
}
function newId() {
  for (;;) {
    const id = crypto.randomBytes(6).toString('hex');
    if (!byId.has(id)) return id;
  }
}
function normLang(s) { return s === 'ko' || s === 'zh' || s === 'ru' ? s : 'en'; }
function createVisitor(country, lang) {
  state.seqs[country] = (state.seqs[country] || 0) + 1;
  const now = Date.now();
  const ahead = state.visitors.filter((x) => x.status === 'WAITING').length;
  const v = {
    id: newId(), sessionToken: newToken(), country, number: state.seqs[country], status: 'WAITING',
    joinedAt: now, issuedAt: now, aheadAtJoin: ahead, calledAt: null, firstCalledAt: null,
    heldAt: null, returnedAt: null, completedAt: null, steppedAt: null,
    assignedCounter: null, lastPing: now,
    checklist: { reservation_check: false, checklist: false, additional_docs: false, extra_service: false }, reservationChecked: false, extraService: '', lang: normLang(lang),
  };
  state.visitors.push(v);
  byToken.set(v.sessionToken, v);
  byId.set(v.id, v);
  scheduleSave();
  persistTicketReport(v);
  return v;
}
// shortcut: failed writes retry in memory and from today's state on restart; a durable outbox is needed for outages spanning a midnight restart.
const pendingTicketReports = new Map();
let reportRetryTimer = null;
let flushingTicketReports = false;
async function flushTicketReports() {
  if (flushingTicketReports) return;
  flushingTicketReports = true;
  try {
    while (pendingTicketReports.size) {
      const [id, ticket] = pendingTicketReports.entries().next().value;
      try {
        await ticketReportStore.saveTicket(ticket);
        if (pendingTicketReports.get(id) === ticket) pendingTicketReports.delete(id);
      } catch (error) {
        console.error(`[report] ticket ${id} save failed:`, error.message);
        break;
      }
    }
  } finally {
    flushingTicketReports = false;
    if (pendingTicketReports.size && !reportRetryTimer) {
      reportRetryTimer = setTimeout(() => {
        reportRetryTimer = null;
        flushTicketReports().catch((error) => console.error('[report] retry failed:', error.message));
      }, 30000);
      reportRetryTimer.unref();
    }
  }
}
function persistTicketReport(v) {
  const date = new Date(v.issuedAt + TZ_OFFSET_MIN * 60000).toISOString().slice(0, 10).replace(/-/g, '');
  pendingTicketReports.set(v.id, {
    id: v.id,
    environment: REPORT_ENVIRONMENT,
    dateKey: date,
    number: v.number,
    country: v.country,
    issuedAt: v.issuedAt,
    firstCalledAt: v.firstCalledAt,
    completedAt: v.completedAt,
    counterNo: v.assignedCounter,
    status: v.status,
  });
  flushTicketReports().catch((error) => console.error('[report] flush failed:', error.message));
}
for (const v of state.visitors) persistTicketReport(v);

function rejoinQueue(v) {
  const i = state.visitors.indexOf(v);
  if (i >= 0) state.visitors.splice(i, 1);
  state.visitors.push(v);
  v.status = 'WAITING';
  v.joinedAt = Date.now();
  v.steppedAt = null;
  v.aheadAtJoin = state.visitors.filter((x) => x !== v && x.status === 'WAITING').length;
}
function counterBusy(c) {
  const id = state.counters[String(c)];
  if (!id) return false;
  const v = byId.get(id);
  if (v && v.status === 'CALLED' && v.assignedCounter === c) return true;
  state.counters[String(c)] = null;
  return false;
}
function callVisitor(v, c) {
  const now = Date.now();
  if (v.status === 'WAITING') recordSample(v, now);
  v.status = 'CALLED';
  v.calledAt = now;
  if (!v.firstCalledAt) v.firstCalledAt = now;
  v.assignedCounter = c;
  state.counters[String(c)] = v.id;
  scheduleSave();
  persistTicketReport(v);
  io.to('v:' + v.sessionToken).emit('called', { id: v.id, counter: c });
  broadcast(false);
}
function on(socket, ev, fn) {
  socket.on(ev, (...args) => {
    try { ensureToday(); fn(args[0]); } catch (e) { console.error(`[${ev}]`, e); }
  });
}
io.on('connection', (socket) => {
  socket.on('display-subscribe', () => {
    socket.join('displays');
    socket.emit('display-state', displayPayload());
  });
  socket.data.ip = clientIp(socket);
  socket.data.token = null;
  socket.data.counter = null;
  socket.data.pushEndpoint = null;

  const vErr = (key) => socket.emit('visitor-error', { key });
  const aErr = (key) => socket.emit('server-error', { key });

  on(socket, 'visitor-join', (p) => {
    if (!isObj(p)) return vErr('invalid_request');
    const { entry, sessionToken, country } = p;
    if (sessionToken != null && (typeof sessionToken !== 'string' || !TOKEN_RE.test(sessionToken))) return vErr('invalid_request');
    if (country != null && (typeof country !== 'string' || !COUNTRIES.includes(country))) return vErr('invalid_request');
    let v = sessionToken ? byToken.get(sessionToken) || null : null;
    let created = false;
    if (!v) {
      // A stale token (e.g. from yesterday's queue) arrives without a country. With a single
      // configured country there is nothing to pick, so fall back to it instead of erroring.
      const joinCountry = country == null && COUNTRIES.length === 1 ? COUNTRIES[0] : country;
      if (joinCountry == null) return vErr('pick_country');
      if (REQUIRE_ENTRY) {
        const entryOk = typeof entry === 'string' && ENTRY_RE.test(entry) && safeEqual(entry, state.entryToken);
        if (!entryOk) return vErr(entry ? 'qr_expired' : 'scan_required');
      }
      if (!joinLimiter.hit(socket.data.ip)) return vErr('rate_limited');
      v = createVisitor(joinCountry, p.lang);
      created = true;
    }
    if (socket.data.token && socket.data.token !== v.sessionToken) socket.leave('v:' + socket.data.token);
    socket.data.token = v.sessionToken;
    socket.join('v:' + v.sessionToken);
    const wasOnline = isOnline(v, Date.now());
    v.lastPing = Date.now();
    socket.emit('visitor-joined', { sessionToken: v.sessionToken, number: v.number, label: labelOf(v), created, state: visitorPayload(v.sessionToken, buildCtx(), true) });
    if (created) {
      io.to('admins').emit('arrived', { id: v.id, label: labelOf(v) });
      broadcast(false);
    } else if (!wasOnline) {
      broadcast(true);
    }
  });

  const ownVisitor = (p) => {
    if (!isObj(p) || typeof p.sessionToken !== 'string' || !TOKEN_RE.test(p.sessionToken)) return null;
    if (socket.data.token !== p.sessionToken) return null;
    return byToken.get(p.sessionToken) || null;
  };
  on(socket, 'visitor-return', (p) => {
    const v = ownVisitor(p);
    if (!v) return vErr('invalid_request');
    if (v.status !== 'HELD') return sendVisitorState(socket);
    v.status = 'RETURNED';
    v.returnedAt = Date.now();
    scheduleSave();
    persistTicketReport(v);
    io.to('admins').emit('returned', { id: v.id, label: labelOf(v) });
    broadcast(false);
  });
  on(socket, 'visitor-step-away', (p) => {
    const v = ownVisitor(p);
    if (!v) return vErr('invalid_request');
    if (v.status !== 'WAITING') return sendVisitorState(socket);
    v.status = 'AWAY';
    v.steppedAt = Date.now();
    scheduleSave();
    persistTicketReport(v);
    broadcast(false);
  });
  on(socket, 'visitor-return-from-away', (p) => {
    const v = ownVisitor(p);
    if (!v) return vErr('invalid_request');
    if (v.status !== 'AWAY') return sendVisitorState(socket);
    rejoinQueue(v);
    scheduleSave();
    persistTicketReport(v);
    broadcast(false);
  });
  on(socket, 'visitor-cancel', (p) => {
    const v = ownVisitor(p);
    if (!v) return vErr('invalid_request');
    if (!['WAITING', 'AWAY', 'HELD', 'RETURNED'].includes(v.status)) return sendVisitorState(socket);
    v.status = 'CANCELLED';
    v.completedAt = Date.now();
    scheduleSave();
    persistTicketReport(v);
    io.to('admins').emit('cancelled', { id: v.id, label: labelOf(v) });
    broadcast(false);
  });
  on(socket, 'visitor-ping', (p) => {
    const v = ownVisitor(p);
    if (!v) return;
    const wasOnline = isOnline(v, Date.now());
    v.lastPing = Date.now();
    if (!wasOnline) broadcast(true);
  });
  on(socket, 'visitor-checklist', (p) => {
    const v = ownVisitor(p);
    if (!v) return vErr('invalid_request');
    const cl = isObj(p && p.checklist) ? p.checklist : {};
    const next = {};
    CHECKLIST_KEYS.forEach((k) => {
      const cv = cl[k];
      const isObj = typeof cv === 'object' && cv !== null;
      next[k] = isObj ? { checked: !!cv.checked, text: typeof cv.text === 'string' ? cv.text : '' } : !!cv;
    });
    v.checklist = next;
    scheduleSave();
    broadcast(true);
  });

  const validCounter = (x) => {
    const c = Number(x);
    return Number.isInteger(c) && c >= 1 && c <= COUNTER_COUNT ? c : null;
  };
  const adminOk = (counter) => {
    if (socket.data.counter && socket.data.counter !== counter) {
      const prev = socket.data.counter;
      if (activeCounters.get(prev) === socket.id) activeCounters.delete(prev);
    }
    socket.data.counter = counter;
    socket.join('admins');
    activeCounters.set(counter, socket.id);
    socket.emit('admin-login-result', { ok: true, counter, token: makeAdminToken() });
    socket.emit('sync-state', adminPayload(buildCtx(), true));
  };
  const kickExisting = (counter) => {
    const existingSocketId = activeCounters.get(counter);
    if (existingSocketId && existingSocketId !== socket.id) {
      const existing = io.sockets.sockets.get(existingSocketId);
      if (existing) {
        existing.emit('force-logout', { reason: 'duplicate_login' });
        existing.disconnect(true);
      }
    }
  };
  const loginCommon = (p) => {
    if (!loginLimiter.hit(socket.data.ip)) { socket.emit('admin-login-result', { ok: false, key: 'rate_limited' }); return null; }
    const counter = isObj(p) ? validCounter(p.counter) : null;
    const password = isObj(p) ? p.password : null;
    if (!counter || typeof password !== 'string' || password.length > 200) { socket.emit('admin-login-result', { ok: false, key: 'invalid_request' }); return null; }
    if (!safeEqual(password, ADMIN_PASSWORD)) { socket.emit('admin-login-result', { ok: false, key: 'login_failed' }); return null; }
    return counter;
  };
  on(socket, 'admin-login', (p) => {
    const counter = loginCommon(p);
    if (!counter) return;
    const existingSocketId = activeCounters.get(counter);
    if (existingSocketId && existingSocketId !== socket.id && io.sockets.sockets.get(existingSocketId)) {
      return socket.emit('admin-login-result', { ok: false, key: 'counter_busy' });
    }
    adminOk(counter);
  });
  on(socket, 'admin-force-login', (p) => {
    const counter = loginCommon(p);
    if (!counter) return;
    kickExisting(counter);
    adminOk(counter);
  });
  on(socket, 'admin-resume', (p) => {
    const counter = isObj(p) ? validCounter(p.counter) : null;
    if (!counter || !checkAdminToken(p.token)) {
      if (!loginLimiter.hit(socket.data.ip)) return socket.emit('admin-login-result', { ok: false, key: 'rate_limited' });
      return socket.emit('admin-login-result', { ok: false, key: 'admin_session_expired' });
    }
    kickExisting(counter);
    adminOk(counter);
  });
  const adminOnly = (fn) => (p) => {
    const c = socket.data.counter;
    if (!c) return aErr('err_not_logged_in');
    fn(c, p);
  };
  const staffIssueLimiter = makeLimiter(60, 60 * 1000);
  on(socket, 'staff-login', (p) => {
    const pw = isObj(p) ? p.password : null;
    if (!loginLimiter.hit(socket.data.ip)) return socket.emit('staff-login-result', { ok: false, key: 'rate_limited' });
    if (typeof pw !== 'string' || pw.length > 200 || !safeEqual(pw, ADMIN_PASSWORD)) return socket.emit('staff-login-result', { ok: false, key: 'login_failed' });
    socket.data.staff = true;
    socket.emit('staff-login-result', { ok: true });
  });
  on(socket, 'staff-issue', (p) => {
    if (!socket.data.staff) return aErr('err_not_logged_in');
    if (!staffIssueLimiter.hit(socket.data.ip)) return aErr('rate_limited');
    const country = isObj(p) && typeof p.country === 'string' && COUNTRIES.includes(p.country) ? p.country : COUNTRIES[0];
    const v = createVisitor(country, 'en');
    socket.emit('staff-issued', { number: v.number, label: labelOf(v), country: v.country });
    io.to('admins').emit('arrived', { id: v.id, label: labelOf(v) });
    broadcast(false);
  });
  const visitorById = (p) => {
    if (!isObj(p) || typeof p.id !== 'string' || !ID_RE.test(p.id)) return null;
    return byId.get(p.id) || null;
  };
  on(socket, 'admin-set-counter', (p) => {
    if (!socket.data.counter) return aErr('err_not_logged_in');
    const c = isObj(p) ? validCounter(p.counter) : null;
    if (!c) return aErr('invalid_request');
    const existingSocketId = activeCounters.get(c);
    if (existingSocketId && existingSocketId !== socket.id && io.sockets.sockets.get(existingSocketId)) return aErr('err_counter_busy_session');
    const prev = socket.data.counter;
    if (activeCounters.get(prev) === socket.id) activeCounters.delete(prev);
    socket.data.counter = c;
    activeCounters.set(c, socket.id);
    socket.emit('admin-counter', { counter: c });
  });
  on(socket, 'admin-next', adminOnly((c) => {
    if (counterBusy(c)) return aErr('err_counter_busy');
    const next = state.visitors.find((v) => v.status === 'WAITING');
    if (!next) return aErr('err_no_waiting');
    callVisitor(next, c);
  }));
  const callSpecific = adminOnly((c, p) => {
    const v = visitorById(p);
    if (!v) return aErr('err_not_found');
    if (v.status !== 'WAITING' && v.status !== 'HELD' && v.status !== 'RETURNED') return aErr('err_bad_state');
    if (counterBusy(c)) return aErr('err_counter_busy');
    callVisitor(v, c);
  });
  on(socket, 'admin-call', callSpecific);
  on(socket, 'admin-call-again', callSpecific);
  on(socket, 'admin-recall', adminOnly((c, p) => {
    const v = visitorById(p);
    if (!v) return aErr('err_not_found');
    if (v.status !== 'CALLED') return aErr('err_bad_state');
    if (v.assignedCounter !== c) return aErr('err_wrong_counter');
    v.calledAt = Date.now();
    scheduleSave();
    io.to('v:' + v.sessionToken).emit('called', { id: v.id, counter: c });
    broadcast(false);
  }));
  on(socket, 'admin-hold', adminOnly((c, p) => {
    const v = visitorById(p);
    if (!v) return aErr('err_not_found');
    if (v.status === 'CALLED') {
      if (v.assignedCounter !== c) return aErr('err_wrong_counter');
      if (state.counters[String(c)] === v.id) state.counters[String(c)] = null;
    } else if (v.status !== 'WAITING') {
      return aErr('err_bad_state');
    }
    v.status = 'HELD';
    v.heldAt = Date.now();
    scheduleSave();
    persistTicketReport(v);
    broadcast(false);
  }));
  on(socket, 'admin-done', adminOnly((c, p) => {
    const v = visitorById(p);
    if (!v) return aErr('err_not_found');
    if (v.status !== 'CALLED') return aErr('err_bad_state');
    if (v.assignedCounter !== c) return aErr('err_wrong_counter');
    v.status = 'DONE';
    v.completedAt = Date.now();
    if (state.counters[String(c)] === v.id) state.counters[String(c)] = null;
    scheduleSave();
    persistTicketReport(v);
    broadcast(false);
  }));
  on(socket, 'admin-reject', adminOnly((c, p) => {
    const v = visitorById(p);
    if (!v) return aErr('err_not_found');
    if (v.status !== 'CALLED') return aErr('err_bad_state');
    if (v.assignedCounter !== c) return aErr('err_wrong_counter');
    if (state.counters[String(c)] === v.id) state.counters[String(c)] = null;
    v.status = 'REJECT';
    v.completedAt = Date.now();
    scheduleSave();
    persistTicketReport(v);
    broadcast(false);
  }));
  on(socket, 'admin-force-close', adminOnly((c, p) => {
    const v = visitorById(p);
    if (!v) return aErr('err_not_found');
    if (v.status === 'CALLED') {
      if (v.assignedCounter !== c) return aErr('err_wrong_counter');
      v.status = 'DONE';
      v.completedAt = Date.now();
      if (state.counters[String(c)] === v.id) state.counters[String(c)] = null;
      lastForceClosed = { visitorId: v.id, sessionToken: v.sessionToken, counter: c, label: labelOf(v), timestamp: Date.now() };
      scheduleSave();
      persistTicketReport(v);
      broadcast(false);
      socket.emit('force-closed', { label: labelOf(v) });
      return;
    }
    if (['WAITING', 'RETURNED', 'HELD', 'AWAY'].includes(v.status) && !isOnline(v, Date.now())) {
      v.status = 'CANCELLED';
      v.completedAt = Date.now();
      scheduleSave();
      persistTicketReport(v);
      broadcast(false);
      return;
    }
    return aErr('err_bad_state');
  }));
  on(socket, 'admin-undo-close', adminOnly((c) => {
    if (!lastForceClosed) return aErr('err_not_found');
    if (Date.now() - lastForceClosed.timestamp > 30000) { lastForceClosed = null; return aErr('err_not_found'); }
    const v = byId.get(lastForceClosed.visitorId);
    const savedCounter = lastForceClosed.counter;
    const savedLabel = lastForceClosed.label;
    if (!v || v.status !== 'DONE') { lastForceClosed = null; return aErr('err_bad_state'); }
    if (counterBusy(savedCounter)) return aErr('err_counter_busy');
    v.status = 'CALLED';
    v.calledAt = Date.now();
    v.completedAt = null;
    v.assignedCounter = savedCounter;
    state.counters[String(savedCounter)] = v.id;
    lastForceClosed = null;
    scheduleSave();
    persistTicketReport(v);
    io.to('v:' + v.sessionToken).emit('called', { id: v.id, counter: savedCounter });
    broadcast(false);
    io.to('admins').emit('undo-success', { label: savedLabel });
  }));

  socket.on('disconnect', () => {
    if (socket.data.counter) {
      const counter = socket.data.counter;
      if (activeCounters.get(counter) === socket.id) activeCounters.delete(counter);
    }
  });
});

let tickN = 0;
let lastOnlineSig = '';
setInterval(() => {
  tickN += 1;
  try {
    if (ensureToday()) return;
    if (tickN % 10 === 0) {
      joinLimiter.prune();
      loginLimiter.prune();
      dbCheckLimiter.prune();
      reportLimiter.prune();
      reportLoginLimiter.prune();
      const now = Date.now();
      const sig = state.visitors.filter((v) => v.status !== 'DONE' && v.status !== 'CANCELLED').map((v) => (isOnline(v, now) ? '1' : '0')).join('');
      if (sig !== lastOnlineSig) { lastOnlineSig = sig; broadcast(true); }
    }
    if (tickN % 3600 === 0) pruneHistory();
  } catch (e) { console.error('[tick]', e); }
}, 1000);

for (const sig of ['SIGINT', 'SIGTERM']) {
  process.on(sig, async () => {
    flushSave();
    flushHistory();
    if (reportRetryTimer) clearTimeout(reportRetryTimer);
    try { await ticketReportStore.close(); } catch (error) {
      console.error('[report] Oracle shutdown failed:', error.message);
    }
    process.exit(0);
  });
}

const VAPID_PUBLIC_KEY = (process.env.VAPID_PUBLIC_KEY || '').trim();
const VAPID_PRIVATE_KEY = (process.env.VAPID_PRIVATE_KEY || '').trim();
const VAPID_SUBJECT = (process.env.VAPID_SUBJECT || 'mailto:ukqms@example.com').trim();
const pushSubscriptions = [];
let pushEnabled = false;
if (VAPID_PUBLIC_KEY && VAPID_PRIVATE_KEY) {
  try {
    webPush.setVapidDetails(VAPID_SUBJECT, VAPID_PUBLIC_KEY, VAPID_PRIVATE_KEY);
    pushEnabled = true;
  } catch (e) { console.error('[push] VAPID key invalid:', e.message); }
} else {
  console.warn('[push] VAPID keys missing in .env — background push disabled.');
}
const PUSH_FILE = path.join(__dirname, 'push-subs.json');
function schedulePushSave() {
  setTimeout(() => {
    fs.writeFileSync(PUSH_FILE, JSON.stringify(pushSubscriptions));
  }, 1000);
}
function savePushNow() { try { fs.writeFileSync(PUSH_FILE, JSON.stringify(pushSubscriptions)); } catch (_) {} }
function stopPushRepeat(id) { const t = pushRepeatTimers.get(id); if (t) { clearInterval(t); pushRepeatTimers.delete(id); } }
const pushRepeatTimers = new Map();
function startPushRepeat(item) {
  if (!pushEnabled) return;
  stopPushRepeat(item.id);
  const timer = setInterval(() => {
    const cur = state.visitors.find((v) => v.id === item.id);
    if (!cur || cur.status !== 'CALLED' || cur.acknowledged || cur.calledAt !== item.calledAt) { stopPushRepeat(item.id); return; }
    sendPush(['security'], JSON.stringify({
      title: 'Please go to the counter',
      body: `Ticket ${cur.label} — please proceed now.`,
      url: BASE + '/', tag: 'ukq-call-' + cur.id,
    }));
  }, PUSH_REPEAT_MS);
  pushRepeatTimers.set(item.id, timer);
}
const PUSH_REPEAT_MS = 40 * 1000;
async function sendPush(roles, payload, excludeEndpoint = null) {
  if (!pushEnabled) return;
  const targets = pushSubscriptions.filter((sub) => sub && roles.includes(sub.role) && sub.endpoint !== excludeEndpoint);
  await Promise.all(targets.map(async (sub) => {
    try { await webPush.sendNotification(sub, payload, { urgency: 'high', TTL: 120 }); } catch (err) { /* ignore */ }
  }));
}

io.on('connection', (socket) => {
  socket.on('subscribe-push', (data) => {
    if (!data || typeof data.endpoint !== 'string' || !data.keys || !Array.isArray(data.keys)) return;
    const role = typeof data.role === 'string' ? data.role : 'security';
    if (socket.data.counter && socket.data.counter !== 6) { /* allow via token later */ }
    socket.data.pushEndpoint = data.endpoint;
    socket.data.pushRole = role;
    socket.data.pushKeys = data.keys;
  });
});

server.listen(PORT, () => {
  console.log(`[ukqms] listening on :${PORT} (base: ${BASE || '/'}, countries: ${COUNTRIES.join(',')})`);
  refreshDbSamples(true).catch(() => {});
});

const etaRefreshTimer = setInterval(() => { refreshDbSamples(false).catch(() => {}); }, 60000);
etaRefreshTimer.unref();
