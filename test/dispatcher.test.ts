// Ticket 3460 : le dispatcher Dozzle existant doit être réaligné sur l'URL attendue.
import { describe, expect, it } from "vitest";
import { openDb, kvGet } from "../src/store/db.ts";
import { ensureDispatcher } from "../src/notify/dispatcher.ts";
import type { Config } from "../src/config.ts";
import type { DozzleClient, Dispatcher } from "../src/dozzle/client.ts";

function fake(list: Dispatcher[]) {
  const calls: { op: string; id?: number; url: string; auth?: string }[] = [];
  const cl = {
    id: "main",
    listDispatchers: async () => list,
    createDispatcher: async (d: { url: string; headers?: Record<string, string> }) => {
      calls.push({ op: "create", url: d.url, auth: d.headers?.Authorization });
      return { id: 9, name: "dozzle-reporting", type: "webhook", url: d.url };
    },
    updateDispatcher: async (id: number, d: { url: string; headers?: Record<string, string> }) => {
      calls.push({ op: "update", id, url: d.url, auth: d.headers?.Authorization });
      return {};
    },
  } as unknown as DozzleClient;
  return { cl, calls };
}
const cfg = { webhookSecret: "s3" } as unknown as Config;
const BASE = "http://10.234.1.43:8295";

describe("ensureDispatcher (3460)", () => {
  it("realigns an existing dispatcher whose URL only resolves on vm-docker, keeping the bearer", async () => {
    const db = openDb(":memory:");
    const { cl, calls } = fake([{ id: 2, name: "dozzle-reporting", type: "webhook", url: "http://dozzle-reporting:8095/hooks/dozzle/main" }]);
    expect(await ensureDispatcher(db, cfg, cl, BASE)).toBe(2);
    expect(calls).toEqual([{ op: "update", id: 2, url: `${BASE}/hooks/dozzle/main`, auth: "Bearer s3" }]);
    expect(kvGet(db, "dispatcher:main")).toBe("2");
  });

  it("leaves an aligned dispatcher alone", async () => {
    const db = openDb(":memory:");
    const { cl, calls } = fake([{ id: 2, name: "dozzle-reporting", type: "webhook", url: `${BASE}/hooks/dozzle/main` }]);
    expect(await ensureDispatcher(db, cfg, cl, BASE)).toBe(2);
    expect(calls).toEqual([]);
  });

  it("creates one when none exists", async () => {
    const db = openDb(":memory:");
    const { cl, calls } = fake([{ id: 1, name: "alerts-hub", type: "webhook", url: "http://10.234.1.121:8099/alerts-notify" }]);
    expect(await ensureDispatcher(db, cfg, cl, BASE)).toBe(9);
    expect(calls.map((c) => c.op)).toEqual(["create"]);
  });
});
