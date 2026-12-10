//! Page `integrations` (`integrationsPage` de `ui.ts`, trois onglets) et ses actions POST (`index.ts`) : jeton MCP frappé ou révoqué, sourdine globale.
//! Écart 51 : le jeton est tiré de `/dev/urandom` (32 octets), comme `randomBytes(32)` ; il est ALÉATOIRE. L'oracle ne compare donc jamais la page qui
//! l'affiche une fois : masque nommé `JETON_MCP` (`oracle.rs`, `banc-capture u5`), voir `docs/recapture-oracle.md`.

use super::alertes::nombre_js;
use super::texte::{fmt_complet, ico};
use super::{gabarit, layout, ent, txt, Env, Page};
use crate::http::Reponse;
use crate::jsjson::J;
use crate::notify::mute;
use crate::store::{kv_get, kv_set, Val};

/// Familles d'outils, dans l'ordre de l'ancien (`TOOL_FAMILIES`) : la PREMIÈRE qui reconnaît le nom l'emporte.
const FAMILLES: [&str; 6] = ["famHistory", "famMetrics", "famRpc", "famMute", "famLogs", "famOther"];

fn famille_de(nom: &str) -> &'static str {
    if nom.starts_with("history_") {
        FAMILLES[0]
    } else if nom.starts_with("metrics_") {
        FAMILLES[1]
    } else if nom.starts_with("rpc_") {
        FAMILLES[2]
    } else if nom.contains("mute") || nom.contains("finding") {
        FAMILLES[3]
    } else if nom.contains("logs") {
        FAMILLES[4]
    } else {
        FAMILLES[5]
    }
}

/// Le `type` affiché d'un paramètre (`listToolDefs` de `index.ts`).
fn type_param(p: &J) -> String {
    if let Some(J::Arr(v)) = p.get("enum") {
        return v.iter().map(J::en_chaine).collect::<Vec<_>>().join(" | ");
    }
    match p.get("type") {
        Some(J::Str(t)) if t == "array" => {
            let items = p.get("items").and_then(|i| i.get("type")).map(J::en_chaine).filter(|t| !t.is_empty());
            format!("{}[]", items.unwrap_or_else(|| "any".into()))
        }
        Some(J::Arr(v)) => v.iter().map(J::en_chaine).collect::<Vec<_>>().join(" | "),
        Some(t) => t.en_chaine(),
        None => "any".into(),
    }
}

/// `toolCatalog` : tous les outils du serveur, groupés par famille, avec leurs paramètres typés.
fn catalogue_outils(p: &Page) -> String {
    let outils = crate::mcp::defs::catalogue();
    let defs: Vec<J> = outils.iter().map(|o| o.en_json()).collect();
    let mut lignes = String::new();
    for fam in FAMILLES {
        let dans: Vec<&J> = defs.iter().filter(|d| famille_de(d.get("name").and_then(J::as_str).unwrap_or("")) == fam).collect();
        if dans.is_empty() {
            continue;
        }
        let mut rows = String::new();
        for d in &dans {
            let nom = d.get("name").and_then(J::as_str).unwrap_or("");
            let schema = d.get("inputSchema");
            let requis: Vec<&str> = match schema.and_then(|s| s.get("required")) {
                Some(J::Arr(v)) => v.iter().filter_map(J::as_str).collect(),
                _ => vec![],
            };
            let params: Vec<(String, &J)> = match schema.and_then(|s| s.get("properties")) {
                Some(J::Obj(o)) => o.iter().map(|(k, v)| (k.clone(), v)).collect(),
                _ => vec![],
            };
            let params_html = if params.is_empty() {
                gabarit("integ_outil_sans", &[("aucun", &p.t("toolNoParams"))])
            } else {
                let l: String = params
                    .iter()
                    .map(|(n, pr)| {
                        let r = requis.contains(&n.as_str());
                        gabarit(
                            "integ_param",
                            &[
                                ("nom", n),
                                ("type", &type_param(pr)),
                                ("cls", if r { "err" } else { "q" }),
                                ("etat", &p.t(if r { "toolRequired" } else { "toolOptional" })),
                                ("description", &crate::jsjson::chaine_ou_vide(pr.get("description"))),
                            ],
                        )
                    })
                    .collect();
                gabarit("integ_outil_params", &[("titre", &p.t("toolParams")), ("lignes_html", &l)])
            };
            let live = if nom.starts_with("rpc_") { gabarit("integ_outil_live", &[]) } else { String::new() };
            rows.push_str(&gabarit(
                "integ_outil",
                &[("nom", nom), ("live_html", &live), ("description", d.get("description").and_then(J::as_str).unwrap_or("")), ("params_html", &params_html)],
            ));
        }
        lignes.push_str(&gabarit("integ_outil_famille", &[("famille", &p.t(fam)), ("n", &dans.len().to_string()), ("outils_html", &rows)]));
    }
    gabarit("integ_outils", &[("titre", &p.t("availableToolsTitle")), ("n", &defs.len().to_string()), ("lignes_html", &lignes)])
}

pub fn page(p: &Page) -> String {
    let b = p.base();
    let tab = p.q("tab").unwrap_or("notifications");
    let when = |ms: i64| fmt_complet(p.lang, p.fz, ms, false);
    // Les messages « flash » sont lus puis effacés dès qu'on ouvre la page, quel que soit l'onglet.
    let frais = kv_get(p.db, "token:flash").ok().flatten().filter(|v| !v.is_empty());
    let erreur = kv_get(p.db, "token:err").ok().flatten().filter(|v| !v.is_empty());
    if frais.is_some() {
        let _ = p.db.requete("DELETE FROM kv WHERE k='token:flash'", &[]);
    }
    if erreur.is_some() {
        let _ = p.db.requete("DELETE FROM kv WHERE k='token:err'", &[]);
    }
    let corps = match tab {
        "mcp" => {
            let jetons = p.lignes("SELECT id,name,prefix,created,last_used,calls,revoked FROM api_tokens ORDER BY created DESC", &[]);
            let jetons: Vec<&Vec<Val>> = jetons.iter().filter(|t| ent(&t[6]) == 0).collect();
            let lignes: String = jetons
                .iter()
                .map(|t| {
                    let dernier = match ent(&t[4]) {
                        0 => "—".to_string(),
                        ms => when(ms),
                    };
                    gabarit(
                        "integ_jeton_ligne",
                        &[
                            ("nom", &txt(&t[1])),
                            ("prefixe", &txt(&t[2])),
                            ("appels", &txt(&t[5])),
                            ("dernier", &dernier),
                            ("cree", &when(ent(&t[3]))),
                            ("base_html", b),
                            ("id", &txt(&t[0])),
                            ("revoquer", &p.t("revoke")),
                        ],
                    )
                })
                .collect();
            let lignes = if lignes.is_empty() { gabarit("integ_jeton_aucun", &[]) } else { lignes };
            let appels: String = p
                .lignes("SELECT ts, token_name, tool, ms FROM mcp_calls ORDER BY ts DESC LIMIT 15", &[])
                .iter()
                .map(|c| gabarit("integ_appel_ligne", &[("quand", &when(ent(&c[0]))), ("jeton", &txt(&c[1])), ("outil", &txt(&c[2])), ("ms", &txt(&c[3]))]))
                .collect();
            let appels = if appels.is_empty() { gabarit("integ_appel_aucun", &[("aucun", &p.t("noCalls"))]) } else { appels };
            let litellm = p.cfg.litellm_mcp_url.as_deref().map_or_else(String::new, |u| gabarit("integ_litellm", &[("url", u)]));
            let url = p.cfg.mcp_advertise_url.clone().unwrap_or_else(|| p.t("mcpMissing"));
            gabarit(
                "integ_mcp",
                &[
                    ("serveur", &p.t("mcpServer")),
                    ("url", &url),
                    ("litellm_html", &litellm),
                    ("litellm_note", &p.t("litellmNote")),
                    ("creer", &p.t("createToken")),
                    ("base_html", b),
                    ("nom_jeton", &p.t("tokenName")),
                    ("erreur_html", &erreur.as_deref().map_or_else(String::new, |e| gabarit("integ_jeton_erreur", &[("texte", e)]))),
                    ("frais_html", &frais.as_deref().map_or_else(String::new, |s| gabarit("integ_jeton_frais", &[("secret", s), ("une_fois", &p.t("tokenOnce"))]))),
                    ("apps", &p.t("connectedApps")),
                    ("n", &jetons.len().to_string()),
                    ("dernier", &p.t("lastUsed")),
                    ("cree", &p.t("created")),
                    ("lignes_html", &lignes),
                    ("appels", &p.t("callsRecent")),
                    ("quand", &p.t("when")),
                    ("appels_html", &appels),
                    ("installation", &p.t("setupTitle")),
                    ("s1", &p.t("setup1")),
                    ("s2", &p.t("setup2")),
                    ("s3", &p.t("setup3")),
                    ("outils_html", &catalogue_outils(p)),
                ],
            )
        }
        "chat" => {
            if p.cfg.hub_configured {
                let canal = p.cfg.notify_channel.clone().unwrap_or_else(|| "general".into());
                let cartes: String = ["Discord", "Telegram", "Zulip"]
                    .iter()
                    .map(|n| gabarit("integ_chat_carte", &[("ico_html", &ico("message", "")), ("nom", n), ("connecte", &p.t("chatConnected"))]))
                    .collect();
                gabarit("integ_chat_via", &[("cartes_html", &cartes), ("via", &p.tv("chatVia", &[("channel", canal)]))])
            } else {
                gabarit("integ_chat_sans", &[("ico_html", &ico("message", "")), ("aucun", &p.t("noChat")), ("intro", &p.t("chatIntro"))])
            }
        }
        _ => {
            let jusqu_a = mute::mute_until(p.db).unwrap_or(0.0);
            let mute_html = if jusqu_a > p.now as f64 {
                gabarit(
                    "integ_mute_actif",
                    &[
                        ("ico_html", &ico("bell", "")),
                        ("titre", &p.t("muteNotif")),
                        ("aide", &p.t("muteHint")),
                        ("jusqua", &p.tv("mutedUntil", &[("when", when(jusqu_a as i64))])),
                        ("base_html", b),
                        ("bouton", &p.t("unmute")),
                    ],
                )
            } else {
                gabarit(
                    "integ_mute_choix",
                    &[
                        ("ico_html", &ico("bell", "")),
                        ("titre", &p.t("muteNotif")),
                        ("aide", &p.t("muteHint")),
                        ("base_html", b),
                        ("h1", &p.t("mute1h")),
                        ("h8", &p.t("mute8h")),
                        ("demain", &p.t("muteTomorrow")),
                        ("semaine", &p.t("muteWeek")),
                    ],
                )
            };
            let courriel_pose = p.cfg.smtp.is_some() && p.cfg.notify_email.is_some();
            let etiquette = match (&p.cfg.notify_email, courriel_pose) {
                (Some(m), true) => m.clone(),
                _ => p.t("emailMissing"),
            };
            gabarit(
                "integ_notif",
                &[
                    ("mute_html", &mute_html),
                    ("ico_mail_html", &ico("mail", "")),
                    ("canaux", &p.t("notifChannels")),
                    ("courriel", &etiquette),
                    ("courriel_aide", &p.t("emailNotif")),
                    ("primaire", &p.t("primary")),
                    ("on_html", if courriel_pose { "<span class=\"chip ok\">ON</span>" } else { "" }),
                    ("rapport", &p.t("dailyReportLine")),
                ],
            )
        }
    };
    let onglet = |t: &str| if tab == t { "on" } else { "" };
    let page = gabarit(
        "integ_page",
        &[
            ("ico_puzzle_html", &ico("puzzle", "")),
            ("titre", &p.t("integrations")),
            ("intro", &p.t("integrationsIntro")),
            ("on_notif", onglet("notifications")),
            ("base_html", b),
            ("ico_bell_html", &ico("bell", "")),
            ("notifications", &p.t("notifications")),
            ("on_chat", onglet("chat")),
            ("ico_message_html", &ico("message", "")),
            ("chat", &p.t("chat")),
            ("on_mcp", onglet("mcp")),
            ("ico_plug_html", &ico("plug", "")),
            ("mcp", &p.t("mcp")),
            ("corps_html", &corps),
        ],
    );
    layout(p, "/integrations", &p.t("integrations"), &page)
}

/// `base64url` sans bourrage (`Buffer#toString("base64url")`).
fn base64url(o: &[u8]) -> String {
    crate::notify::smtp::base64(o).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

/// `createToken` : valide le nom (`trim`, 40 premières unités UTF-16, `^[\w .@+-]{1,40}$`), tire 32 octets, ne garde que le hachage.
/// Rend le secret (montré une fois). Un nom invalide : `invalid token name`.
pub fn creer_jeton(db: &crate::store::Db, nom: &str, now: i64) -> Result<String, String> {
    let rogne = crate::alerts::rogne_js(nom);
    let unites: Vec<u16> = rogne.encode_utf16().take(40).collect();
    let net = String::from_utf16(&unites).map_err(|_| "invalid token name".to_string())?;
    if net.is_empty() || !net.bytes().all(|c| c.is_ascii_alphanumeric() || b"_ .@+-".contains(&c)) {
        return Err("invalid token name".into());
    }
    let mut hasard = [0u8; 32];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?, &mut hasard).map_err(|e| e.to_string())?;
    let secret = format!("dz_{}", base64url(&hasard));
    let prefixe: String = secret.chars().take(11).collect();
    db.requete(
        "INSERT INTO api_tokens(name,prefix,hash,created,calls,revoked) VALUES(?,?,?,?,0,0)",
        &[Val::Text(net), Val::Text(prefixe), Val::Text(crate::sha256::hex(secret.as_bytes())), Val::Int(now)],
    )?;
    Ok(secret)
}

/// POST `/integrations` : `create_token`, `revoke_token`, `mute_for`, `unmute`. `None` : l'action n'est pas de cette page (l'ancien poursuit alors le routage).
pub fn poster(env: &Env, action: &str, form: &[(String, String)]) -> Option<Reponse> {
    let champ = |k: &str| form.iter().find(|(c, _)| c == k).map_or("", |(_, v)| v.as_str());
    let base = env.cfg.base_path.as_str();
    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    let vers_mcp = || super::actions::voir_autre(&format!("{base}/integrations?tab=mcp"));
    let vers_page = || super::actions::voir_autre(&format!("{base}/integrations"));
    match action {
        "create_token" => {
            match creer_jeton(&db, champ("name"), env.now) {
                Ok(secret) => {
                    let _ = kv_set(&db, "token:flash", &secret);
                }
                Err(e) => {
                    let court = String::from_utf16_lossy(&e.encode_utf16().take(120).collect::<Vec<u16>>());
                    let _ = kv_set(&db, "token:err", &court);
                }
            }
            Some(vers_mcp())
        }
        "revoke_token" => {
            let n = nombre_js(champ("id"));
            if n.is_finite() && n.fract() == 0.0 && n > 0.0 {
                let id = if n < 9.0e18 { Val::Int(n as i64) } else { Val::Real(n) };
                let _ = db.requete("UPDATE api_tokens SET revoked=1 WHERE id=?", &[id]);
            }
            Some(vers_mcp())
        }
        "mute_for" => {
            if let Ok(fin) = mute::mute_deadline(champ("for"), env.now, env.fz) {
                let _ = mute::set_mute_until(&db, fin);
            }
            Some(vers_page())
        }
        "unmute" => {
            let _ = mute::clear_mute(&db);
            Some(vers_page())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::open_db;

    fn db() -> crate::store::Db {
        open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn un_jeton_est_frappe_et_seul_le_hachage_reste() {
        let d = db();
        let s = creer_jeton(&d, "  Claude Code ", 1_000).unwrap_or_else(|e| panic!("{e}"));
        assert!(s.starts_with("dz_") && s.len() == 3 + 43, "{s}");
        assert!(s[3..].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
        let l = d.requete("SELECT name,prefix,hash,created,calls,revoked FROM api_tokens", &[]).unwrap_or_default();
        assert_eq!(l.len(), 1);
        assert_eq!((txt(&l[0][0]), txt(&l[0][1]), txt(&l[0][2])), ("Claude Code".to_string(), s[..11].to_string(), crate::sha256::hex(s.as_bytes())));
        assert_eq!((ent(&l[0][3]), ent(&l[0][4]), ent(&l[0][5])), (1_000, 0, 0));
        let autre = creer_jeton(&d, "x", 1).unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(s, autre, "deux jetons ne se ressemblent pas");
    }

    #[test]
    fn noms_refuses_et_noms_rognes_comme_l_ancien() {
        let d = db();
        for mauvais in ["", "   ", "a/b", "é", "a\nb", "x;y"] {
            assert_eq!(creer_jeton(&d, mauvais, 1), Err("invalid token name".into()), "{mauvais:?}");
        }
        // Rogné à 40 unités AVANT le test : un nom plus long dont le début est valide passe.
        let long = format!("{}é", "a".repeat(40));
        assert!(creer_jeton(&d, &long, 1).is_ok());
        let l = d.requete("SELECT name FROM api_tokens", &[]).unwrap_or_default();
        assert_eq!(txt(&l[0][0]), "a".repeat(40));
        assert!(creer_jeton(&d, &format!("{}é", "a".repeat(39)), 1).is_err());
        assert_eq!(d.requete("SELECT count(*) FROM api_tokens", &[]).unwrap_or_default()[0][0], Val::Int(1));
    }

    #[test]
    fn familles_et_types_de_parametres() {
        assert_eq!(famille_de("history_get_events"), "famHistory");
        assert_eq!(famille_de("rpc_find_containers"), "famRpc");
        assert_eq!(famille_de("mute_alert"), "famMute");
        assert_eq!(famille_de("get_findings"), "famMute");
        assert_eq!(famille_de("search_logs"), "famLogs");
        assert_eq!(famille_de("autre"), "famOther");
        let j = crate::jsjson::lire(r#"{"type":"array","items":{"type":"string"}}"#).unwrap_or(J::Null);
        assert_eq!(type_param(&j), "string[]");
        let j = crate::jsjson::lire(r#"{"type":"string","enum":["a","b"]}"#).unwrap_or(J::Null);
        assert_eq!(type_param(&j), "a | b");
        let j = crate::jsjson::lire(r#"{"type":["string","null"]}"#).unwrap_or(J::Null);
        assert_eq!(type_param(&j), "string | null");
        assert_eq!(type_param(&J::Obj(vec![])), "any");
    }

    /// Branches que l'oracle n'atteint pas (l'ancien tourne SANS réglage de courriel, de hub ni d'URL MCP) : écart 52, test de spécification
    /// — il ne vaut que ce que dit la lecture de `integrationsPage`.
    #[test]
    fn reglages_poses_et_jeton_montre_une_fois() {
        use super::super::{servir, Logos};
        use crate::http::Requete;
        let env_cfg = |k: &str| {
            [("DOZZLE_URL", "http://d"), ("SMTP_HOST", "smtp"), ("SMTP_FROM", "a@b"), ("NOTIFY_EMAIL", "ops@example.org"), ("MCP_ADVERTISE_URL", "http://10.0.0.1:8095/reporting/mcp"), ("LITELLM_MCP_URL", "http://litellm/mcp/x"), ("NOTIFY_URL", "http://hub/z"), ("NOTIFY_CHANNEL", "ops")]
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        };
        let c = crate::config::Config::depuis(&env_cfg).unwrap_or_else(|e| panic!("{e}"));
        let e = crate::webhook::Etat { db: std::sync::Mutex::new(open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))), secret: None, instance: "main".into(), options: crate::alerts::Options::default(), envoi: Box::new(|_| {}) };
        let fz = crate::tz::Fuseau::utc();
        let env = Env { cfg: &c, etat: &e, fz: &fz, logos: &Logos::new(), now: 1_000, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let aller = |methode: &str, chemin: &str, requete: &str, corps: &str| {
            let r = Requete { methode: methode.into(), chemin: chemin.into(), requete: requete.into(), entetes: vec![], corps: corps.as_bytes().to_vec() };
            let rep = servir(&env, &r).unwrap_or_else(|| panic!("hors interface"));
            (rep.code, String::from_utf8_lossy(&rep.corps).to_string())
        };
        let (_, notif) = aller("GET", "/reporting/integrations", "", "");
        assert!(notif.contains("<b>ops@example.org</b>") && notif.contains(r#"<span class="chip ok">ON</span>"#), "courriel posé");
        let (_, chat) = aller("GET", "/reporting/integrations", "tab=chat", "");
        assert!(chat.contains("<b>Zulip</b>") && chat.contains("channel ops"), "hub posé : trois cartes et le canal");
        let (code, _) = aller("POST", "/reporting/integrations", "", "action=create_token&name=Claude+Code");
        assert_eq!(code, 303);
        let (_, mcp) = aller("GET", "/reporting/integrations", "tab=mcp", "");
        assert!(mcp.contains("<pre>http://10.0.0.1:8095/reporting/mcp</pre>") && mcp.contains("LiteLLM · http://litellm/mcp/x"));
        let masque = super::super::oracle::masque_jeton(&mcp);
        assert!(masque.contains(r#"<div class="notice secret"><JETON_MCP><div class="muted">"#), "le jeton est montré une fois : {masque}");
        assert!(masque.contains("Claude Code <span class=\"muted\"><PREFIXE_JETON_MCP>…</span>"));
        let (_, encore) = aller("GET", "/reporting/integrations", "tab=mcp", "");
        assert!(!encore.contains("notice secret"), "puis plus jamais");
        assert!(encore.contains("Claude Code"), "mais le jeton reste listé");
    }
}
