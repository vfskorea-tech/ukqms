# Project structure

This is a standalone CommonJS queue-management app. `server.js` runs the Express API and Socket.IO server, owns visitor/counter state, and persists current state and history to JSON files. `public/` contains the visitor, staff, and admin pages plus shared localization and service-worker assets.

# Commands

```sh
npm ci
npm start
npm run build:pages   # static visitor frontend for GitHub Pages, writes dist/
```

The server defaults to port `3002` and base path `/ukqms`. No lint or test scripts are configured, so no single-test command is available.

# Conventions

- `BASE_PATH` controls the mounted HTTP routes; keep it consistent with paths used by frontend requests and Socket.IO.
- `PUBLIC_API_BASE` (defaults to `BASE_PATH`) is what `__API_BASE__` renders as, so the visitor page can be hosted apart from this server; `CORS_ORIGINS` lists the external page origins allowed to open the Socket.IO connection.
- Environment values prefer `process.env` over the local `.env` file. Key settings include `PORT`, `BASE_PATH`, `COUNTRIES`, `TZ_OFFSET_MIN`, and authentication/session configuration.
- Treat JSON state/history files as runtime data. Startup sanitizes persisted visitor records and initializes a fresh daily state when the stored date differs.
- The server is authoritative for visitor status, counters, IDs, and session tokens. Preserve status validation and token-based authorization in socket handlers.
- State changes update version/event sequence and broadcast synchronization data to connected clients; keep these updates paired with mutations.
- This variant uses UK-specific countries/counter labels and a default `/ukqms` base path; keep region-specific behavior here rather than changing the Japan app.
- `.github/workflows/deploy.yml` deploys `main` to port `3003`; `deploy-uat.yml` is manually run for a selected branch and uses the shared port `9999` and `/uat` path.
- `.github/workflows/pages.yml` publishes the visitor frontend to GitHub Pages at `/ukqms/public/`; HTML placeholders are baked in by `scripts/build-pages.js` because Pages serves files unmodified.
