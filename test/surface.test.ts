import { createServer } from "node:net";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { insertLines, findingContext } from "../src/store/logindex.ts";
import { investigate, ensureFix } from "../src/llm/review.ts";
import { openDb } from "../src/store/db.ts";
import { DICT } from "../src/web/i18n.ts";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import { registerTools } from "../src/mcp/tools.ts";
import { Alerts } from "../src/alerts.ts";
import { findingDetail, spark, metricDetail, hostPage, loadLogos, logoFile, logoKey, overview, alertDetail, alertsPage, findings, hostRole, instancesPage, integrationsPage, layout, logsPage, metricsPage, parseAccess, parseLogsql, verLabel, type PageCtx } from "../src/web/ui.ts";
import type { Config } from "../src/config.ts";
import { kvSet } from "../src/store/db.ts";
import { createToken, findToken, revokeToken } from "../src/mcp/tokens.ts";
import { digestText } from "../src/notify/digest.ts";
import { isMuted, muteDeadline, nextMidnight, setMuteUntil } from "../src/notify/mute.ts";
import { sendMail } from "../src/notify/smtp.ts";

const now = Date.UTC(2026, 10, 17, 15, 0, 0);

function page(db = openDb(":memory:")): PageCtx {
  const config = {
    instances: [{ id: "main", name: "Prod", url: "http://dozzle.invalid", auth: { mode: "none" } }],
    dbPath: "",
    port: 1,
    basePath: "/reporting",
    publicUrl: "http://x",
    retentionDays: 30,
    bucketSeconds: 30,
    reviewHour: 21,
    timezone: "Europe/Brussels",
    allowActions: false,
    hubConfigured: true,
    notifyChannel: "general",
    notifyEmail: "ops@example.com",
    smtp: { host: "127.0.0.1", port: 2525, from: "noreply@example.com" },
    mcpAdvertiseUrl: "http://mcp.example/mcp",
  } as Config;
  return { db, config, lang: "en", now, query: new URLSearchParams() };
}

describe("labels", () => {
  it("does not stack a second v on a version that already has one", () => {
    expect(verLabel("v11.3.4")).toBe("v11.3.4");
    expect(verLabel("vv11.3.4")).toBe("v11.3.4");
    expect(verLabel("11.4.3")).toBe("v11.4.3");
    expect(hostRole("local")).toBe("server");
    expect(hostRole("agent")).toBe("agent");
  });

  it("keeps the same keys in both languages", () => {
    expect(Object.keys(DICT.fr).sort()).toEqual(Object.keys(DICT.en).sort());
  });

  it("puts the viewer and the cloud pages in the same menu", () => {
    const html = layout(page(), "", "Overview", "");
    expect(html).toContain('href="/">');
    expect(html).toContain("Containers</a>");
    expect(html).toContain('href="/reporting/findings"');
    expect(html).toContain('href="/reporting/logs"');
    expect(html).toContain('href="/notifications"');
    expect(html).toContain('href="/settings"');
    expect(html).toContain('href="/reporting/ask"');
  });
});

describe("instances and metrics", () => {
  it("counts live containers, marks the engine as server, and keeps the agent version", () => {
    const c = page();
    const host = c.db.prepare("INSERT INTO hosts(instance_id,id,name,json,last_seen) VALUES(?,?,?,?,?)");
    host.run("main", "local", "vm-docker", JSON.stringify({ type: "local", nCPU: 4, memTotal: 4e9 }), now);
    host.run("main", "agent", "vm-compute-01", JSON.stringify({ type: "agent", agentVersion: "v11.4.3", nCPU: 16, memTotal: 8e9 }), now);
    const box = c.db.prepare("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES(?,?,?,?,?,?,?)");
    box.run("main", "a", "agent", "web", "running", now, now);
    box.run("main", "ghost", "agent", "old", "running", now - 86_400_000, now - 86_400_000);
    box.run("main", "s", "local", "caddy", "running", now, now);
    const live = c.db.prepare("INSERT INTO live_metrics(instance_id,container_id,container_name,host,ts,cpu,cpu_max,mem,mem_pct,net_rx,net_tx,disk_r,disk_w) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)");
    live.run("main", "a", "web", "agent", now, 160, 200, 1e9, 10, 0, 0, 0, 0);
    live.run("main", "s", "caddy", "local", now, 40, 40, 1e8, 2, 0, 0, 0, 0);
    const html = instancesPage(c, new Map([["main", "v11.3.4"]]));
    expect(html).toContain("v11.4.3");
    expect(html).toContain("v11.3.4");
    expect(html).not.toContain("vv");
    expect(html).toContain(">server<");
    expect(html).toContain(">agent<");
    expect(html).toContain("1 containers");
    expect(html).toContain("Emailed to you when there is something to report");
    const metrics = metricsPage(c);
    // 160% on 16 cores + 40% on 4 cores = 10% + 10%. The header is that sum.
    // The card still shows the container's own 160% and its 200% peak.
    expect(metrics).toContain("CPU now</div><div class=\"v\">20%</div>");
    expect(metrics).toContain(">160%</b>");
    expect(metrics).toContain("peak 200%");
  });
});

describe("logs, findings, alerts", () => {
  it("shows the container filter, Tailing on one container, and the loaded lines", () => {
    const c = page();
    c.db.prepare("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES(?,?,?,?,?,?,?)").run("main", "n", "local", "nginx", "running", now, now);
    const bare = logsPage(c);
    expect(bare).toContain("All containers");
    expect(bare).not.toContain(">Live<");
    expect(bare).not.toContain(">Tailing<");
    expect(bare).toContain("nginx");
    expect(bare).not.toContain("events loaded");
    const one = {
      rows: [{ ts: now - 1000, level: "info", container: "nginx", message: "connection received" }],
      ms: 10,
      from: now - 86_400_000,
      to: now,
      total: 16468,
    };
    const selected = logsPage({ ...c, query: new URLSearchParams("container=nginx") }, one);
    expect(selected).toContain('class="pill tail"');
    expect(selected).toContain('href="/reporting/logs?container=nginx&live=0"');
    expect(selected).toContain(">Tailing<");
    expect(selected).toContain('class="tailmark"');
    const paused = logsPage({ ...c, query: new URLSearchParams("container=nginx&live=0") }, one);
    expect(paused).not.toContain('class="pill tail"');
    expect(paused).not.toContain('class="tailmark"');
    expect(paused).toContain(">Tailing<");
    expect(paused).toContain('name="live" value="0"');
    const zoomed = logsPage({ ...c, query: new URLSearchParams("container=nginx&from=1&to=2") });
    expect(zoomed).not.toContain('class="pill tail"');
    expect(zoomed).toContain('href="/reporting/logs?container=nginx"');
    const html = logsPage(c, {
      rows: [{ ts: now - 60_000, level: "info", container: "authentik-server", message: '127.0.0.1 - - "GET / HTTP/1.1" 302' }],
      ms: 12,
      from: now - 15 * 60_000,
      to: now,
    });
    expect(html).toContain('class="vol"');
    expect(html).toContain("1 events loaded");
    expect(html).toContain("in 12ms");
    expect(html).toContain("drag to zoom");
    expect(html).toContain("15:59:00.000");
    expect(html).toContain(">now<");
    expect(html).toContain("authentik-server");
    expect(html).toContain(">GET<");
    expect(html).toContain(">302<");
    expect(html).toContain("<td>/</td>");
    const indexed = logsPage(c, {
      rows: [{ ts: now - 60_000, level: "info", container: "tailscale-dns", message: "[INFO] A IN www.google.com" }],
      ms: 9,
      from: now - 12 * 86_400_000,
      to: now,
      total: 2_090_370,
    });
    expect(indexed).toContain("2,090,370");
    expect(indexed).toContain("1 events loaded");
    expect(indexed).toContain("tailscale-dns");
    expect(indexed).not.toContain("does not keep an index");
    expect(parseAccess('127.0.0.1 - - "GET / HTTP/1.1" 302').status).toBe("302");
    expect(parseLogsql("LogsQL level:error AND container_name:nginx")).toEqual({ query: undefined, container: "nginx", levels: ["error"] });
  });

  it("filters findings by the selected window", () => {
    const c = page();
    const ins = c.db.prepare("INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline) VALUES(?,?,?,?,?,?,?,?,?)");
    ins.run(now - 3_600_000, now - 60_000, now - 60_000, "main", "fresh", "high", "open", "[]", "fresh finding");
    ins.run(now - 5 * 86_400_000, now - 2 * 86_400_000, now - 2 * 86_400_000, "main", "old", "low", "open", "[]", "old finding");
    const all = findings(c);
    expect(all).toContain("fresh finding");
    expect(all).toContain("old finding");
    expect(all).toContain(">15m<");
    expect(all).toContain(">12h<");
    const recent = findings({ ...c, query: new URLSearchParams("w=15m") });
    expect(recent).toContain("fresh finding");
    expect(recent).not.toContain("old finding");
  });

  it("links an alert to a detail page with the investigation card", () => {
    const c = page();
    c.db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name,sample,summary,event_count) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)").run(
      now, now, "main", "e2e", "log", "error", "fp1", "dzr-temoin signale une erreur fatale", "sent", "temoin", "temoin dozzle-reporting e2e 2026-11-16", "Le journal fatal contient le message.", 1,
    );
    const list = alertsPage(c, "alerts");
    expect(list).toContain('href="/reporting/alerts/1"');
    const detail = alertDetail(c, 1);
    expect(detail).toContain("Back to alerts");
    expect(detail).toContain("Root cause still unclear");
    expect(detail).toContain("Run full investigation");
    expect(detail).toContain("What was checked (1)");
    expect(detail).toContain("temoin dozzle-reporting e2e 2026-11-16");
    expect(detail).toContain('value="investigate"');
    kvSet(c.db, "alert:invest:1", JSON.stringify({ text: "The fatal line is the test probe.", at: now, checked: ["logs", "events"] }));
    const done = alertDetail(c, 1);
    expect(done).toContain("The fatal line is the test probe.");
    expect(done).toContain("Investigation");
    expect(done).not.toContain("Root cause still unclear");
    expect(done).toContain("What was checked (3)");
  });
});

describe("integrations", () => {
  it("frames the mute control and lists the hub channels", () => {
    const html = integrationsPage(page());
    expect(html).toContain('class="mutebox"');
    expect(html).toContain('name="for" value="1h"');
    expect(html).toContain("ops@example.com");
    const chat = integrationsPage({ ...page(), query: new URLSearchParams("tab=chat") });
    expect(chat).toContain("Discord");
    expect(chat).toContain("Telegram");
    expect(chat).toContain("Zulip");
    expect(chat).not.toContain("No chat integration");
  });
});

describe("tokens and digest", () => {
  it("stores a hash and accepts the secret once", () => {
    const db = openDb(":memory:");
    const made = createToken(db, "opencode", now);
    expect(made.secret.startsWith("dz_")).toBe(true);
    expect(findToken(db, made.secret)?.name).toBe("opencode");
    expect(findToken(db, "dz_nope")).toBeUndefined();
    revokeToken(db, made.id);
    expect(findToken(db, made.secret)).toBeUndefined();
    expect(() => createToken(db, "bad/name")).toThrow(/invalid/);
  });

  it("mutes until a deadline and skips an empty digest", () => {
    const db = openDb(":memory:");
    expect(isMuted(db, now)).toBe(false);
    setMuteUntil(db, muteDeadline("1h", now, "UTC"));
    expect(isMuted(db, now + 1000)).toBe(true);
    expect(isMuted(db, now + 3_600_000)).toBe(false);
    expect(digestText(db, "en", now)).toBeUndefined();
    db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name) VALUES(?,?,?,?,?,?,?,?,?,?)").run(now - 1000, now - 1000, "main", "rule", "log", "error", "fp", "disk full", "sent", "web");
    const text = digestText(db, "fr", now);
    expect(text?.subject).toContain("rapport");
    expect(text?.text).toContain("disk full");
    const midnight = nextMidnight("Europe/Brussels", now);
    const hour = new Intl.DateTimeFormat("en-GB", { timeZone: "Europe/Brussels", hour: "2-digit", hourCycle: "h23" }).format(new Date(midnight));
    expect(["00", "24"]).toContain(hour);
  });
});

describe("smtp", () => {
  it("sends a message to a local relay without AUTH", async () => {
    const got: string[] = [];
    const srv = createServer((sock) => {
      sock.write("220 ready\r\n");
      let buf = "";
      sock.on("data", (chunk) => {
        buf += chunk.toString("utf8");
        const lines = buf.split("\r\n");
        buf = lines.pop() ?? "";
        for (const line of lines) {
          got.push(line);
          if (line.startsWith("EHLO") || line.startsWith("MAIL") || line.startsWith("RCPT") || line === ".") sock.write("250 ok\r\n");
          else if (line === "DATA") sock.write("354 go\r\n");
          else if (line === "QUIT") {
            sock.write("221 bye\r\n");
            sock.end();
          }
        }
      });
    });
    await new Promise<void>((resolve) => srv.listen(0, "127.0.0.1", resolve));
    const port = (srv.address() as { port: number }).port;
    await sendMail({ host: "127.0.0.1", port, from: "a@example.com", to: "b@example.com", subject: "hi", text: "body" });
    srv.close();
    expect(got.some((line) => line === "MAIL FROM:<a@example.com>")).toBe(true);
    expect(got.some((line) => line === "RCPT TO:<b@example.com>")).toBe(true);
  });
});

describe("overview chart and app logos", () => {
  const dir = mkdtempSync(join(tmpdir(), "assets-"));
  mkdirSync(join(dir, "stack-logos"));
  mkdirSync(join(dir, "app-tiles"));
  for (const f of ["stack-logos/authentik.png", "stack-logos/litellm.png", "app-tiles/redis.png"]) writeFileSync(join(dir, f), "x");

  it("maps a container to a stack logo by name, dash prefix, then image", () => {
    expect(loadLogos(dir)).toBe(3);
    const db = openDb(":memory:");
    db.prepare("INSERT INTO containers(instance_id,id,host,name,image,first_seen,last_seen) VALUES('main','1','h','sidecar-x','ghcr.io/o/redis:8@sha256:ab',1,1)").run();
    expect(logoKey(db, "authentik-server")).toBe("authentik");
    expect(logoKey(db, "litellm")).toBe("litellm");
    expect(logoKey(db, "litellm-redis-1")).toBe("litellm");
    expect(logoKey(db, "sidecar-x")).toBe("redis");
    expect(logoKey(db, "unknown-thing")).toBeUndefined();
    expect(logoFile("authentik")).toBe(join(dir, "stack-logos", "authentik.png"));
    expect(logoFile("../etc/passwd")).toBeUndefined();
  });

  it("draws error bars and one pin per kind, with initials when no logo", () => {
    loadLogos(dir);
    const db = openDb(":memory:");
    const p = page(db);
    const q = Math.floor((now - 3_600_000) / 900_000) * 900_000;
    db.prepare("INSERT INTO log_volume(bucket,container_name,level,n) VALUES(?,?,?,?)").run(q, "authentik-server", "error", 7);
    db.prepare("INSERT INTO log_volume(bucket,container_name,level,n) VALUES(?,?,?,?)").run(q, "authentik-server", "info", 900);
    db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,container_name,host,fingerprint,title,status) VALUES(?,?,?,?,?,?,?,?,?,?,?)").run(now - 1_800_000, now - 1_800_000, "main", "r", "log", "error", "mystery-app", "h", "fp", "boom", "sent");
    db.prepare("INSERT INTO events(ts,instance_id,container_name,name,level) VALUES(?,?,?,?,?)").run(now - 1_000_000, "main", "mystery-app", "die", "error");
    db.prepare("INSERT INTO changes(ts,instance_id,container_name,kind) VALUES(?,?,?,?)").run(now - 900_000, "main", "mystery-app", "image");
    db.prepare("INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline) VALUES(?,?,?,?,?,?,?,?,?)").run(now - 7_200_000, now, now - 600_000, "main", "k", "high", "open", '["authentik-server"]', "Disk filling");
    const html = overview(p);
    expect(html).toContain('class="daychart"');
    expect(html).toContain("Last seen");
    expect(html).toContain("7 error lines");
    expect(html).not.toContain("900 error lines");
    expect(html.match(/class="pin"/g)?.length).toBe(3);
    expect(html).toContain('class="app ini"');
    expect(html).toContain("/reporting/logo/");
    const wk = overview({ ...p, query: new URLSearchParams("w=7d") });
    expect(wk).toContain('class="on" href="/reporting/?w=7d"');
    const none = overview(page());
    expect(none).toContain('class="daychart"');
  });
});

describe("host page and MCP catalogue", () => {
  it("host page: header data, charts, container table with logos and links", () => {
    const dir = mkdtempSync(join(tmpdir(), "assets-"));
    mkdirSync(join(dir, "stack-logos"));
    writeFileSync(join(dir, "stack-logos", "authentik.png"), "x");
    loadLogos(dir);
    const db = openDb(":memory:");
    db.prepare("INSERT INTO hosts(instance_id,id,name,json,last_seen) VALUES('main','h1','vm-docker',?,1)").run(JSON.stringify({ nCPU: 4, memTotal: 8e9, diskTotal: 1e11, diskFree: 4e10, dockerVersion: "29.1" }));
    db.prepare("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES('main','c1','h1','authentik-server','running',1,1),('main','c2','h1','old-job','exited',1,1)").run();
    db.prepare("INSERT INTO live_metrics(instance_id,container_id,container_name,host,ts,cpu,cpu_max,mem,mem_pct,net_rx,net_tx,disk_r,disk_w) VALUES('main','c1','authentik-server','h1',?,50,80,1e9,10,1,1,1,1)").run(now - 1000);
    for (let i = 0; i < 6; i++) db.prepare("INSERT INTO metric_roll(ts,instance_id,container_id,container_name,host,cpu_avg,cpu_max,mem_avg,mem_max,mem_pct_avg,net_rx,net_tx,disk_r,disk_w,samples) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,1)").run(now - i * 3_600_000, "main", "c1", "authentik-server", "h1", 40, 90, 1e9, 1.2e9, 10, 100, 50, 10, 5);
    const html = hostPage(page(db), "h1");
    expect(html).toContain("vm-docker");
    expect(html).toContain("Docker 29.1");
    expect(html).toContain("4 cores");
    expect(html).toContain('href="/reporting/metrics/main/h1/authentik-server?h=24"');
    expect(html).toContain("/reporting/logo/authentik");
    expect(html).toContain("old-job");
    expect(html).toContain("<polyline");
    expect(hostPage(page(db), "nope")).toContain("Unknown host");
  });

  it("the catalogue comes from the server's own tools/list, grouped, with types and required flags", async () => {
    const db = openDb(":memory:");
    const server = new McpServer({ name: "t", version: "1" });
    const cfg = page(db).config;
    registerTools(server, { db, config: cfg, clients: new Map(), alerts: new Alerts(db), dispatcherId: async () => 1 });
    const [a, b] = InMemoryTransport.createLinkedPair();
    const client = new Client({ name: "c", version: "1" });
    await Promise.all([server.connect(b), client.connect(a)]);
    const tools = (await client.listTools()).tools;
    await client.close();
    expect(tools.length).toBe(27);
    const defs = tools.map((tl) => {
      const sch = tl.inputSchema as { properties?: Record<string, { type?: string; description?: string }>; required?: string[] };
      return { name: tl.name, description: tl.description ?? "", params: Object.entries(sch.properties ?? {}).map(([name, p]) => ({ name, type: String(p.type ?? "any"), required: (sch.required ?? []).includes(name), description: p.description ?? "" })) };
    });
    const pc = page(db);
    pc.query = new URLSearchParams("tab=mcp");
    const html = integrationsPage(pc, { toolCount: 27, tools: defs });
    for (const d of defs) expect(html).toContain(`id="tool-${d.name}"`);
    expect(html).toContain("toolfam");expect(html).toContain("Available tools");
    expect(html).toContain("History");
    expect(html).toContain("Actions and Dozzle RPC");
    expect(html).toContain("required");
    expect(html).toContain("optional");
  });

  it("container page: alert line on charts, events strip with markers, Go live", () => {
    const db = openDb(":memory:");
    for (let i = 0; i < 6; i++) db.prepare("INSERT INTO metric_roll(ts,instance_id,container_id,container_name,host,cpu_avg,cpu_max,mem_avg,mem_max,mem_pct_avg,net_rx,net_tx,disk_r,disk_w,samples) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,1)").run(now - i * 3_600_000, "main", "c1", "litellm-db", "h1", 40, 90, 1e9, 1.2e9, 10, 100, 50, 10, 5);
    db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name,host) VALUES(?,?,?,?,?,?,?,?,?,?,?)").run(now - 2 * 3_600_000, now - 2 * 3_600_000, "main", "rule", "metric", "error", "fp", "cpu high", "sent", "litellm-db", "h1");
    const html = metricDetail(page(db), "main", "h1", "litellm-db");
    expect(html).toContain("Alert fired");
    expect(html).toContain("evstrip");
    expect(html).toContain("Metric alert 1");
    expect(html).toContain('stroke="#dc2626"');
    expect(html).toContain("Go live");
    const pc = page(db);
    pc.query = new URLSearchParams("live=1");
    metricDetail(pc, "main", "h1", "litellm-db");
    expect(pc.refreshSec).toBe(10);
  });

  it("alerts: rules-matched chart, events search and pager, empty states", () => {
    const db = openDb(":memory:");
    db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name,host,event_count) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)").run(now - 3_600_000, now - 3_600_000, "main", "rule", "log", "error", "fp", "boom", "sent", "caddy", "h1", 4);
    const a = alertsPage(page(db), "alerts");
    expect(a).toContain("How often your rules matched");
    expect(a).toContain("4 matches");
    for (let i = 0; i < 12; i++) db.prepare("INSERT INTO events(ts,instance_id,container_id,container_name,host,name,level,detail) VALUES(?,?,?,?,?,?,?,?)").run(now - i * 1000, "main", "c" + i, "svc" + i, "h1", "die", "warning", "{}");
    const e = alertsPage(page(db), "events");
    expect(e).toContain("Search notifications");
    expect(e).toContain("1-10 of 12");
    expect(e).toContain("1 alerts this month");
    const m = alertsPage(page(db).query ? page(db) : page(db), "muted");
    expect(m).toContain("Nothing muted yet");
    expect(metricsPage(page(db))).toContain("Every container in this window has stopped.");
  });

  it("alert detail: severity chip, evidence lines, events before and after", () => {
    const db = openDb(":memory:");
    const ins = db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name,host,event_count) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)");
    const id = Number(ins.run(now - 3_600_000, now - 3_600_000, "main", "rule", "log", "warn", "fpx", "pg arrete", "sent", "caddy", "h1", 1).lastInsertRowid);
    ins.run(now - 1_800_000, now - 1_800_000, "main", "rule", "log", "warn", "fpx", "pg arrete encore", "sent", "caddy", "h1", 1);
    db.prepare("INSERT INTO log_lines(ts,instance_id,host,container_id,container_name,level,message) VALUES(?,?,?,?,?,?,?)").run(now - 3_600_500, "main", "h1", "c1", "caddy", "error", "FATAL: shutting down");
    db.prepare("INSERT INTO events(ts,instance_id,container_id,container_name,host,name,level,detail) VALUES(?,?,?,?,?,?,?,?)").run(now - 3_601_000, "main", "c1", "caddy", "h1", "die", "warning", "{}");
    const html = alertDetail(page(db), id);
    expect(html).toContain("Warning");
    expect(html).toContain("Evidence");
    expect(html).toContain("FATAL: shutting down");
    expect(html).toContain("Container event: die");
    expect(html).toContain("Added after the alert was sent (1)");
  });
});


/** Decode every rich-tooltip payload of a rendered page. */
function tips(html: string): { h: string; v?: string; l?: string[]; e?: { s: string; t?: string; k?: number }[] }[] {
  return [...html.matchAll(/data-tt="([^"]*)"/g)].map((m) =>
    JSON.parse(m[1]!.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&")),
  );
}

describe("rich chart tooltips (ticket 4307)", () => {
  it("overview: slice tooltip = time, bold error count, alerts of the slice with host, pins carry it too", () => {
    const db = openDb(":memory:");
    const q = Math.floor((now - 3_600_000) / 900_000) * 900_000;
    db.prepare("INSERT INTO log_volume(bucket,container_name,level,n) VALUES(?,?,?,?)").run(q, "app", "error", 501);
    db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,container_name,host,fingerprint,title,status) VALUES(?,?,?,?,?,?,?,?,?,?,?)").run(q + 120_000, q + 120_000, "main", "rule", "log", "error", "app", "vm-demo", "fp", "Disk <full>", "sent");
    const html = overview(page(db));
    const hit = tips(html).find((x) => x.v === "501 error lines");
    expect(hit).toBeTruthy();
    expect(hit!.h).toMatch(/\d/);
    expect(hit!.e?.[0]?.s).toBe("Alert sent: Disk <full>");
    expect(hit!.e?.[0]?.t).toMatch(/ · vm-demo$/);
    expect(html).toContain('class="tt-line"');
    expect(html).toContain('class="hit"');
    expect(html).toMatch(/<circle class="pin"[^>]*data-tt=/);
    expect(html).not.toContain("Disk <full>");
    expect(tips(html).find((x) => x.v === "0 error lines")).toBeTruthy();
  });

  it("overview: French strings", () => {
    const db = openDb(":memory:");
    const q = Math.floor((now - 3_600_000) / 900_000) * 900_000;
    db.prepare("INSERT INTO log_volume(bucket,container_name,level,n) VALUES(?,?,?,?)").run(q, "app", "error", 3);
    const html = overview({ ...page(db), lang: "fr" });
    expect(tips(html).some((x) => x.v === "3 lignes d'erreur")).toBe(true);
  });

  it("container page: every metric chart has per-point tooltips with value and the alerts of the slice", () => {
    const db = openDb(":memory:");
    for (let i = 0; i < 6; i++) db.prepare("INSERT INTO metric_roll(ts,instance_id,container_id,container_name,host,cpu_avg,cpu_max,mem_avg,mem_max,mem_pct_avg,net_rx,net_tx,disk_r,disk_w,samples) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,1)").run(now - i * 3_600_000, "main", "c1", "litellm-db", "h1", 40, 90, 1e9, 1.2e9, 10, 100, 50, 1, 2);
    db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name,host) VALUES(?,?,?,?,?,?,?,?,?,?,?)").run(now - 2 * 3_600_000, now - 2 * 3_600_000, "main", "rule", "metric", "error", "fp", "cpu high", "sent", "litellm-db", "h1");
    const html = metricDetail(page(db), "main", "h1", "litellm-db");
    const all = tips(html);
    const rowsOf = (x: { s?: { n: string; v: string; c: string }[] }) => (x.s ?? []).map((r) => `${r.n}=${r.v}`);
    expect(all.some((x) => rowsOf(x).join() === "avg=40%,peak=90%")).toBe(true);
    expect(all.some((x) => rowsOf(x)[0]?.startsWith("avg=") && rowsOf(x).some((r) => r.startsWith("limit=")))).toBe(true); // memory + limit
    expect(all.some((x) => rowsOf(x)[0]?.startsWith("rx=") && rowsOf(x)[1]?.startsWith("tx="))).toBe(true);
    expect(all.some((x) => rowsOf(x)[0]?.startsWith("read=") && rowsOf(x)[1]?.startsWith("write="))).toBe(true);
    expect(all.find((x) => x.s?.length)?.s?.every((r) => r.c.length > 0)).toBe(true); // one coloured dot per series
    expect(all.find((x) => x.s?.length)?.h).toMatch(/^[A-Z][a-z]{2} \d{1,2}, \d{1,2}:\d{2} (AM|PM)$/); // « Dec 7, 10:12 PM »
    expect(html).toContain('class="tt-pt"'); // point on the curve
    expect(html).toContain("A container with a CPU limit reports against that limit");
    expect(html).toContain("lgd"); // coloured legend next to each title
    expect(all.filter((x) => x.e?.some((e) => e.s === "Alert sent: cpu high" && e.t?.endsWith(" · h1"))).length).toBeGreaterThanOrEqual(4);
    expect((html.match(/class="tt-line"/g) ?? []).length).toBeGreaterThanOrEqual(4);
  });

  it("sparklines carry a time + value tooltip only when asked", () => {
    const withTip = spark([1, 2, 3], "red", 60, 20, { c: page(), from: now - 3_600_000, to: now, fmt: (n) => `${n}%`, name: "CPU" });
    expect(tips(withTip).map((x) => x.s?.map((r) => `${r.n}=${r.v}`).join())).toEqual(["CPU=1%", "CPU=2%", "CPU=3%"]);
    expect(spark([1, 2, 3], "red", 60, 20)).not.toContain("data-tt");
  });

  it("host page: charts and sparklines are interactive, alerts of the host listed", () => {
    const db = openDb(":memory:");
    db.prepare("INSERT INTO hosts(instance_id,id,name,json,last_seen) VALUES('main','h1','vm-docker',?,1)").run(JSON.stringify({ nCPU: 4, memTotal: 8e9 }));
    db.prepare("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES('main','c1','h1','authentik-server','running',1,1)").run();
    db.prepare("INSERT INTO live_metrics(instance_id,container_id,container_name,host,ts,cpu,cpu_max,mem,mem_pct,net_rx,net_tx,disk_r,disk_w) VALUES('main','c1','authentik-server','h1',?,50,80,1e9,10,1,1,1,1)").run(now - 1000);
    for (let i = 0; i < 6; i++) db.prepare("INSERT INTO metric_roll(ts,instance_id,container_id,container_name,host,cpu_avg,cpu_max,mem_avg,mem_max,mem_pct_avg,net_rx,net_tx,disk_r,disk_w,samples) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,1)").run(now - i * 3_600_000, "main", "c1", "authentik-server", "h1", 40, 90, 1e9, 1.2e9, 10, 100, 50, 1, 2);
    db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name,host) VALUES(?,?,?,?,?,?,?,?,?,?,?)").run(now - 2 * 3_600_000, now - 2 * 3_600_000, "main", "rule", "metric", "error", "fp", "host alert", "sent", "authentik-server", "h1");
    const html = hostPage(page(db), "h1");
    expect(tips(html).some((x) => x.e?.some((e) => e.s === "Alert sent: host alert"))).toBe(true);
    expect(tips(html).some((x) => x.s?.[0]?.n === "CPU")).toBe(true);
    expect(html).toContain("A container with a CPU limit reports against that limit");
    expect(tips({ ...page(db), lang: "fr" } && hostPage({ ...page(db), lang: "fr" }, "h1")).find((x) => x.s?.length)?.h).toMatch(/\d{1,2} \p{L}+\.?, \d{2}:\d{2}/u);
  });

  it("layout ships the tooltip script and style once, no external dependency", () => {
    const html = overview(page());
    expect(html.match(/addEventListener\("pointermove"/g)?.length).toBe(1);
    expect(html).toContain(".tt-line.on");
    expect(html).not.toMatch(/<script[^>]+src=/);
  });
});

describe("rich tooltips on the histograms (ticket 4307)", () => {
  it("alerts: each hourly bar lists the alerts of its hour; events and log volume bars give counts", () => {
    const c = page();
    c.db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,fingerprint,title,status,container_name,host,event_count) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)").run(now - 30 * 60_000, now - 30 * 60_000, "main", "rule", "log", "error", "fp1", "Alpha broke", "sent", "app", "vm-x", 4);
    const list = alertsPage(c, "alerts");
    const bar = tips(list).find((x) => x.v === "4 rule matches");
    expect(bar?.e?.[0]?.s).toBe("Alert sent: Alpha broke");
    expect(bar?.e?.[0]?.t).toMatch(/ · vm-x$/);
    const ev = alertsPage(c, "events");
    expect(tips(ev).some((x) => /^\d+ events$/.test(x.v ?? "") && x.l?.length === 2)).toBe(true);
    const logs = logsPage(c, {
      rows: [{ ts: now - 60_000, level: "error", container: "app", message: "boom" }],
      ms: 1,
      from: now - 15 * 60_000,
      to: now,
      bars: [[0, 0, 0, 2, 5]],
    });
    const vol = tips(logs).find((x) => x.v === "7 lines");
    expect(vol?.l).toEqual(["warn: 2", "err: 5"]);
  });
});

// Tickets 4309 / 4310 : page constat à parité, « Ask about this » riche, jamais de réponse vide.
describe("finding page (4309)", () => {
  function seed() {
    const db = openDb(":memory:");
    const lines = [];
    for (let i = 0; i < 7; i++) lines.push({ instance_id: "main", host: "nas", container_id: "c1", container_name: "immich_server", ts: now - 3_600_000 - i * 1000, level: "error", message: `ML request failed #${i}` });
    lines.push({ instance_id: "main", host: "nas", container_id: "c1", container_name: "immich_server", ts: now - 3_000_000, level: "warn", message: "status 500" });
    lines.push({ instance_id: "main", host: "other-host", container_id: "c9", container_name: "immich_server", ts: now - 3_000_000, level: "warn", message: "status 500" });
    insertLines(db, lines);
    db.prepare("INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline,why) VALUES(?,?,?,?,?,?,?,?,?,?)").run(now - 7_200_000, now, now, "main", "fp", "high", "open", '["immich_server"]', "SmartSearch loops", "ML down");
    return db;
  }

  it("always shows a suggested fix, groups by level and container with prevalence, evidence, checks and the action bar", () => {
    const html = findingDetail(page(seed()), 1);
    expect(html).toContain("Suggested fix");
    expect(html).toContain("Open the logs of immich_server"); // empty fix -> never a page without a suggestion
    expect(html).toContain("ERROR");
    expect(html).toContain("WARN");
    expect(html).toContain("No other host logged this in the last 30 days.");
    expect(html).toContain("Logged by 1 other host(s) in the last 30 days");
    expect((html.match(/ML request failed #/g) ?? []).length).toBeGreaterThanOrEqual(5);
    expect(html).toContain("What the review rests on");
    expect(html).toContain("What was checked (4)");
    for (const a of ["ask", "fix", "ignore", "rate_up", "rate_down"]) expect(html).toContain(`name="action" value="${a}"`);
    expect(html).toContain("View metrics");
    expect(html).toContain("Was this useful?");
  });

  it("French strings", () => {
    const html = findingDetail({ ...page(seed()), lang: "fr" }, 1);
    expect(html).toContain("Suggestion de correction");
    expect(html).toContain("Aucun autre hôte n&#39;a journalisé ceci");
    expect(html).toContain("Sur quoi repose la revue");
  });

  it("ensureFix generates the missing fix with the local model and stores it", async () => {
    const db = seed();
    vi.stubGlobal("fetch", async (_u: string, init: { body: string }) => {
      expect((JSON.parse(init.body) as { model: string }).model).toBe("small-local");
      return new Response(JSON.stringify({ choices: [{ message: { content: "Restart the ML service." } }] }), { status: 200 });
    });
    const llm = { baseUrl: "http://llm", apiKey: "k", model: "big", summaryModel: "small-local", language: "en" } as never;
    const out = await ensureFix(db, llm, { id: 1, headline: "h", why: "w", fix: null, containers: "[]" }, "x", () => {});
    expect(out).toBe("Restart the ML service.");
    expect((db.prepare("SELECT fix FROM findings WHERE id=1").get() as { fix: string }).fix).toBe("Restart the ML service.");
    vi.unstubAllGlobals();
  });
});

describe("rich Ask about this (4310)", () => {
  const llm = { baseUrl: "http://llm", apiKey: "k", model: "big", summaryModel: "small-local", language: "en" } as never;
  const reply = (c: string) => new Response(JSON.stringify({ choices: [{ message: { content: c } }] }), { status: 200 });

  it("falls back to the summary model when the main one answers nothing, with the dedicated prompt", async () => {
    const seen: { model: string; system: string }[] = [];
    vi.stubGlobal("fetch", async (_u: string, init: { body: string }) => {
      const b = JSON.parse(init.body) as { model: string; messages: { content: string }[] };
      seen.push({ model: b.model, system: b.messages[0]!.content });
      return reply(b.model === "big" ? "" : "Cause: ML down.");
    });
    const r = await investigate(llm, "topic", "evidence", "", () => {});
    expect(r.ask).toBe("Cause: ML down.");
    expect(seen.map((x) => x.model)).toEqual(["big", "small-local"]);
    expect(seen[0]!.system).toContain("do not ask for it");
    vi.unstubAllGlobals();
  });

  it("never returns an empty answer: both models empty or failing gives an explicit notice", async () => {
    vi.stubGlobal("fetch", async () => reply(""));
    const r = await investigate(llm, "t", "e", "", () => {});
    expect(r.ask).toBeUndefined();
    expect(r.notice).toContain("No model answered");
    vi.stubGlobal("fetch", async () => new Response("boom", { status: 500 }));
    expect((await investigate(llm, "t", "e", "", () => {})).notice).toContain("500");
    vi.unstubAllGlobals();
  });

  it("finding context carries logs, related alerts and events for the model", () => {
    const db = openDbSeed();
    const ctx = findingContext(db, { why: "ML down", fix: "" }, ["immich_server"], now);
    expect(ctx).toContain("ML request failed #0");
    expect(ctx).toContain("Alert X");
  });
});

function openDbSeed() {
  const db = openDb(":memory:");
  insertLines(db, [{ instance_id: "main", host: "nas", container_id: "c1", container_name: "immich_server", ts: now - 60_000, level: "error", message: "ML request failed #0" }]);
  db.prepare("INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,container_name,host,fingerprint,title,status) VALUES(?,?,?,?,?,?,?,?,?,?,?)").run(now - 30_000, now - 30_000, "main", "rule", "log", "error", "immich_server", "nas", "fp", "Alert X", "sent");
  return db;
}

// Pièce 8 du socle (mobile iPhone) : le bloc doit rester dans la coquille.
describe("socle pièce 8 — mobile", () => {
  const ui = readFileSync(new URL("../src/web/ui.ts", import.meta.url), "utf8");
  it("porte le bloc Pièce 8 (champs 16 px, cibles 44 px, débordement, encoche)", () => {
    expect(ui).toContain("Pièce 8 — mobile");
    expect(ui).toContain("input:not([type=checkbox]):not([type=radio]),select,textarea{font-size:16px}");
    expect(ui).toContain("main{overflow-wrap:anywhere;");
    expect(ui).toContain("env(safe-area-inset-left)");
    expect(ui).toContain("main table{display:block;max-width:100%;overflow-x:auto}");
    expect(ui).toContain("main pre{max-width:100%;overflow-x:auto}");
    expect(ui).toContain("@media (pointer:coarse)");
    expect(ui).toContain("min-height:44px");
  });
  it("le corps des cartes de findings peut rétrécir (min-width:0)", () => {
    expect(ui).toContain(".find>div{min-width:0;overflow-wrap:anywhere}");
  });
  it("viewport-fit=cover dans la meta viewport de la coquille", () => {
    expect(layout(page(), "", "Overview", "")).toMatch(/name="viewport" content="[^"]*viewport-fit=cover/);
  });
});
