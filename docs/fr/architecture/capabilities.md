# Surface de capacités

Quelles capacités web le moteur implémente aujourd'hui, lesquelles il ne fait que simuler, et lesquelles il ne portera jamais. Chaque ligne décrit le `master` actuel et peut être vérifiée dans le code source. La page est maintenue à la main et la passerelle de script change chaque jour : quand une ligne et le code se contredisent, c'est le code qui fait foi — merci d'ouvrir un ticket avec la commande qui le montre. Les lignes de la passerelle de script ont été vérifiées pour la dernière fois contre `master` à `906798f` (2026-12-01), les lectures ayant lieu dans la même exécution de script, puis de nouveau après une nouvelle liaison.

## Politique

| État | Signification | Exemples |
|---|---|---|
| **works** (fonctionne) | Implémenté, et se comporte comme le standard le prescrit pour les cas que le moteur traite. | Analyse HTML, cascade et mise en page CSS, mutation de l'arbre |
| **partial** (partiel) | Implémenté pour un périmètre plus étroit que le standard. | `querySelector` avec des pseudo-classes au-delà de `:first-child` / `:last-child` |
| **stub** (bouchon) | Présent côté script pour qu'une page ne lève pas d'exception, mais il ne fait pas ce que le standard prescrit. Ces entrées sont programmées pour suppression : la cible est « absent sauf si un fournisseur d'hôte est enregistré ». | `fetch`, `WebSocket`, `localStorage` |
| **broken** (cassé) | Présent côté script mais faux de la manière que la ligne décrit — ni bouchon d'une API standard, ni programmé pour suppression. | écritures `className` / `classList` sur un élément déjà dans le document, `el.id = …` |
| **absent** (absent) | Pas défini du tout ; le script obtient une `ReferenceError`. | `XMLHttpRequest`, `Worker`, `URL` |
| **provider** (fournisseur, prévu) | Le moteur ne définit qu'un trait ; une application enregistre une implémentation, et seulement alors le script voit l'API. | réseau, stockage, accès aux périphériques |
| **never** (jamais) | Ne sera implémenté dans le moteur dans aucun état. Une application écrit du code natif à la place. | Service Workers, WebRTC, WebGL / WebGPU, Web Bluetooth / WebUSB, interfaces privées de fournisseur |

## Rendu

| Capacité | État | Notes |
|---|---|---|
| Analyse HTML | works | html5ever, via les crates Blitz. |
| Cascade CSS, mise en page, texte, rastérisation | works | stylo, taffy, parley, Vello CPU — tout en Rust, tout atteint via Blitz (parley via `blitz-paint`). Rastérisation CPU uniquement ; il n'y a pas de chemin GPU. |
| Mode quirks | never | Le moteur s'exécute toujours en mode no-quirks. |
| Contenu SVG | works | Exercé par `offline_svg_test`. |
| Images matricielles dans `<img>` | — | Couvert par aucun test de ce dépôt ; cette page ne se prononce ni dans un sens ni dans l'autre. |
| Canvas 2D depuis un script | partial | `fillRect`, `strokeRect`, `clearRect` et `fillStyle`. Rien d'autre n'est accessible depuis un script : ni chemins, ni transformations, ni `strokeStyle`. |
| WebGL / WebGPU | never | `getContext('webgl')` renvoie actuellement un bouchon dont les méthodes ne font rien. |
| 3D accélérée par le matériel | never | Idem ci-dessus. |

## Passerelle de script (fonctionnalité `js`)

Les scripts s'exécutent dans Boa face à une passerelle DOM écrite à la main : les objets JS reflètent l'arbre réel et les changements y sont rejoués. C'est ce miroir qui engendre les lacunes ci-dessous.

| Domaine | API | État | Notes |
|---|---|---|---|
| Requêtes sur le document | `getElementById`, `getElementsByTagName`, `getElementsByClassName` | works | |
| | `querySelector`, `querySelectorAll` | partial | Comprend un seul `#id`, `.class`, nom de balise ou `*`, un composé de ces formes plus `[attr]` / `[attr="v"]` (`div#h.cls`), le combinateur de DESCENDANCE par espace (`body div`), le combinateur d'enfant (`div > p`, aussi écrit `div>p`), le combinateur de frère adjacent (`h1 + p`), le combinateur de frères général (`h1 ~ p`), les listes de sélecteurs séparées par des virgules (`div, p` — l'union des branches, dans l'ordre du document, sans doublons) et les pseudo-classes structurelles `:first-child` / `:last-child`. Les espaces et les virgules à l'intérieur d'une valeur d'attribut entre guillemets restent dans la valeur (`[title="a b"]`, `[title="a,b"]`). Les autres pseudo-classes (`:nth-child(2)`, `:hover`, `:not(…)`) ne correspondent à rien. De même, un `id` ou une classe contenant `:` ne correspond à rien dans ces sélecteurs composés (les deux-points se lisent comme une pseudo-classe inconnue, conformément au standard) ; atteignez ces éléments via `getElementById` ou la forme d'attribut `[id="a:b"]`. Les `matches()` / `closest()` de l'élément conservent leur propre analyseur plus simple : les listes avec virgules et `:not()` y fonctionnent ; les combinateurs et les pseudo-classes structurelles non. Les sélecteurs d'attribut suivent les écritures de la même exécution : `setAttribute` et `removeAttribute` maintiennent la liste d'attributs du sélecteur à jour, si bien que `[attr]` voit une valeur écrite, changée ou supprimée dans la même exécution ; supprimer `id` ou `class` retire aussi les formes `#id` / `.class` par leurs champs dédiés de l'instantané. |
| Mutation de l'arbre | `createElement`, `createTextNode`, `createComment`, `createDocumentFragment`, `appendChild`, `insertBefore`, `append`, `prepend`, `removeChild`, `replaceChild`, `before`, `after`, `replaceWith` | works | Les changements atteignent l'arbre rendu. |
| Attributs | `setAttribute`, `getAttribute`, `removeAttribute`, `hasAttribute` | partial | Sur un élément déjà dans le document, `setAttribute('class', …)` laisse l'ancien attribut dans l'arbre rendu et en ajoute un second à côté ; les lectures ne s'accordent pas sur la valeur courante et changent de réponse après une nouvelle liaison. `removeAttribute` ne retire rien de l'arbre — la poignée qui l'appelle le signale comme disparu, toute autre lecture le trouve encore. |
| | `el.className = …`, `classList.add` / `remove` / `toggle` | broken | L'écriture reste sur l'objet poignée du script : lue à travers la même poignée elle renvoie la nouvelle valeur, à travers une nouvelle recherche ou après une nouvelle liaison l'ancienne, et rien n'atteint l'arbre rendu. Sur un élément fraîchement créé, `className` est perdu qu'il soit défini avant ou après `appendChild` ; `setAttribute('class', …)` après `appendChild` atteint l'arbre. |
| | `el.id = …` sur un élément déjà dans le document | broken | Pendant la même exécution de script, les recherches suivent la nouvelle valeur. Après une nouvelle liaison, l'index des id est reconstruit depuis l'arbre et l'ancienne valeur redevient celle qui est trouvée. |
| Texte | `textContent` (lecture et écriture), méthodes `CharacterData` sur `Text` et `Comment` | works | |
| | `innerHTML`, `outerHTML` | partial | Le côté lecture sérialise l'arbre ; **affecter `innerHTML` ne fait rien.** |
| Style | `el.style.cssText`, `setAttribute('style', …)` | works | Les écritures par propriété comme `el.style.color` ne sont pas prises en charge. |
| Événements | `Event`, `CustomEvent`, `EventTarget`, `addEventListener` (capture et bouillonnement, plusieurs gestionnaires par type), `dispatchEvent`, `stopPropagation`, `preventDefault` | partial | `dispatchEvent` n'exécute que les écouteurs de la cible elle-même — il ne se propage pas vers les ancêtres, même avec `bubbles: true` ; seul le chemin de clic du navigateur parcourt la chaîne. Le navigateur de démonstration transmet les événements de pointeur et de clavier au document. |
| Minuteurs | `setTimeout`, `setInterval` | partial | Les callbacks s'exécutent quand l'hôte pompe le runtime. Il n'y a **ni `clearTimeout` ni `clearInterval`**. |
| | `requestAnimationFrame` | stub | Appelle son callback de façon synchrone avec l'horodatage `0`. Un callback qui demande une autre frame récurse sans fin. |
| | `performance.now()` | stub | Toujours `0`. |
| Console | `console.log` / `info` / `warn` / `error` | works | Redirigé vers le journal. |
| Réseau | `fetch`, `WebSocket` | stub | `fetch` renvoie un objet résolu de façon synchrone avec `status: 0` et des corps vides, et n'envoie rien ; `new WebSocket(…)` renvoie un objet vide sans méthodes ; rien n'est envoyé. |
| Stockage | `localStorage`, `sessionStorage`, `indexedDB` | stub | Chaque méthode de stockage renvoie `null` ; rien n'est stocké. |
| Périphériques et médias | `navigator.mediaDevices.getUserMedia`, `navigator.serviceWorker` | stub | Sans effet. |
| Observateurs | `ResizeObserver`, `IntersectionObserver`, `MutationObserver` | stub | Les callbacks ne se déclenchent jamais (`MutationObserver` ne compare que des chaînes de noms de classe). |
| Divers | `crypto`, `BroadcastChannel`, `RTCPeerConnection` | stub | `crypto.getRandomValues` ne remplit pas le tampon ; les autres ne font rien. |
| Non défini | `XMLHttpRequest`, `Worker`, `matchMedia`, `history`, `getComputedStyle`, `URL`, `URLSearchParams`, `Blob`, `File`, `FileReader`, `TextEncoder`, `TextDecoder`, `btoa`, `atob` | absent | |

## Intégration et API d'hôte

| Capacité | État | Notes |
|---|---|---|
| Rendu à usage unique | works | `aris_render::render_html(html, &RenderConfig)` renvoie une `Frame` RGBA ; `Frame::save_ppm` écrit un PPM. L'exemple `render_html` utilise `render_html_with_font` — le même rendu, sans les replis de compatibilité kei. |
| Sortie framebuffer | works | `FbDevBackend::present` écrit une `Frame` dans `/dev/fb0`. |
| Document persistant avec entrées injectées par l'hôte | planned | Aujourd'hui, seul le shell du navigateur de démonstration possède un document d'une frame à l'autre. |
| Registre de fournisseurs (capacités qu'une application enregistre) | planned | Tant qu'il n'existe pas, les bouchons ci-dessus restent et tout ce qui est en **never** est simplement absent. |

## Hébergement de composants (WIT)

| Capacité | État | Notes |
|---|---|---|
| Exécuter une fois un composant `wasm32-wasip2` et rastériser son HTML | works | `aris-wasm`, via `tairitsu-ssr`. |
| Délivrer des événements à un composant | planned | |

## Shell du navigateur de démonstration

`aris_browser` est un shell de référence, pas le produit : barre d'adresse, onglets, précédent / suivant / recharger, chargement HTTP(S) et `file://`, saisie de texte, recherche dans la page, zoom, menu contextuel, barre d'état, restauration de session. Son réseau, ses cookies et son stockage de session appartiennent au shell. Un défaut connu : quand une feuille de style du `<head>` ne se charge pas, la page reste blanche, car le shell ne remonte jamais l'échec au document.

## Compatibilité CSS

- **Décidée en amont.** ARIS n'ajoute aucune couche de compatibilité propre — pas de gestion des préfixes, pas de mode quirks. Ce qui s'analyse est ce que la build servo de stylo, telle que livrée via les crates Blitz, accepte.
- **Fonctionnalités héritées absentes de cette build** : le mode quirks ; l'ancien modèle flexbox `-webkit-box` ; `-webkit-line-clamp` ; `-webkit-text-size-adjust` ; `-webkit-font-smoothing` ; les anciennes valeurs de `image-rendering`. Une page qui s'appuie dessus perd ce style — par conception.
- **Alias préfixés par le fournisseur qui s'analysent encore** : la build servo de stylo porte un ensemble d'alias (`-webkit-*`, `-moz-*`, et quelques anciens noms non préfixés comme `word-wrap`). Chaque alias partage sa préférence avec la propriété standard, si bien que les deux ne peuvent pas être désactivés séparément, et ARIS ne prétend pas que les alias sont absents. Ne vous y fiez pas : ils relèvent de l'amont et peuvent disparaître avec une mise à jour en amont.

## Vérifié par un contrôle

`scripts/check_capabilities.py` échoue quand les sources du moteur contiennent un identifiant JS préfixé par un fournisseur (tout préfixe `webkit` / `moz` / `ms` suivi d'une majuscule, les formes historiques capitalisées, la famille `oCancel`, `attachEvent`) ou un jeton de préfixe CSS de fournisseur (`-webkit-`, `-moz-`, `-ms-`, `-o-`, `-khtml-`, `-apple-`). Il échoue aussi quand un manifeste expose une feature, une dépendance optionnelle ou un module dont le nom figure sur la liste `NEVER` du script (les exemples `never` ci-dessus plus Payment Request), ou quand une API standard compte plus de stubs installés que sa table `STUB_DEBT` n'en enregistre — cette table ne peut que diminuer. La commande exécute d'abord son propre selftest et est lancée par la CI et par `tests/run_all.py`.
