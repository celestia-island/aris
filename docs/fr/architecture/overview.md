# Architecture

ARIS est un moteur de rendu en Rust pur en train de devenir un hôte natif pour composants WASM. Cette
page décrit ce qui existe aujourd'hui dans le dépôt et où se situent les jointures. Quelles API web
fonctionnent est suivi séparément dans la [surface de capacités](./capabilities.md).

## Pipeline de rendu

```mermaid
flowchart LR
    HTML["HTML<br/>html5ever"] --> DOM["DOM tree"]
    CSS["CSS<br/>stylo"] --> STYLE["computed styles"]
    DOM --> LAYOUT["layout<br/>taffy"]
    STYLE --> LAYOUT
    LAYOUT --> TEXT["text shaping<br/>parley"]
    TEXT --> RAST["rasterization<br/>vello_cpu"]
    RAST --> RGBA["RGBA buffer"]
    JS["JavaScript<br/>boa_engine"] -.-> DOM
    WASM["WASM component<br/>wasmtime"] -.-> HTML
```

| Couche | Crate | Atteinte via |
|---|---|---|
| Analyse HTML | html5ever | Blitz (`blitz-html`) |
| Cascade CSS | stylo | Blitz (`blitz-dom`) |
| Mise en page | taffy | Blitz (`stylo_taffy`) |
| Façonnage du texte | parley | Blitz (`blitz-paint`) |
| Rastérisation | Vello CPU | `anyrender_vello_cpu`, peint par `blitz-paint` |
| JavaScript | boa_engine | directe |
| WASM | wasmtime | `tairitsu-ssr` |

Le code propre à ARIS est la colle : une passerelle Boa-vers-DOM, les shells de fenêtre et de framebuffer, le chargeur de composants, et l'assemblage de la configuration des polices et du document.

## Organisation des paquets

| Crate ou répertoire | Rôle |
|---|---|
| `packages/render` — `aris-render` | Le moteur. Pipeline de rendu, la passerelle Boa (fonctionnalité `js`), le backend framebuffer, le shell du navigateur de démonstration (fonctionnalité `winit`), l'exemple `render_html` et les binaires de test. |
| `packages/js` — `aris-js` | Pré-passe de script minimale à usage unique utilisée par `render_html_with_js`. |
| `packages/wasm` — `aris-wasm` | Chargeur de composants : exécute un composant une fois et remet son HTML au moteur de rendu. |
| `firmware/` | Un second espace de travail Cargo indépendant : `core` (le superviseur de passerelle `aris-core`) et `abi` (la couche de compatibilité ABI kei `aris-abi`). Il n'y a aucune dépendance Cargo entre lui et le moteur ; `tests/unit/test_workspace_layout.py` le fige. |

Le `Cargo.toml` à la racine du dépôt est l'espace de travail du moteur. L'espace de travail firmware a son propre manifeste et son propre lockfile sous `firmware/`.

## Trois façons de piloter le moteur

### Intégré (bibliothèque)

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html("<h1>Hello</h1>", &RenderConfig { width: 800, height: 600, scale: 1.0 })?;
frame.save_ppm("out.ppm")?;
```

C'est un moteur de rendu à usage unique : il renvoie un tampon RGBA et ne conserve aucun document. `render_html` est un chemin de compatibilité kei : si l'analyse ou la mise en page panique, il renvoie une image de remplacement au lieu d'une erreur ; un panic plus tardif, au moment de la peinture, abandonne le processus. Il n'y a pas encore de handle de document persistant ni d'API pour injecter des entrées.

### Navigateur de démonstration (`aris_browser`)

Le shell possède une fenêtre winit, charge des pages via HTTP(S) ou `file://`, transmet au document les événements de pointeur et de clavier, exécute les scripts de la page et peint. Son réseau, ses cookies et son stockage de session appartiennent au shell, pas au moteur. Il existe pour exercer le moteur ; ce n'est pas le produit.

### Chargeur de composants (`aris-wasm`)

`tairitsu-ssr` instancie un composant `wasm32-wasip2` contre le monde `tairitsu-browser:full`, appelle `lifecycle::start`, et remet le HTML résultant au moteur de rendu. Usage unique : rien n'est renvoyé au composant.

## Limitations connues

- **- **Le redimensionnement conserve le document.** Le navigateur de démonstration applique la nouvelle géométrie, l'échelle et le zoom au document existant au lieu de le reconstruire : les globales de la page, les écouteurs enregistrés, les valeurs de formulaire et les positions de défilement survivent à un redimensionnement ou à un changement de zoom. Un rechargement reconstruit toujours le document et réexécute ses scripts.
- **La passerelle de script reflète l'arbre.** Les objets JS tiennent lieu de vrais nœuds et les changements sont rejoués sur l'arbre ensuite ; la plupart des défauts vivent dans ce miroir. Les lacunes concrètes sont listées dans la [surface de capacités](./capabilities.md).
- **Une feuille de style en échec laisse la page blanche.** Le shell de démonstration ne remonte pas au document l'échec du chargement d'une ressource, si bien qu'une page dont la feuille de style du `<head>` ne peut pas être récupérée ne s'affiche jamais.
- **`render_test` et `render_lagrange` présentent par défaut sur `/dev/fb0`** quand il en existe un. Utilisez l'exemple `render_html` pour une sortie sans affichage dans un fichier.

## Direction

La direction retenue est de faire du moteur un hôte natif pour composants WASM : un document persistant avec des événements injectés par l'hôte, une implémentation d'hôte WIT, et un registre de fournisseurs afin que les capacités qu'une application enregistre soient les seules que le script puisse voir. Les faux bouchons listés dans la surface de capacités doivent être supprimés en chemin. Le travail est suivi dans le registre du projet, hors de ce dépôt.
