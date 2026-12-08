CREATE TABLE IF NOT EXISTS containers (
  instance_id TEXT NOT NULL,
  id TEXT NOT NULL,
  host TEXT NOT NULL,
  name TEXT NOT NULL,
  image TEXT,
  image_id TEXT,
  state TEXT,
  health TEXT,
  config_hash TEXT,
  config_json TEXT,
  first_seen INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  PRIMARY KEY (instance_id, id)
);
CREATE INDEX IF NOT EXISTS containers_name ON containers(name);

CREATE TABLE IF NOT EXISTS hosts (
  instance_id TEXT NOT NULL,
  id TEXT NOT NULL,
  name TEXT,
  json TEXT,
  last_seen INTEGER NOT NULL,
  PRIMARY KEY (instance_id, id)
);

CREATE TABLE IF NOT EXISTS events (
  rowid INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  instance_id TEXT NOT NULL,
  host TEXT,
  container_id TEXT,
  container_name TEXT,
  name TEXT NOT NULL,
  level TEXT NOT NULL,
  detail TEXT
);
CREATE INDEX IF NOT EXISTS events_ts ON events(ts);
CREATE INDEX IF NOT EXISTS events_name ON events(container_name, ts);

CREATE TABLE IF NOT EXISTS metrics (
  ts INTEGER NOT NULL,
  instance_id TEXT NOT NULL,
  container_id TEXT NOT NULL,
  container_name TEXT NOT NULL,
  host TEXT,
  cpu_avg REAL, cpu_max REAL,
  mem_avg REAL, mem_max REAL,
  mem_pct_avg REAL, mem_pct_max REAL,
  net_rx_bps REAL, net_tx_bps REAL,
  disk_r_bps REAL, disk_w_bps REAL,
  samples INTEGER NOT NULL,
  PRIMARY KEY (instance_id, container_id, ts)
);
CREATE INDEX IF NOT EXISTS metrics_ts ON metrics(ts);
CREATE INDEX IF NOT EXISTS metrics_name ON metrics(container_name, ts);

CREATE TABLE IF NOT EXISTS changes (
  rowid INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  instance_id TEXT NOT NULL,
  host TEXT,
  container_id TEXT,
  container_name TEXT NOT NULL,
  kind TEXT NOT NULL,
  origin TEXT,
  before TEXT,
  after TEXT,
  detail TEXT
);
CREATE INDEX IF NOT EXISTS changes_ts ON changes(ts);
CREATE INDEX IF NOT EXISTS changes_name ON changes(container_name, ts);

CREATE TABLE IF NOT EXISTS alerts (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  last_ts INTEGER NOT NULL,
  instance_id TEXT NOT NULL,
  source TEXT NOT NULL,
  kind TEXT NOT NULL,
  level TEXT NOT NULL,
  container_name TEXT,
  host TEXT,
  fingerprint TEXT NOT NULL,
  title TEXT,
  summary TEXT,
  status TEXT NOT NULL,
  suppressed_reason TEXT,
  parent_id INTEGER,
  absorbed INTEGER NOT NULL DEFAULT 0,
  event_count INTEGER NOT NULL DEFAULT 1,
  sample TEXT
);
CREATE INDEX IF NOT EXISTS alerts_ts ON alerts(ts);
CREATE INDEX IF NOT EXISTS alerts_fp ON alerts(fingerprint, ts);

CREATE TABLE IF NOT EXISTS mute_rules (
  id INTEGER PRIMARY KEY,
  created INTEGER NOT NULL,
  alert_id INTEGER NOT NULL UNIQUE,
  container_name TEXT,
  kind TEXT NOT NULL,
  patterns TEXT NOT NULL,
  active INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS findings (
  id INTEGER PRIMARY KEY,
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  resolved_at INTEGER,
  instance_id TEXT NOT NULL,
  fingerprint TEXT NOT NULL UNIQUE,
  severity TEXT NOT NULL,
  status TEXT NOT NULL,
  containers TEXT NOT NULL,
  headline TEXT NOT NULL,
  why TEXT,
  fix TEXT,
  ignored INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL);

-- Latest sample per container. Pages read this instead of scanning 30 s history.
CREATE TABLE IF NOT EXISTS live_metrics (
  instance_id TEXT NOT NULL,
  container_id TEXT NOT NULL,
  container_name TEXT NOT NULL,
  host TEXT NOT NULL,
  ts INTEGER NOT NULL,
  cpu REAL NOT NULL,
  cpu_max REAL NOT NULL,
  mem REAL NOT NULL,
  mem_pct REAL NOT NULL,
  net_rx REAL NOT NULL,
  net_tx REAL NOT NULL,
  disk_r REAL NOT NULL,
  disk_w REAL NOT NULL,
  PRIMARY KEY (instance_id, container_id)
);

-- One row per container per hour, so a 24 h sparkline is thousands of rows, not hundreds of thousands.
CREATE TABLE IF NOT EXISTS metric_roll (
  ts INTEGER NOT NULL,
  instance_id TEXT NOT NULL,
  container_id TEXT NOT NULL,
  container_name TEXT NOT NULL,
  host TEXT NOT NULL,
  cpu_avg REAL, cpu_max REAL,
  mem_avg REAL, mem_max REAL,
  mem_pct_avg REAL,
  net_rx REAL, net_tx REAL,
  disk_r REAL, disk_w REAL,
  samples INTEGER NOT NULL,
  PRIMARY KEY (ts, instance_id, container_id)
);
CREATE INDEX IF NOT EXISTS metric_roll_ts ON metric_roll(ts);

CREATE TABLE IF NOT EXISTS api_tokens (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  prefix TEXT NOT NULL,
  hash TEXT NOT NULL UNIQUE,
  created INTEGER NOT NULL,
  last_used INTEGER,
  calls INTEGER NOT NULL DEFAULT 0,
  revoked INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS mcp_calls (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  token_name TEXT NOT NULL,
  tool TEXT NOT NULL,
  ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS mcp_calls_ts ON mcp_calls(ts);

-- One stored log line. The page reads this for the table and log_volume for the chart.
CREATE TABLE IF NOT EXISTS log_lines (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  instance_id TEXT NOT NULL,
  host TEXT NOT NULL,
  container_id TEXT NOT NULL,
  container_name TEXT NOT NULL,
  level TEXT NOT NULL,
  message TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS log_lines_ts ON log_lines(ts);
CREATE INDEX IF NOT EXISTS log_lines_name ON log_lines(container_name, ts);
CREATE UNIQUE INDEX IF NOT EXISTS log_lines_dedup ON log_lines(instance_id, container_id, ts, message);

-- 15-minute counts, so the volume chart does not scan every line.
CREATE TABLE IF NOT EXISTS log_volume (
  bucket INTEGER NOT NULL,
  container_name TEXT NOT NULL,
  level TEXT NOT NULL,
  n INTEGER NOT NULL,
  PRIMARY KEY (bucket, container_name, level)
);

CREATE TABLE IF NOT EXISTS log_cursor (
  instance_id TEXT NOT NULL,
  container_id TEXT NOT NULL,
  ts INTEGER NOT NULL,
  PRIMARY KEY (instance_id, container_id)
);

-- Colonnes ajoutées par migration dans l'appli TS (addColumn, store/db.ts) : à créer si absentes.
--   findings.reopened INTEGER NOT NULL DEFAULT 0
--   alerts.rating     INTEGER NOT NULL DEFAULT 0
--   findings.rating   INTEGER NOT NULL DEFAULT 0
