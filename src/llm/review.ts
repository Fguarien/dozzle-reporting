import { kvGet, kvSet, type Db } from "../store/db.ts";
import type { Config } from "../config.ts";
import type { DozzleClient } from "../dozzle/client.ts";
import type { AlertRow } from "../alerts.ts";
import { mapLimit } from "../mcp/tools.ts";

type Llm = NonNullable<Config["llm"]>;

/** One chat completion against an OpenAI-compatible endpoint (LiteLLM, Ollama, OpenAI…). */
export async function chat(llm: Llm, system: string, user: string, json = false): Promise<string> {
  const r = await fetch(`${llm.baseUrl}/chat/completions`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...(llm.apiKey ? { Authorization: `Bearer ${llm.apiKey}` } : {}) },
    body: JSON.stringify({
      model: llm.model,
      temperature: 0.1,
      messages: [
        { role: "system", content: system },
        { role: "user", content: user },
      ],
      ...(json ? { response_format: { type: "json_object" } } : {}),
    }),
    signal: AbortSignal.timeout(Number(process.env["LLM_TIMEOUT_MS"] ?? 300_000)),
  });
  if (!r.ok) throw new Error(`LLM ${r.status}: ${(await r.text()).slice(0, 200)}`);
  const j = (await r.json()) as { choices: { message: { content?: string | null; reasoning_content?: string | null; reasoning?: string | null } }[] };
  const m = j.choices[0]?.message;
  // Reasoning models (mistral-large through LiteLLM) can put a short answer in reasoning_content and leave content "".
  return m?.content?.trim() ? m.content : (m?.reasoning_content ?? m?.reasoning ?? m?.content ?? "");
}

const LANG_NAME: Record<string, string> = { fr: "French", en: "English", de: "German", nl: "Dutch", es: "Spanish" };

/** Two-sentence summary + short title for a sent alert, in the configured language. */
export async function summarizeAlert(llm: Llm, a: AlertRow): Promise<{ title: string; summary: string }> {
  // Alerts fire many times a day: they use the (cheaper) summary model, the daily review keeps LLM_MODEL.
  const out = await chat(
    { ...llm, model: llm.summaryModel },
    `You triage Docker container alerts for an operator. Answer in ${LANG_NAME[llm.language] ?? llm.language}. Return JSON {"title": string, "summary": string}. ` +
      `title: under 90 characters, "<container> <what happened> — <cause>". summary: 2 sentences, quote the exact error, say what to check. No speculation beyond the evidence.`,
    `Container: ${a.container_name}\nRule: ${a.source}\nKind: ${a.kind}\nEvidence:\n${(a.sample ?? "").slice(0, 3000)}`,
    true,
  );
  const j = JSON.parse(out) as { title?: string; summary?: string };
  return { title: j.title ?? a.title ?? "", summary: j.summary ?? "" };
}

/** One-shot operator question about an alert, finding or container (the Cloud « Ask about this »). */
export async function askAbout(llm: Llm, topic: string, evidence: string, question: string): Promise<string> {
  return chat(
    { ...llm, model: llm.summaryModel },
    `You are the operator's assistant for a self-hosted Dozzle. Answer in ${LANG_NAME[llm.language] ?? llm.language}. ` +
      `Be concrete: quote the evidence, say what to check, what to change. No filler. If the evidence is thin, say so.`,
    `Topic:\n${topic}\n\nEvidence:\n${evidence.slice(0, 12_000)}\n\nQuestion: ${question.trim() || "What happened, why, and what should I do?"}`,
    false,
  );
}

/** askAbout with a visible outcome: an empty answer or an error is a notice, and every call is logged. */
export async function askResult(
  llm: Llm,
  topic: string,
  evidence: string,
  question: string,
  log: (line: string) => void,
): Promise<{ ask?: string; notice?: string }> {
  const t0 = Date.now();
  try {
    const out = (await askAbout(llm, topic, evidence, question)).trim();
    log(`ask: model=${llm.summaryModel} ms=${Date.now() - t0} chars=${out.length}`);
    if (!out) {
      return { notice: llm.language === "fr" ? "Le modèle n'a rien rendu. Réessayez ou précisez la question." : "The model returned nothing. Try again or make the question more specific." };
    }
    return { ask: out };
  } catch (e) {
    log(`ask: model=${llm.summaryModel} ms=${Date.now() - t0} error=${(e as Error).message.slice(0, 120)}`);
    return { notice: (e as Error).message.slice(0, 240) };
  }
}

interface RawFinding {
  key: string;
  severity: "low" | "medium" | "high" | "critical";
  containers: string[];
  headline: string;
  why: string;
  fix: string;
}

/**
 * Ticket 5113: a structured (JSON) log line was cut at 400 characters, which dropped what comes last: for a Caddy
 * error line that is the `error` field, the only one saying why the request failed. Keep the useful fields
 * (level, logger, msg, status, method, host, uri, error) of a JSON line before truncating; plain text is cut as before.
 */
export function compactEvidence(message: string, max = 400): string {
  const t = message.trim();
  if (t.startsWith("{")) {
    try {
      const o = JSON.parse(t) as Record<string, unknown>;
      if (o && typeof o === "object" && !Array.isArray(o)) {
        const req = o["request"] && typeof o["request"] === "object" ? (o["request"] as Record<string, unknown>) : {};
        const pick = (k: string, v: unknown) => (v === undefined || v === null || v === "" ? "" : `${k}=${typeof v === "string" ? v : JSON.stringify(v)}`);
        const parts = [
          pick("level", o["level"]),
          pick("logger", o["logger"]),
          pick("msg", o["msg"] ?? o["message"]),
          pick("status", o["status"]),
          pick("method", req["method"] ?? o["method"]),
          pick("host", req["host"] ?? o["host"]),
          pick("uri", req["uri"] ?? o["uri"]),
          pick("error", o["error"] ?? o["err"]),
        ].filter(Boolean);
        if (parts.length) {
          // `error` keeps up to half of the budget, the other fields share the rest: a long uri cannot push the error out.
          const err = (parts.find((p) => p.startsWith("error=")) ?? "").slice(0, Math.floor(max / 2));
          const head = parts.filter((p) => !p.startsWith("error=")).join(" ").slice(0, max - err.length - 1);
          return `${head} ${err}`.trim();
        }
      }
    } catch {
      // not JSON after all: plain truncation below
    }
  }
  return message.slice(0, max);
}

/**
 * Daily log review: read the last 24 h of warn/error/fatal lines of every running container,
 * ask the LLM which problems are worth fixing, and reconcile with stored findings:
 * still seen → ongoing, not seen → resolved, new → open.
 */
export async function reviewLogs(db: Db, cfg: Config, clients: Map<string, DozzleClient>, log: (m: string) => void, now = Date.now()): Promise<{ open: number; resolved: number }> {
  if (!cfg.llm) return { open: 0, resolved: 0 };
  const llm = cfg.llm;
  const running = db.prepare("SELECT instance_id, id, host, name FROM containers WHERE state='running' AND last_seen > ?").all(now - 3_600_000) as { instance_id: string; id: string; host: string; name: string }[];
  const evidence: string[] = [];
  await mapLimit(running, 8, async (c) => {
    const cl = clients.get(c.instance_id);
    if (!cl) return;
    try {
      const lines = await cl.containerLines({ host: c.host, id: c.id, from: new Date(now - 86_400_000), levels: ["warn", "error", "fatal"], limit: 300 });
      if (!lines.length) return;
      // Deduplicate by shape so one noisy loop does not crowd out everything else.
      const seen = new Map<string, { n: number; msg: string; level: string }>();
      for (const l of lines) {
        const msg = compactEvidence(l.message);
        const k = msg.replace(/\d+/g, "#").slice(0, 160);
        const e = seen.get(k);
        if (e) e.n++;
        else seen.set(k, { n: 1, msg, level: l.level });
      }
      const top = [...seen.values()].sort((a, b) => b.n - a.n).slice(0, 8);
      evidence.push(`## ${c.name}\n${top.map((t) => `- [${t.level} ×${t.n}] ${t.msg}`).join("\n")}`);
    } catch (e) {
      // Ephemeral containers vanish between the snapshot and the read: not worth a log line.
      if (!/not found/i.test((e as Error).message)) log(`review: ${c.name}: ${(e as Error).message}`);
    }
  });
  const known = db.prepare("SELECT fingerprint, headline, containers FROM findings WHERE status IN ('open','ongoing')").all() as { fingerprint: string; headline: string; containers: string | null }[];
  let found: RawFinding[] = [];
  // Chunk the evidence so a large fleet stays within the model's context.
  const chunks: string[] = [];
  let cur = "";
  // Ticket 3530 : container names per chunk, so a failed chunk only shields its own findings.
  const chunkNames: string[][] = [];
  let curNames: string[] = [];
  for (const e of evidence) {
    if (cur.length + e.length > Number(process.env["LLM_CHUNK_CHARS"] ?? 12_000)) (chunks.push(cur), chunkNames.push(curNames), (cur = ""), (curNames = []));
    cur += e + "\n\n";
    curNames.push(e.slice(3, e.indexOf("\n")));
  }
  if (cur) (chunks.push(cur), chunkNames.push(curNames));
  let failedChunks = 0;
  let lastError = "";
  const unreviewed = new Set<string>();
  for (const [ci, ch] of chunks.entries()) {
    let out: string;
    // Ticket 3530 : a failing review model (budget exhausted, 422/429, timeout) used to freeze every
    // status for days. Each chunk now falls back on LLM_SUMMARY_MODEL before being counted as failed.
    const ask = (model: string) =>
      chat(
      { ...llm, model },
      `You review 24 hours of Docker container warning/error logs and report only problems worth an operator's time. Answer in ${LANG_NAME[llm.language] ?? llm.language}. ` +
        `Return JSON {"findings":[{"key":string,"severity":"low"|"medium"|"high"|"critical","containers":[string],"headline":string,"why":string,"fix":string}]}. ` +
        `key: a stable kebab-case id for the underlying problem (reuse a known key when it is the same problem). ` +
        `Report a problem ONLY if the evidence shows it repeating (×2 or more) or a fatal/panic, AND it plausibly breaks or degrades the service (failed connections, auth failures, crashes, data errors, full disks). ` +
        `NEVER report: startup/configuration advisories (Redis vm.overcommit_memory, transparent huge pages, "no password set"), deprecation notices, single retries that recovered, debug chatter, or warnings a healthy service emits by design. ` +
        `When unsure, leave it out: an empty list is a good answer. Severity: critical = service down or data loss; high = a feature is broken for users; medium = degraded or failing in the background; low = worth a look. ` +
        `Write every headline, why and fix in the requested language, quoting the exact error text. ` +
        `Known open findings (reuse their key if still present): ${JSON.stringify(known.map((k) => ({ key: k.fingerprint, headline: k.headline })))}`,
      ch,
      true,
    );
    try {
      out = await ask(llm.model);
    } catch (e) {
      const first = (e as Error).message;
      if (llm.summaryModel && llm.summaryModel !== llm.model) {
        try {
          out = await ask(llm.summaryModel);
          log(`review: ${llm.model} failed (${first.slice(0, 120)}), chunk answered by ${llm.summaryModel}`);
        } catch (e2) {
          failedChunks++;
          for (const n of chunkNames[ci] ?? []) unreviewed.add(n);
          lastError = `${llm.model}: ${first.slice(0, 160)} / ${llm.summaryModel}: ${(e2 as Error).message.slice(0, 160)}`;
          log(`review: chunk failed: ${lastError}`);
          continue;
        }
      } else {
        // One slow or failed chunk must not lose the whole review.
        failedChunks++;
          for (const n of chunkNames[ci] ?? []) unreviewed.add(n);
        lastError = first.slice(0, 300);
        log(`review: chunk failed: ${first}`);
        continue;
      }
    }
    try {
      found = found.concat((JSON.parse(out) as { findings?: RawFinding[] }).findings ?? []);
    } catch {
      log("review: unparsable LLM answer, chunk skipped");
    }
  }
  const seenKeys = new Set<string>();
  const instanceId = [...clients.keys()][0] ?? "main";
  for (const f of found) {
    if (!f.key || !f.headline) continue;
    seenKeys.add(f.key);
    db.prepare(
      `INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline,why,fix)
       VALUES(?,?,?,?,?,?,'open',?,?,?,?)
       ON CONFLICT(fingerprint) DO UPDATE SET updated=excluded.updated,last_seen=excluded.last_seen,severity=excluded.severity,
         status=CASE WHEN findings.status='resolved' THEN 'open' ELSE 'ongoing' END, resolved_at=NULL,
         reopened=findings.reopened + CASE WHEN findings.status='resolved' THEN 1 ELSE 0 END,
         containers=excluded.containers,headline=excluded.headline,why=excluded.why,fix=excluded.fix`,
    ).run(now, now, now, instanceId, f.key, f.severity ?? "medium", JSON.stringify(f.containers ?? []), f.headline, f.why ?? null, f.fix ?? null);
  }
  let resolved = 0;
  // A failed chunk means some containers were not reviewed: THEIR findings are not "gone".
  // Ticket 3530 : the others still resolve (one failed chunk used to freeze every status). A finding
  // without a container list cannot be placed, so it waits for a complete review.
  for (const k of known) {
    const names = JSON.parse(k.containers ?? "[]") as string[];
    if (failedChunks && (!names.length || names.some((n) => unreviewed.has(n)))) continue;
    if (!seenKeys.has(k.fingerprint)) {
      db.prepare("UPDATE findings SET status='resolved', resolved_at=?, updated=? WHERE fingerprint=?").run(now, now, k.fingerprint);
      resolved++;
    }
  }
  // Ticket 3530 : remember whether the review was complete, so readers can tell frozen statuses apart.
  kvSet(db, "review:last_run", String(now));
  if (failedChunks) kvSet(db, "review:last_error", `${failedChunks}/${chunks.length} chunks failed — ${lastError}`);
  else {
    kvSet(db, "review:last_ok", String(now));
    kvSet(db, "review:last_error", "");
  }
  log(`review: ${evidence.length} containers with warnings, ${chunks.length} chunks (${failedChunks} failed), ${found.length} findings, ${resolved} resolved`);
  return { open: found.length, resolved };
}

/** Ticket 3530 : last complete review, and why the latest one was not complete (empty = it was). */
export function reviewHealth(db: Db): { lastOk: number; lastRun: number; lastError: string } {
  return { lastOk: Number(kvGet(db, "review:last_ok") ?? 0), lastRun: Number(kvGet(db, "review:last_run") ?? 0), lastError: kvGet(db, "review:last_error") ?? "" };
}

/** Dedicated prompt of « Ask about this » (ticket 4310): it starts the investigation itself, no manual input needed. */
function investigatePrompt(llm: Llm): string {
  return (
    `You investigate a Docker incident for the operator of a self-hosted Dozzle. Answer in ${LANG_NAME[llm.language] ?? llm.language}. ` +
    `The evidence below (logs, events, related alerts) was gathered for you: do not ask for it. Structure the answer in three short parts: ` +
    `1) What happened, quoting the exact error line. 2) Most likely cause, and how sure you are. 3) What to check or change first. ` +
    `If the evidence is not enough, say the cause is still unclear and name the missing piece. No filler.`
  );
}

/**
 * Rich « Ask about this »: LLM_MODEL first, LLM_SUMMARY_MODEL when it errors or returns nothing, then an explicit notice.
 * Never an empty answer. Every attempt is logged (`ask: model=… chars=…`).
 */
export async function investigate(
  llm: Llm,
  topic: string,
  evidence: string,
  question: string,
  log: (line: string) => void,
): Promise<{ ask?: string; notice?: string; model?: string }> {
  const models = [...new Set([llm.model, llm.summaryModel].filter(Boolean))];
  const user = `Topic:\n${topic}\n\nEvidence:\n${evidence.slice(0, 12_000)}\n\nQuestion: ${question.trim() || "Investigate: what happened, why, and what should I do?"}`;
  let lastError = "";
  for (const model of models) {
    const t0 = Date.now();
    try {
      const out = (await chat({ ...llm, model }, investigatePrompt(llm), user, false)).trim();
      log(`ask: model=${model} ms=${Date.now() - t0} chars=${out.length} rich=1`);
      if (out) return { ask: out, model };
      lastError = "empty";
    } catch (e) {
      lastError = (e as Error).message.slice(0, 120);
      log(`ask: model=${model} ms=${Date.now() - t0} error=${lastError} rich=1`);
    }
  }
  const fr = llm.language === "fr";
  return {
    notice: fr
      ? `Aucun modèle n'a répondu (${models.join(", ")} : ${lastError}). Réessayez dans un instant ou posez une question plus précise.`
      : `No model answered (${models.join(", ")}: ${lastError}). Try again in a moment or ask something more specific.`,
  };
}

/** A finding never shows without a suggested fix: generate it with the local fallback model when the review left it empty. */
export async function ensureFix(
  db: Db,
  llm: Llm,
  f: { id: number; headline: string; why?: string | null; fix?: string | null; containers: string },
  evidence: string,
  log: (line: string) => void,
): Promise<string> {
  if (f.fix && f.fix.trim()) return f.fix;
  try {
    const out = (
      await chat(
        { ...llm, model: llm.summaryModel },
        `You write the suggested fix of a Docker log finding, in ${LANG_NAME[llm.language] ?? llm.language}. One or two sentences, concrete (what to check, what to change), no filler.`,
        `Finding: ${f.headline}\nWhy: ${f.why ?? ""}\nContainers: ${f.containers}\nLogs:\n${evidence.slice(0, 4000)}`,
        false,
      )
    ).trim();
    if (out) {
      db.prepare("UPDATE findings SET fix=? WHERE id=? AND (fix IS NULL OR fix='')").run(out, f.id);
      log(`finding ${f.id}: fix generated by ${llm.summaryModel}`);
      return out;
    }
  } catch (e) {
    log(`finding ${f.id}: fix generation failed ${(e as Error).message.slice(0, 100)}`);
  }
  return "";
}
