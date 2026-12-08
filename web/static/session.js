/* homelab-sta-inc — identité de session (oidc_gate), ticket 1927.
 *
 *   <span data-session></span>      → « Frédéric · Se déconnecter »
 *   <script src="session.js" defer> (+ sa balise fermante)
 *
 * Lit /auth/me (oidc_gate). Une session de SECOURS (porte de secours, Authentik injoignable)
 * pose un bandeau en haut de page : un accès de secours qui ne se voit pas finit par
 * devenir l'accès normal. Sans oidc_gate (/auth/me en 404), ne fait rien.
 * Libellés par i18n.js s'il est chargé, FR sinon.
 */
(function () {
  function t(k, d) { return typeof window.t === 'function' ? window.t(k) : d; }
  function render(u) {
    var spots = document.querySelectorAll('[data-session]');
    for (var i = 0; i < spots.length; i++) {
      var s = spots[i];
      s.textContent = '';
      var n = document.createElement('span');
      n.textContent = u.name || u.email || '';
      var a = document.createElement('a');
      a.href = '/auth/logout';
      a.setAttribute('data-i18n', 'auth.logout');
      a.textContent = t('auth.logout', 'Se déconnecter');
      s.appendChild(n); s.appendChild(document.createTextNode(' · ')); s.appendChild(a);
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
