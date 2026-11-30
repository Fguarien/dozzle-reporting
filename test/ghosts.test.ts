// Ticket 3456 : un conteneur éphémère (docker run --rm, sonde falco) qui naît et meurt entre deux
// snapshots `containers-changed` restait `running` dans la table, et l'ingestion des logs le
// relançait toutes les 2 s en 404 « container not found » (~4 000 erreurs / h après 28 h d'uptime).
import { describe, expect, it } from "vitest";
import { openDb } from "../src/store/db.ts";
import { Collector } from "../src/collector.ts";
import { DozzleClient, DozzleError } from "../src/dozzle/client.ts";
import { startLogIngest } from "../src/logs/ingest.ts";

const client = new DozzleClient({ id: "main", name: "t", url: "http://dozzle.invalid", auth: { mode: "none" } });
const c = (id: string, name: string, host: string) => ({ id, name, host, image: "img:1", state: "running", labels: {} });
const state = (db: ReturnType<typeof openDb>, id: string) =>
  (db.prepare("SELECT state FROM containers WHERE id=?").get(id) as { state: string } | undefined)?.state;

function setup() {
  const db = openDb(":memory:");
  const col = new Collector(db, client, { bucketSeconds: 30, now: () => Date.UTC(2026, 10, 30, 6, 0, 0) });
  col.handle("containers-changed", JSON.stringify([c("keep", "web", "h1"), c("eph", "cranky_curie", "h1")]));
  return { db, col };
}

describe("ghost containers (3456)", () => {
  it("retires a container on its die event, without waiting for the next snapshot", () => {
    const s = setup();
    s.col.handle("container-event", JSON.stringify({ name: "die", host: "h1", actorId: "eph", actorAttributes: { exitCode: "0" } }));
    expect(state(s.db, "eph")).toBe("exited");
    expect(state(s.db, "keep")).toBe("running");
  });

  it("retires a container on destroy", () => {
    const s = setup();
    s.col.handle("container-event", JSON.stringify({ name: "destroy", host: "h1", actorId: "eph" }));
    expect(state(s.db, "eph")).toBe("exited");
  });

  it("brings a restarted container back to running on start", () => {
    const s = setup();
    s.col.handle("container-event", JSON.stringify({ name: "die", host: "h1", actorId: "eph", actorAttributes: { exitCode: "1" } }));
    s.col.handle("container-event", JSON.stringify({ name: "start", host: "h1", actorId: "eph" }));
    expect(state(s.db, "eph")).toBe("running");
  });

  it("log ingest retires a container Dozzle answers 404 for, instead of retrying it forever", async () => {
    const s = setup();
    let calls = 0;
    const fake = {
      logsBetween: async (_h: string, id: string) => {
        calls++;
        if (id === "eph") throw new DozzleError(404, "logs between → 404 rpc error: code = NotFound desc = container not found");
        return [];
      },
    } as unknown as DozzleClient;
    const stop = startLogIngest(s.db, new Map([["main", fake]]), () => {}, 1);
    await new Promise((r) => setTimeout(r, 1_200));
    stop();
    expect(calls).toBeGreaterThan(0);
    expect(state(s.db, "eph")).toBe("exited");
    expect(state(s.db, "keep")).toBe("running");
  });
});
