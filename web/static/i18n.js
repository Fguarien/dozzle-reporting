/* homelab-sta-inc — langue FR/EN (minimum du socle d'appli, ticket 1927).
 *
 * Généralisé depuis sitrep/frontend/i18n.js (même API, donc sitrep peut y passer sans
 * réécrire ses appels). À charger dans <head>, APRÈS theme.js, APRÈS le dictionnaire :
 *
 *   <script>window.I18N_DICT = { fr: {"titre":"Bonjour"}, en: {"titre":"Hello"} };</script>
 *   <script src="i18n.js" data-key="monapp"> (+ sa balise fermante — cf. theme.js)
 *   ...
 *   <h1 data-i18n="titre">Bonjour</h1>
 *   <input data-i18n-ph="recherche"> <button data-i18n-title="aide">?</button>
 *   <button id="langbtn" onclick="cycleLang()">FR</button>
 *
 * API : staT(cle, vars) [alias t(), écrasé par le CMP — ne pas l'utiliser après chargement] · applyI18n(racine) · getLang() · setLang(l) · onLang(cb) · cycleLang()
 * Interpolation `{n}`, pluriel par la clé `<cle>_plural` quand vars.n != 1.
 *
 * Langue initiale : choix mémorisé (clé `sta-lang:<data-key>`), sinon celle du navigateur
 * (fr* → fr, tout le reste → en), sinon fr. Elle pose `<html lang>` AVANT la peinture :
 * le CMP gdpr (pied de page légal + bannière Umami) lit cet attribut pour choisir sa langue.
 * Il ne le relit pas ensuite : au changement de langue, une page qui porte le CMP est
 * RECHARGÉE (sinon le pied de page reste dans l'ancienne langue, sans erreur).
 *
 * Le bouton de thème (theme.js) a des libellés FR figés : on les retraduit ici, sans
 * toucher theme.js (copié dans chaque app, sa dérive est sondée par theme-derive.py).
 */
(function () {
  var el = document.currentScript;
  var KEY = 'sta-lang:' + ((el && el.getAttribute('data-key')) || 'default');
  var BASE = {
    fr: { 'theme.auto': 'Auto', 'theme.light': 'Clair', 'theme.dark': 'Sombre', 'theme.label': 'Thème',
          'lang.label': 'Langue', 'lang.next': 'EN', 'auth.logout': 'Se déconnecter',
          'auth.breakglass': 'Session de secours — Authentik injoignable' },
    en: { 'theme.auto': 'Auto', 'theme.light': 'Light', 'theme.dark': 'Dark', 'theme.label': 'Theme',
          'lang.label': 'Language', 'lang.next': 'FR', 'auth.logout': 'Sign out',
          'auth.breakglass': 'Emergency session — Authentik unreachable' }
  };
  var APP = window.I18N_DICT || {};
  var DICT = { fr: {}, en: {} };
  for (var l in DICT) {
    var k;
    for (k in BASE[l]) DICT[l][k] = BASE[l][k];
    for (k in (APP[l] || {})) DICT[l][k] = APP[l][k];
  }
  var LANGS = ['fr', 'en'];

  function initial() {
    try { var s = localStorage.getItem(KEY); if (DICT[s]) return s; } catch (e) {}
    var n = ((navigator.languages && navigator.languages[0]) || navigator.language || 'fr').toLowerCase();
    return n.indexOf('fr') === 0 ? 'fr' : 'en';
  }

  var LANG = initial();
  var listeners = [];
  document.documentElement.setAttribute('lang', LANG);   // avant peinture

  // Anti-bascule (2026-12-03, matricule) : une page servie en FR et lue en EN était PEINTE en FR puis
  // traduite à DOMContentLoaded — à chaque changement de menu, le FR apparaissait puis passait en EN.
  // Langue du HTML servi : `data-page-lang` du <script>, sinon fr. Si elle diffère, le corps reste masqué
  // jusqu'à la traduction ; filet de 1,5 s : jamais de page blanche si la traduction échoue.
  var PAGE_LANG = (el && el.getAttribute('data-page-lang')) || 'fr';
  if (LANG !== PAGE_LANG && document.head) {
    var masque = document.createElement('style');
    masque.textContent = 'html.i18n-attente body{visibility:hidden}';
    document.head.appendChild(masque);
    document.documentElement.classList.add('i18n-attente');
    setTimeout(function () { document.documentElement.classList.remove('i18n-attente'); }, 1500);
  }

  function interp(s, v) {
    return v ? s.replace(/\{(\w+)\}/g, function (m, k) { return v[k] != null ? v[k] : m; }) : s;
  }

  // Référence INTERNE par fermeture, jamais `window.t` : cookieconsent.umd.js (CMP, chargé en
  // defer) commence par `var e,t;` au niveau global et ÉCRASE window.t (mesuré le 2026-11-09,
  // ticket QG). `window.staT` est l'alias stable à utiliser dans le code des applis.
  var T = function (key, vars) {
    var d = DICT[LANG];
    if (vars && typeof vars.n === 'number' && vars.n !== 1 && d[key + '_plural'] != null) {
      return interp(d[key + '_plural'], vars);
    }
    var s = d[key] != null ? d[key] : (DICT.fr[key] != null ? DICT.fr[key] : key);
    return interp(s, vars);
  };
  window.t = T;
  window.staT = T;
  window.getLang = function () { return LANG; };

  function relabelTheme() {
    var mode = document.documentElement.getAttribute('data-theme') || 'auto';
    var bs = document.querySelectorAll('#themebtn, [data-themebtn]');
    for (var i = 0; i < bs.length; i++) {
      bs[i].textContent = T('theme.' + mode);
      bs[i].setAttribute('aria-label', T('theme.label') + ' : ' + T('theme.' + mode));
    }
  }

  window.applyI18n = function (root) {
    root = root || document;
    var q = function (sel, fn) { var n = root.querySelectorAll(sel); for (var i = 0; i < n.length; i++) fn(n[i]); };
    q('[data-i18n]', function (e) { e.textContent = T(e.getAttribute('data-i18n')); });
    q('[data-i18n-ph]', function (e) { e.setAttribute('placeholder', T(e.getAttribute('data-i18n-ph'))); });
    q('[data-i18n-title]', function (e) {
      var v = T(e.getAttribute('data-i18n-title'));
      e.setAttribute('title', v); e.setAttribute('aria-label', v);
    });
    q('#langbtn, [data-langbtn]', function (e) {
      e.textContent = LANG.toUpperCase();
      e.setAttribute('aria-label', T('lang.label') + ' : ' + LANG.toUpperCase() + ' → ' + T('lang.next'));
    });
    relabelTheme();
  };

  window.onLang = function (cb) { listeners.push(cb); };

  window.setLang = function (l) {
    if (!DICT[l] || l === LANG) return;
    try { localStorage.setItem(KEY, l); } catch (e) {}
    if (window.CMP_SITE) { location.reload(); return; }   // cf. en-tête : le CMP ne relit pas lang
    LANG = l;
    document.documentElement.setAttribute('lang', l);
    window.applyI18n(document);
    for (var i = 0; i < listeners.length; i++) { try { listeners[i](l); } catch (e) {} }
  };

  window.cycleLang = function () {
    window.setLang(LANGS[(LANGS.indexOf(LANG) + 1) % LANGS.length]);
  };

  // theme.js remet ses libellés FR à chaque bascule : on repasse derrière lui.
  var origCycle = window.cycleTheme;
  if (typeof origCycle === 'function') {
    window.cycleTheme = function () { origCycle(); relabelTheme(); };
  }

  document.addEventListener('DOMContentLoaded', function () {
    try { window.applyI18n(document); } finally { document.documentElement.classList.remove('i18n-attente'); }
  });
})();
