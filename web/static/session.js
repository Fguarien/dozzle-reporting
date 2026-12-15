/* homelab-sta-inc — identité de session (oidc_gate), ticket 1927.
 *
 *   <span data-session></span>      → « Frédéric · Se déconnecter »
 *   <script src="session.js" defer> (+ sa balise fermante)
 *
 * Lit /auth/me (oidc_gate). Une session de SECOURS (porte de secours, Authentik injoignable)
 * pose un bandeau en haut de page : un accès de secours qui ne se voit pas finit par
 * devenir l'accès normal. Sans oidc_gate (/auth/me en 404), ne fait rien.
 * Libellés par i18n.js s'il est chargé, FR sinon.
 *
 * Session expirée (2026-12-11) : oidc_gate tient 8 h sans refresh. Passé ce délai, une /api/
 * relue en arrière-plan rend 401 alors qu'une navigation repasserait par Authentik (encore
 * ouvert) et rouvrirait la session sans rien demander. On enveloppe donc fetch : GET même
 * origine, hors /auth/, réponse 401 (ou redirection opaque) → navigation vers
 * /auth/login?next=<vue courante>. Jamais sur POST/PUT/DELETE (on perdrait une saisie).
 * Une tentative par minute au plus : au-delà, la réponse passe telle quelle (pas de boucle).
 */
(function () {
  if (window.fetch && !window.fetch.__staSession) {
    var fetch0 = window.fetch;
    var relogin = function () {
      var k = 'sta.relogin', t0 = 0;
      try { t0 = +sessionStorage.getItem(k) || 0; } catch (e) {}
      if (Date.now() - t0 < 60 * 1000) return false;
      try { sessionStorage.setItem(k, String(Date.now())); } catch (e) {}
      location.assign('/auth/login?next=' + encodeURIComponent(location.pathname + location.search + location.hash));
      return true;
    };
    var enveloppe = function (input, init) {
      var p = fetch0.apply(this, arguments);
      var meth = ((init && init.method) || (input && input.method) || 'GET').toUpperCase();
      var url;
      try { url = new URL(typeof input === 'string' ? input : (input && input.url) || String(input), location.href); } catch (e) { return p; }
      if (meth !== 'GET' || url.origin !== location.origin || url.pathname.indexOf('/auth/') === 0) return p;
      return p.then(function (r) {
        if ((r.status === 401 || r.type === 'opaqueredirect') && relogin()) return new Promise(function () {});
        return r;
      });
    };
    enveloppe.__staSession = true;
    window.fetch = enveloppe;
    window.staRelogin = relogin;
  }
  // staT, JAMAIS window.t : cookieconsent.umd.js (CMP gdpr) publie son propre `t` global, qui
  // jette sur une chaîne (« Cannot create property 'acceptCategory' on string »). Avec window.t,
  // render() s'arrêtait après avoir vidé le badge : « utilisateur · Se déconnecter » n'apparaissait
  // sur AUCUNE appli portant le CMP. Mesuré le 2026-12-14 (steno, grab), ticket 4914.
  function t(k, d) {
    try { return typeof window.staT === 'function' ? window.staT(k) : d; } catch (e) { return d; }
  }
  function render(u) {
    var spots = document.querySelectorAll('[data-session]');
    for (var i = 0; i < spots.length; i++) {
      var s = spots[i];
      s.textContent = '';
      var n = document.createElement('span');
      n.className = 'sta-user-name';          // la coquille le masque sur mobile, le lien reste
      n.textContent = (u.name || u.email || '') + ' · ';
      var a = document.createElement('a');
      a.href = '/auth/logout';
      a.setAttribute('data-i18n', 'auth.logout');
      a.textContent = t('auth.logout', 'Se déconnecter');
      s.appendChild(n); s.appendChild(a);
    }
    if (u.breakglass && !document.getElementById('sta-breakglass')) {
      var b = document.createElement('div');
      b.id = 'sta-breakglass';
      b.setAttribute('role', 'alert');
      b.setAttribute('data-i18n', 'auth.breakglass');
      b.textContent = t('auth.breakglass', 'Session de secours — Authentik injoignable');
      b.style.cssText = 'background:var(--bad,#b42318);color:#fff;padding:6px 12px;text-align:center;font-weight:600';
      document.body.insertBefore(b, document.body.firstChild);
    }
  }
  fetch('/auth/me', { credentials: 'same-origin' })
    .then(function (r) { return r.ok ? r.json() : null; })
    .then(function (u) { if (u) render(u); })
    .catch(function () {});
})();
