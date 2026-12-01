<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>Un moteur de rendu en Rust pur et un hôte natif pour composants WASM.</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

[English](../../README.md) ·
[简体中文](../zh-Hans/README.md) ·
[繁體中文](../zh-Hant/README.md) ·
[日本語](../ja/README.md) ·
[한국어](../ko/README.md) ·
**Français** ·
[Español](../es/README.md) ·
[Русский](../ru/README.md) ·
[العربية](../ar/README.md)

</div>

## Ce qu'est ARIS

ARIS transforme le HTML et le CSS en pixels en Rust pur, et prend la forme du runtime sur lequel se construit une **application locale packagée** : un hôte natif pour composants WASM (WIT) qui rend ce que ces composants produisent.

Ce n'est **pas un navigateur généraliste** et il ne cherche pas à en remplacer un (décision de projet,
2026-11-30) :

- Le modèle d'application de première classe est le **composant WASM**. HTML et JavaScript ne sont qu'une passerelle optionnelle (la fonctionnalité `js`), pas le produit.
- Les capacités périphériques du navigateur — Web Bluetooth / WebUSB, Service Workers, la 3D accélérée par le matériel, les interfaces privées d'un fournisseur ou non standard — ne sont **pas implémentées par le moteur**. Une application écrit du code natif pour celles-ci, ou enregistre un fournisseur d'hôte auprès du moteur (le registre de fournisseurs est prévu ; en attendant, ces API sont simplement absentes côté script).
- Seule la surface moderne et standard est visée : pas de mode quirks, aucune interface héritée ajoutée ici. Ce que le build actuel transporte réellement — y compris les alias de fournisseur que le build servo de stylo embarque — est listé sur la [surface de capacités](./architecture/capabilities.md) plutôt que modifié ici.

## La relation avec Servo

Servo embarque SpiderMonkey (C++), WebRender (C++/SWGL) et un graphe de dépendances volumineux. ARIS reprend les meilleurs éléments de servo — le frontal HTML/CSS en Rust pur (html5ever, stylo, cssparser, selectors) — et reconstruit les couches JavaScript, rastérisation et WASM avec des alternatives 100% Rust.

| Composant Servo | Alternative ARIS | Raison |
|-----------------|-----------------|--------|
| SpiderMonkey (C++) | boa_engine | 100% Rust, pas de build C++ |
| WebRender + SWGL (C++) | vello_cpu | Rastérisation CPU 100% Rust |
| components/script | Pont Boa | Sans couplage SpiderMonkey |
| — | wasmtime | WASM Component Model, WASI |

## Ce que contient le dépôt

| Partie | Emplacement | État |
|---|---|---|
| Moteur de rendu | `aris-render` (bibliothèque) | **Fonctionne.** HTML → CSS → mise en page → texte → pixels, entièrement en Rust. Intégrable comme moteur de rendu à usage unique. |
| Navigateur de démonstration | binaire `aris_browser` | **Fonctionne comme démonstration.** Un shell de bureau de référence (barre d'adresse, onglets, recherche dans la page, zoom, menu contextuel) qui exerce le moteur. Ce n'est pas le produit. |
| Passerelle de script | `aris-render` avec la fonctionnalité `js`, `aris-js` | **Partiel.** Exécute `<script>` via Boa avec une passerelle DOM écrite à la main. Un sous-ensemble des API DOM et d'événements fonctionne ; plusieurs API web sont des bouchons et beaucoup sont absentes. |
| Chargeur de composants | `aris-wasm` | **Usage unique.** Exécute une fois un composant `wasm32-wasip2` et rastérise le HTML qu'il a produit. Aucun événement n'est encore renvoyé au composant. |
| Firmware | `firmware/` — un second espace de travail Cargo indépendant | Superviseur de la passerelle (`aris-core`) et couche de compatibilité ABI kei (`aris-abi`). Aucune dépendance Cargo dans un sens ou dans l'autre. |

La vérité API par API se trouve dans la [surface de capacités](./architecture/capabilities.md).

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

## Compiler et exécuter

Prérequis : Rust 1.91 ou plus récent. Les fonctionnalités par défaut nécessitent les en-têtes de développement de fontconfig et `pkg-config` (Debian/Ubuntu : `sudo apt install libfontconfig-dev pkg-config`). Le navigateur de démonstration nécessite en plus les bibliothèques système dont winit a besoin sous Linux (`libx11-dev`, `libxkbcommon-dev`, `libwayland-dev`).

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm` attend un composant construit pour le monde `tairitsu-browser:full`. Le dépôt en fournit un dans `tests/fixtures/tairitsu_website.wasm`, mais c'est une entrée de test, pas une démonstration fonctionnelle : sur l'hôte actuel, le composant lève une trap après avoir émis son HTML et l'image ressort presque vide (le binaire sort avec le code 2 au vu de son propre seuil de 1 % de pixels non noirs).

### Intégrer le moteur

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

C'est aujourd'hui un moteur de rendu à usage unique : il renvoie un tampon RGBA et ne conserve aucun document. Un handle de document persistant avec entrées injectées par l'hôte, et une API d'hôte pour les composants, sont les prochaines pièces — voir [Architecture](./architecture/overview.md).

## État en un paragraphe

Le rendu HTML/CSS et le navigateur de démonstration fonctionnent. La passerelle de script est un sous-ensemble qui se réduit, avec des lacunes connues — par exemple `requestAnimationFrame` est un bouchon synchrone, il n'y a pas de `clearTimeout`, et affecter `innerHTML` ne fait rien. L'hébergement de composants rend une fois et ne délivre pas encore d'événements. Les chiffres des vérifications maison se trouvent dans le [rapport de conformité](../guides/conformance-report.md) ; le [rapport WPT](../guides/wpt-report.md) indique le commit et la date de sa dernière mesure.

## Documentation

- [Vue d'ensemble de l'architecture](./architecture/overview.md)
- [Surface de capacités](./architecture/capabilities.md)
- [Guide de compilation](./build/quickstart.md)
- [Rapport de conformité](../guides/conformance-report.md) · [Rapport WPT](../guides/wpt-report.md)

## Licence

SySL-1.0 (Synthetic Source License). Voir [LICENSE](../../LICENSE) ou le
[site SySL](https://sysl.celestia.world).
