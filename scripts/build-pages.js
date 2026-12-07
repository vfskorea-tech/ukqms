#!/usr/bin/env node
'use strict';

// Builds the visitor frontend for static hosting (GitHub Pages).
// The server normally fills __BASE__/__API_BASE__/... placeholders while serving HTML;
// GitHub Pages serves files as-is, so the values are baked in here instead.

const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const PUB = path.join(ROOT, 'public');
const OUT = path.join(ROOT, 'dist');
const PAGE_BASE = (process.env.PAGES_BASE || '/ukqms/public').replace(/\/+$/, '');
const API_BASE = (process.env.PAGES_API_BASE || 'https://www.qrqms.co.uk/ukqms').replace(/\/+$/, '');
const COUNTRIES = process.env.PAGES_COUNTRIES || 'GBR';
const SUPPORT_PHONE = process.env.PAGES_SUPPORT_PHONE || '';
const SUPPORT_HOURS = process.env.PAGES_SUPPORT_HOURS || '';

function render(html) {
  return html
    .split('__API_BASE__').join(API_BASE)
    .split('__BASE__').join(PAGE_BASE)
    .split('__COUNTRIES__').join(COUNTRIES)
    .split('__SUPPORT_PHONE__').join(SUPPORT_PHONE)
    .split('__SUPPORT_HOURS__').join(SUPPORT_HOURS);
}

fs.rmSync(OUT, { recursive: true, force: true });
fs.mkdirSync(path.join(OUT, 'public'), { recursive: true });

fs.writeFileSync(path.join(OUT, 'public', 'index.html'), render(fs.readFileSync(path.join(PUB, 'index.html'), 'utf8')));
for (const file of ['i18n.js', 'sw.js']) {
  fs.copyFileSync(path.join(PUB, file), path.join(OUT, 'public', file));
}
// Directory form so the server route /admin keeps working on static hosting.
fs.mkdirSync(path.join(OUT, 'public', 'admin'), { recursive: true });
fs.writeFileSync(path.join(OUT, 'public', 'admin', 'index.html'), render(fs.readFileSync(path.join(PUB, 'admin.html'), 'utf8')));

// Landing redirect so the bare project URL opens the app.
fs.writeFileSync(path.join(OUT, 'index.html'), [
  '<!doctype html><meta charset="utf-8"><title>UK QMS</title>',
  '<meta http-equiv="refresh" content="0; url=./public/">',
  '<p><a href="./public/">Open the queue page</a></p>',
  '',
].join('\n'));

// Deep links use /q/<token>; static hosting has no such route, so bounce them back to index.
fs.writeFileSync(path.join(OUT, '404.html'), [
  '<!doctype html><meta charset="utf-8"><title>Redirecting…</title>',
  '<script>',
  '(function () {',
  '  var m = location.pathname.match(/\\/q\\/(v_[a-z0-9]{10,40})\\/?$/);',
  "  var base = m ? location.pathname.replace(/\\/q\\/[^/]+\\/?$/, '') : location.pathname.replace(/[^/]*$/, '');",
  '  location.replace(base + (m ? "?t=" + m[1] : ""));',
  '})();',
  '</script>',
  '',
].join('\n'));

for (const page of ['index.html', 'admin/index.html']) {
  const html = fs.readFileSync(path.join(OUT, 'public', page), 'utf8');
  for (const marker of ['__BASE__', '__API_BASE__', '__COUNTRIES__', '__SUPPORT_PHONE__', '__SUPPORT_HOURS__']) {
    if (html.includes(marker)) throw new Error('unreplaced placeholder in ' + page + ': ' + marker);
  }
}
console.log('built ' + path.relative(ROOT, OUT) + ' (page ' + PAGE_BASE + ', api ' + API_BASE + ')');
