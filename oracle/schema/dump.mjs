import { openDb } from "/app/dist/store/db.js";
const db = openDb("/tmp/oracle-schema.db");
const rows = db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name").all();
for (const r of rows) console.log(["M", r.type, r.name, r.tbl_name, (r.sql ?? "").replace(/\s+/g, " ")].join("\t"));
for (const r of rows.filter((x) => x.type === "table")) {
  for (const c of db.prepare(`PRAGMA table_info(${r.name})`).all()) console.log(["C", r.name, c.cid, c.name, c.type, c.notnull, c.dflt_value, c.pk].join("\t"));
}
console.log(["P", db.prepare("PRAGMA journal_mode").get().journal_mode].join("\t"));
