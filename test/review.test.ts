import { afterEach, describe, expect, it, vi } from "vitest";
import { openDb } from "../src/store/db.ts";
import { reviewLogs, reviewHealth, askResult, compactEvidence } from "../src/llm/review.ts";
import type { Config } from "../src/config.ts";
import type { DozzleClient } from "../src/dozzle/client.ts";

// Ticket 3530 : a review model out of budget froze every finding status for 6 days.
const NOW = 10_000_000_000;
const cfg = { llm: { baseUrl: "http://llm", apiKey: "k", model: "big-paid", summaryModel: "small-local", language: "en" } } as unknown as Config;
const client = { containerLines: async () => [{ message: "dial tcp 10.0.0.1:5432: connection refused", level: "error" }] } as unknown as DozzleClient;

function setup() {
  const db = openDb(":memory:");
  db.prepare("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES('main','c1','h1','api','running',?,?)").run(NOW, NOW);
  // A finding seen days ago that the logs no longer show.
  db.prepare("INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline) VALUES(1,1,1,'main','old-gone','high','ongoing','[]','old problem')").run();
  return db;
}

function stubLlm(answer: (model: string) => Response) {
  const models: string[] = [];
  vi.stubGlobal("fetch", async (_u: string, init: { body: string }) => {
    const m = (JSON.parse(init.body) as { model: string }).model;
    models.push(m);
    return answer(m);
  });
  return models;
}
const ok = (findings: unknown[]) => new Response(JSON.stringify({ choices: [{ message: { content: JSON.stringify({ findings }) } }] }), { status: 200 });
const budget = () => new Response('{"error":{"message":"Budget has been exceeded!"}}', { status: 422 });

afterEach(() => vi.unstubAllGlobals());

describe("reviewLogs fallback (3530)", () => {
  it("falls back on the summary model, so statuses still move", async () => {
    const db = setup();
    const models = stubLlm((m) => (m === "big-paid" ? budget() : ok([{ key: "pg-refused", severity: "high", containers: ["api"], headline: "pg refused" }])));
    const r = await reviewLogs(db, cfg, new Map([["main", client]]), () => {}, NOW);
    expect(models).toEqual(["big-paid", "small-local"]);
    expect(r.resolved).toBe(1);
    const st = db.prepare("SELECT fingerprint, status FROM findings ORDER BY fingerprint").all();
    expect(st).toEqual([
      { fingerprint: "old-gone", status: "resolved" },
      { fingerprint: "pg-refused", status: "open" },
    ]);
    expect(reviewHealth(db)).toMatchObject({ lastOk: NOW, lastError: "" });
  });

  it("records the failure when both models fail, and resolves nothing", async () => {
    const db = setup();
    stubLlm(() => budget());
    const r = await reviewLogs(db, cfg, new Map([["main", client]]), () => {}, NOW);
    expect(r.resolved).toBe(0);
    const h = reviewHealth(db);
    expect(h.lastOk).toBe(0);
    expect(h.lastRun).toBe(NOW);
    expect(h.lastError).toMatch(/1\/1 chunks failed.*big-paid.*Budget.*small-local/);
  });

  it("a failed chunk only shields the findings of its own containers", async () => {
    const db = openDb(":memory:");
    for (const n of ["api", "worker"]) db.prepare("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES('main',?,'h1',?,'running',?,?)").run(n, n, NOW, NOW);
    const ins = db.prepare("INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline) VALUES(1,1,1,'main',?,'high','ongoing',?,?)");
    ins.run("api-gone", '["api"]', "api old");
    ins.run("worker-unknown", '["worker"]', "worker old");
    ins.run("no-containers", "[]", "unplaced");
    const cl = { containerLines: async (o: { id: string }) => [{ message: `${o.id} boom`, level: "error" }] } as unknown as DozzleClient;
    vi.stubEnv("LLM_CHUNK_CHARS", "10"); // one container per chunk
    stubLlm(() => ok([]));
    vi.stubGlobal("fetch", async (_u: string, init: { body: string }) => (init.body.includes("## worker") ? budget() : ok([])));
    const r = await reviewLogs(db, cfg, new Map([["main", cl]]), () => {}, NOW);
    expect(r.resolved).toBe(1);
    const st = Object.fromEntries((db.prepare("SELECT fingerprint, status FROM findings").all() as { fingerprint: string; status: string }[]).map((x) => [x.fingerprint, x.status]));
    expect(st).toEqual({ "api-gone": "resolved", "worker-unknown": "ongoing", "no-containers": "ongoing" });
    vi.unstubAllEnvs();
  });
});

describe("ask: a model that renders nothing must not look like a click that did nothing", () => {
  const llm = cfg.llm!;
  const reply = (message: Record<string, unknown>) =>
    vi.stubGlobal("fetch", async () => new Response(JSON.stringify({ choices: [{ message }] }), { status: 200 }));
  afterEach(() => vi.unstubAllGlobals());

  it("empty content falls back to reasoning_content", async () => {
    reply({ content: "", reasoning_content: "Le conteneur a ete tue par OOM." });
    const r = await askResult(llm, "t", "e", "", () => {});
    expect(r.ask).toContain("OOM");
    expect(r.notice).toBeUndefined();
  });

  it("empty everywhere gives an explicit notice, never nothing", async () => {
    reply({ content: "" });
    const r = await askResult({ ...llm, language: "fr" }, "t", "e", "", () => {});
    expect(r.ask).toBeUndefined();
    expect(r.notice).toContain("rien rendu");
  });

  it("logs model, duration and size", async () => {
    reply({ content: "ok reponse" });
    const lines: string[] = [];
    await askResult(llm, "t", "e", "", (l) => lines.push(l));
    expect(lines[0]).toMatch(/^ask: model=small-local ms=\d+ chars=10$/);
  });

  it("an LLM error becomes a notice", async () => {
    vi.stubGlobal("fetch", async () => new Response("boom", { status: 500 }));
    const r = await askResult(llm, "t", "e", "", () => {});
    expect(r.notice).toContain("LLM 500");
  });
});

// Ticket 5113: the evidence sent to the LLM was cut at 400 chars and lost the `error` field of Caddy JSON lines.
describe("compactEvidence (5113)", () => {
  const caddy = JSON.stringify({
    level: "error",
    ts: 1766000000.123,
    logger: "http.log.error",
    msg: "dial tcp 10.0.0.9:8080: connect: connection refused",
    request: {
      remote_ip: "192.0.2.1",
      proto: "HTTP/2.0",
      method: "GET",
      host: "app.example.test",
      uri: "/api/v1/things?x=1",
      headers: { "User-Agent": ["x".repeat(300)], Cookie: ["y".repeat(300)] },
    },
    duration: 0.0012,
    status: 502,
    err_id: "abc123",
    err_trace: "reverseproxy.statusError (reverseproxy.go:1299)",
    error: "dial tcp 10.0.0.9:8080: connect: connection refused",
  });

  it("the raw line is longer than 400 chars and its error field lies beyond the cut", () => {
    expect(caddy.length).toBeGreaterThan(400);
    expect(caddy.slice(0, 400)).not.toContain('"error":');
  });

  it("keeps error, status, uri and host of a Caddy JSON line", () => {
    const out = compactEvidence(caddy);
    expect(out.length).toBeLessThanOrEqual(400);
    expect(out).toContain("error=dial tcp 10.0.0.9:8080: connect: connection refused");
    expect(out).toContain("status=502");
    expect(out).toContain("uri=/api/v1/things?x=1");
    expect(out).toContain("host=app.example.test");
    expect(out).not.toContain("User-Agent");
  });

  it("a very long uri cannot push the error out", () => {
    const l = JSON.stringify({ level: "error", status: 500, request: { host: "h", uri: "/" + "a".repeat(900) }, error: "upstream timeout" });
    const out = compactEvidence(l);
    expect(out.length).toBeLessThanOrEqual(400);
    expect(out).toContain("error=upstream timeout");
  });

  it("plain text and invalid JSON are cut at 400 as before", () => {
    expect(compactEvidence("a".repeat(1000))).toBe("a".repeat(400));
    const bad = "{" + "b".repeat(1000);
    expect(compactEvidence(bad)).toBe(bad.slice(0, 400));
    expect(compactEvidence("short line")).toBe("short line");
  });

  it("reviewLogs sends the error field of a Caddy line to the model", async () => {
    const db = setup();
    let prompt = "";
    vi.stubGlobal("fetch", async (_u: string, init: { body: string }) => {
      prompt = init.body;
      return ok([]);
    });
    const caddyClient = { containerLines: async () => [{ message: caddy, level: "error" }] } as unknown as DozzleClient;
    await reviewLogs(db, cfg, new Map([["main", caddyClient]]), () => {}, NOW);
    expect(prompt).toContain("connection refused");
    expect(prompt).toContain("status=502");
  });
});

