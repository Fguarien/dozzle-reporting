/* homelab-sta-inc — bascule de thème tri-état : Auto / Clair / Sombre.
 *
 * À charger dans <head>, AVANT le premier rendu : l'attribut data-theme doit
 * être posé avant que le navigateur peigne, sinon une page choisie « claire »
 * clignote en sombre au chargement.
 *
 *   <script src="theme.js" data-key="sitrep">  (+ sa balise fermante)
 *
 * La balise fermante n'est PAS ecrite ici, et ce n'est pas une coquetterie :
 * ce fichier est parfois INLINE dans un <script> par les generateurs du parc,
 * et un "</scr"+"ipt>" litteral, meme en commentaire, ferme la balise qui le
 * porte. Le reste du fichier s'affiche alors comme du texte en haut de page.
 * Mesure le 2026-09-02 sur ticket-reconciler. Les inlineurs echappent aussi
 * `</` par prudence — les deux defenses, parce que la seconde s'oublie.
 *   ...
 *   <button id="themebtn" onclick="cycleTheme()">Auto</button>
 *
 * data-key isole le réglage par application : chaque page se souvient du sien.
 * Sans data-key, la clé vaut "sta-theme".
 *
 * Auto = AUCUN attribut data-theme. Le CSS suit alors prefers-color-scheme.
 * Ne jamais écrire data-theme="auto" : le sélecteur :not([data-theme="light"])
 * marcherait encore, mais [data-theme="dark"] ne prendrait plus la main.
 */
(function () {
  var el = document.currentScript;
  var KEY = 'sta-theme:' + ((el && el.getAttribute('data-key')) || 'default');
  // Libelles. Le defaut est francais — la majorite du parc l'est — mais les
  // pages publiques existent en EN et NL : sans surcharge, un clic y affichait
  // « Clair » sur une page anglaise, aria-label compris. Mesure le 2026-09-02
  // sur les pages RGPD. « Auto » est identique dans les trois langues, donc
  // l'ETAT INITIAL avait l'air correct — le defaut ne se voyait qu'apres le
  // premier clic, ce qui est la meilleure facon de ne jamais etre remarque.
  //
  //   <script src="theme.js" data-key="gdpr-en"
  //           data-labels='{"auto":"Auto","light":"Light","dark":"Dark"}'>
  var LABEL = { auto: 'Auto', light: 'Clair', dark: 'Sombre' };
  try {
    var raw = el && el.getAttribute('data-labels');
    if (raw) {
      var over = JSON.parse(raw);
      for (var m in LABEL) { if (over[m]) LABEL[m] = String(over[m]); }
    }
  } catch (e) {}   // JSON casse : on garde le francais plutot que de tout perdre

  function stored() {
    try {
      var v = localStorage.getItem(KEY);
      return (v === 'dark' || v === 'light') ? v : 'auto';
    } catch (e) { return 'auto'; }   // navigation privée, cookies bloqués
  }

  function apply(mode) {
    var d = document.documentElement;
    if (mode === 'auto') d.removeAttribute('data-theme');
    else d.setAttribute('data-theme', mode);
    try {
      mode === 'auto' ? localStorage.removeItem(KEY) : localStorage.setItem(KEY, mode);
    } catch (e) {}
    // Une page peut porter PLUSIEURS boutons — sitrep en a deux, un dans la
    // barre latérale et un dans l'entête. Un id ne se duplique pas : le second
    // se marque data-themebtn, et les deux affichent le même mot.
    var bs = document.querySelectorAll('#themebtn, [data-themebtn]');
    for (var i = 0; i < bs.length; i++) {
      bs[i].textContent = LABEL[mode];
      bs[i].setAttribute('aria-label', 'Thème : ' + LABEL[mode] + '. Changer.');
    }
  }

  apply(stored());                      // avant peinture

  window.cycleTheme = function () {
    var cur = document.documentElement.getAttribute('data-theme') || 'auto';
    apply(cur === 'auto' ? 'light' : (cur === 'light' ? 'dark' : 'auto'));
  };
  window.currentTheme = stored;

  // Le bouton n'existe pas encore quand ce script tourne dans <head> :
  // reposer le libellé une fois le DOM prêt.
  document.addEventListener('DOMContentLoaded', function () { apply(stored()); });
})();
