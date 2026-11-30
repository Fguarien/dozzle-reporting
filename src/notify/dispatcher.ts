import type { Config } from "../config.ts";
import { kvGet, kvSet, type Db } from "../store/db.ts";
import type { DozzleClient } from "../dozzle/client.ts";

/**
 * Make sure each Dozzle instance has a webhook dispatcher pointing at us; cache its id.
 *
 * Ticket 3460 : an existing dispatcher is REALIGNED on the expected URL. Dozzle agents send the
 * webhooks themselves, from their own host : a URL only resolvable on vm-docker
 * (`http://dozzle-reporting:8095`) lost every alert of every other host, and changing
 * WEBHOOK_BASE_URL had no effect because the dispatcher already existed.
 */
export async function ensureDispatcher(db: Db, cfg: Config, client: DozzleClient, webhookUrl: string, log: (m: string) => void = () => {}): Promise<number> {
  const key = `dispatcher:${client.id}`;
  const url = `${webhookUrl}/hooks/dozzle/${encodeURIComponent(client.id)}`;
  const spec = {
    name: "dozzle-reporting",
    type: "webhook" as const,
    url,
    headers: cfg.webhookSecret ? { Authorization: `Bearer ${cfg.webhookSecret}` } : undefined,
  };
  const cached = kvGet(db, key);
  const list = await client.listDispatchers();
  const found =
    (cached ? list.find((d) => String(d.id) === cached) : undefined) ??
    list.find((d) => d.type === "webhook" && d.name === "dozzle-reporting");
  if (found) {
    if (found.url !== url) {
      await client.updateDispatcher(found.id, spec);
      log(`webhook dispatcher #${found.id} in ${client.id} realigned: ${found.url ?? "?"} -> ${url}`);
    }
    kvSet(db, key, String(found.id));
    return found.id;
  }
  const created = await client.createDispatcher(spec);
  kvSet(db, key, String(created.id));
  log(`created webhook dispatcher #${created.id} in ${client.id}`);
  return created.id;
}
