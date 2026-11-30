import { afterEach, describe, expect, it, vi } from "vitest";
import { openDb } from "../src/store/db.ts";
import { reviewLogs, reviewHealth } from "../src/llm/review.ts";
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
