# Extensions U7 : spécification (ticket 4216)

Ces extensions remplacent Dozzle Cloud (résilié par Fred). Matrice de parité : `10-stacks/dozzle-reporting/parite-cloud-dozzle.md` du vault. Principe : AUCUNE page de
l'ancien ne change d'un octet (l'oracle U5, 261 cas, reste identique) ; une extension est une route NOUVELLE `/ext/...`, ou une option désarmée par défaut. Écart 62 :
textes FR et EN seulement (les cinq autres langues retombent sur l'anglais), liens de menu posés à la bascule (U8).

## Ligne 45 : « toujours en cours » à part, « revenu après correction » — `GET /ext/ongoing`
Constats ouverts (`status IN ('open','ongoing')`, non ignorés). `reopened > 0` : section « Revenus après correction ». Sinon ouverts depuis 24 h ou plus (`now - created >= 24 h`) :
section « Toujours en cours », avec la durée. Moins de 24 h : dans aucune des deux listes. Tests : `classer_constat` aux bornes (24 h pile, 1 ms de moins), page.

## Ligne 44 : carte « qu'est-ce qui a changé » — `GET /ext/changes?around=<ms>&minutes=<1..1440>`
Fenêtre `[around - minutes, around]` (défaut : maintenant, 60 min ; `minutes` hors 1..1440 : 60). Lignes de `changes` (conteneur, genre, `avant → après` ou détail) et d'`events`
(conteneur, nom, niveau), triées par instant puis par texte, chacune précédée de l'heure locale. Tests : ordre, bornes de fenêtre, réglage, valeur hors plage.

## Ligne 43 : pastille d'état d'un conteneur — `GET /ext/containers`
`running` : `up <durée depuis le dernier événement start, sinon first_seen>`, plus `N redémarrage(s)` = nombre d'événements `die` des 7 derniers jours, plus `OOM` si un
événement `oom` date de moins de 7 jours. Autre état : `OOM` s'il y a eu un `oom` récent, sinon `exited (<exitCode du dernier die>)` (`?` sans code). Durée : jours, sinon heures, sinon minutes.

## Ligne 20 : récurrence datée — `GET /ext/recurrence`
Par empreinte d'alerte envoyée (30 jours) : au moins 3 occurrences sur au moins 3 jours LOCAUX distincts, heures locales à 2 h au plus d'écart (sans passage de minuit). Même jour de
semaine partout : « tous les dimanches vers 03 h · normal » ; sinon « tous les jours vers 10 h · normal ». L'heure affichée est la plus petite des occurrences. Autrement : pas de cadence.

## Ligne 19 : silence quand tout va bien — `GET /ext/baseline` et `DIGEST_NOUVEAU_SEULEMENT=1`
Base de référence AUTOMATIQUE : une empreinte d'alerte est « connue » si elle est sortie sur au moins 3 jours (UTC) distincts dans les 14 jours qui précèdent les dernières 24 h
(fenêtre `[now - 15 j, now - 1 j[`). « Nouvelle » : sortie dans les dernières 24 h et non connue. La page les range en deux listes. `DIGEST_NOUVEAU_SEULEMENT=1` (désarmé par défaut) :
le rapport quotidien omet les alertes connues et les constats ouverts depuis plus de 24 h, et rien ne part s'il ne reste rien (`digest_text_avec`). Sans l'interrupteur : l'ancien, à l'octet.
