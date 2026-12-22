# Brume

[English](README.md) · **Français**

Un navigateur léger pour Mac, avec des onglets verticaux, **écrit en Rust**. Il n'embarque pas de moteur web à télécharger ni à garder en mémoire : les pages sont affichées par WebKit, le moteur intégré à macOS. L'application entière pèse environ 4 Mo.

> **Fortement inspiré de [Zen Browser](https://github.com/zen-browser/desktop).** La disposition et la plupart des idées (espaces de travail, Essentials, Glance, vue partagée, mode compact) viennent de Zen. Brume est un projet séparé, avec son propre code, non affilié à Zen. Si vous voulez l'original, avec le moteur de Firefox et aussi sur Windows et Linux, [prenez Zen](https://zen-browser.app).

<img src="screenshots/browser.jpg" alt="Brume avec ses onglets verticaux à gauche et une page web à droite" width="800">

## Fonctionnalités

- **Onglets verticaux** avec espaces de travail, Essentials, onglets épinglés et dossiers
- **Votre disposition** : onglets à gauche, à droite ou en haut, barre latérale réduite aux icônes, et réglages pour la hauteur des onglets, l'espacement et les coins. Clic droit sur un onglet pour le **mode compact** ou les icônes seules
- **La couleur que vous voulez** pour chaque espace de travail, sur une roue des couleurs ou prélevée à l'écran, avec une seconde pour un dégradé
- **Vue partagée** (jusqu'à 4 pages) : glissez un onglet sur la page pour partager, glissez une page par sa poignée en haut pour la déplacer ou la sortir
- Aperçus **Glance** des liens
- **Téléchargements** dans une petite liste d'où glisser les fichiers directement sur une page
- **Historique et cookies effacés à votre façon** : une période, avant ou après une date, ou seulement les cookies des sites que vous fréquentez peu
- **Extensions** Chrome et Firefox, ajoutées en un clic depuis le Chrome Web Store ([lesquelles fonctionnent](#extensions))
- **Bloqueur de publicités et de traqueurs** intégré
- **Mise en veille des onglets inutilisés** pour libérer la mémoire
- **Import depuis Zen** : espaces, onglets, favoris, historique, réglages communs et extensions
- **Mots de passe Apple** proposés dans les champs de connexion
- **Fenêtres privées**, image dans l'image, thèmes clair et sombre
- **Mises à jour** depuis l'application

L'interface est en anglais.

## Brume et Zen comparés

Mesuré le 22 décembre 2026 sur le même MacBook (Apple M4, 16 Go, macOS 27.3), avec Brume 0.4.0 (0.5.0 pour la taille) et Zen 1.26b, chacun avec un profil neuf et les réglages par défaut :

| | Brume | Zen |
|---|---|---|
| Mémoire, aucune page ouverte | **35 Mo** | 1,1 Go |
| Mémoire, une page simple | **95 Mo** | 1,1 Go |
| Mémoire, 19 vrais sites ouverts | **2,3 Go** | 7,9 Go |
| Du lancement à la page affichée | **0,52 s** | 1,43 s |
| [Speedometer 3.1](https://browserbench.org/Speedometer3.1/) (plus haut = mieux) | **57,4** | 48,7 |
| Taille de l'application | **4 Mo** | 601 Mo |
| Moteur | WebKit, intégré à macOS | Gecko (Firefox), inclus |
| Systèmes | macOS | **macOS, Windows, Linux** |
| Extensions | Une partie de celles de Chrome et Firefox | **Toutes celles de Firefox** |
| Synchronisation entre appareils | Non | **Oui** |

Après 12 minutes en arrière-plan, Brume avait mis en veille la plupart des 19 onglets et utilisait environ 0,5 Go. Ce point n'a pas été mesuré pour Zen.

<details>
<summary>Méthode de mesure et précautions</summary>

- La mémoire est la somme du `footprint` de macOS pour le navigateur et tous ses processus, 30 secondes après l'ouverture du dernier site. Les 19 sites comprennent YouTube, Reddit, la BBC, GitHub, Wikipédia et Amazon. Ils ont été ouverts trois fois dans Brume (2,1, 2,3 et 2,9 Go) et deux fois dans Zen (7,4 et 8,3 Go).
- Brume bloque les publicités par défaut, alors qu'un profil Zen neuf n'a pas de bloqueur : cela explique une partie de l'écart. Avec uBlock Origin dans Zen, il serait plus petit.
- Le temps de lancement est la médiane de 10 lancements, après un premier non compté. Speedometer est la médiane de 3 passages, depuis une copie sur le même Mac.
- Le temps processeur nécessaire pour ouvrir les 19 sites variait trop d'un essai à l'autre pour désigner un gagnant.
- Un autre Zen et un autre Brume étaient ouverts pendant les tests, et le Mac était sur batterie. C'est un seul Mac, testé par l'auteur de Brume : vos chiffres seront différents.

</details>

## Prérequis

- macOS 15.4 ou plus récent
- Un Mac avec une puce Apple (M1 ou plus récente). Sur Intel, [compilez-le vous-même](#compiler-depuis-les-sources) ; ce n'est pas testé.

## Installation

### Option 1 : une commande (le plus simple)

Ouvrez le Terminal et collez :

```bash
curl -fsSL https://raw.githubusercontent.com/MufinKing/Brume/main/install.sh | sh
```

Elle télécharge la dernière version, vérifie sa signature et place Brume dans Applications. Vous pouvez d'abord [lire le script](install.sh).

### Option 2 : l'image disque

1. Téléchargez [**Brume.dmg**](https://github.com/MufinKing/Brume/releases/latest/download/Brume.dmg), ouvrez-le et glissez Brume dans Applications.
2. Ouvrez Brume. macOS indique qu'il n'a pas pu vérifier l'application, car Brume n'est pas notarisé par Apple (il faut un compte développeur payant). Cliquez sur **Terminé**.
3. Ouvrez **Réglages Système > Confidentialité et sécurité**, descendez et cliquez sur **Ouvrir quand même** à côté de Brume. À faire une seule fois.

## Mise à jour

Brume cherche une nouvelle version une fois par jour et demande avant de l'installer. Pour vérifier vous-même : **Brume > Check for Updates…**. Vos onglets reviennent après le redémarrage.

Chaque mise à jour est signée, et Brume refuse un paquet dont la signature est mauvaise. Relancer la commande d'installation met aussi à jour.

## Raccourcis

| Raccourci | Action |
|---|---|
| `⌘T` / `⌘L` | Nouvel onglet ou recherche / modifier l'adresse |
| `⌘W` / `⇧⌘T` | Fermer l'onglet / rouvrir le dernier fermé |
| `⌘S` | Mode compact |
| `⌥⌘V` / `⌥⌘U` | Partager avec le dernier onglet utilisé / sortir l'onglet de la vue partagée |
| `⌃1` à `⌃9` | Aller à un espace de travail |
| `⌃Tab` | Changer d'onglet |
| `⌥⌘P` | Remplir un mot de passe |
| `⇧⌘P` | Image dans l'image |
| `⇧⌘D` / `⌘D` | Épingler l'onglet / ajouter la page aux favoris |
| `⌥`-clic sur un lien | Aperçu Glance |
| `⌘`-clic sur un lien | Ouvrir dans un onglet en arrière-plan |
| `⌘J` | Page des téléchargements |
| `⇧⌘⌫` | Effacer une période de l'historique |
| Clic droit sur un onglet | Mode compact, icônes seules et plus |
| Glisser un onglet sur la page | Vue partagée |
| Glisser la poignée d'une page partagée sur les onglets | La sortir de la vue partagée |
| Glisser un fichier de la liste des téléchargements | Le déposer sur une page ou dans le Finder |
| Glisser un onglet tout en haut | Essentials |

## Extensions

Ouvrez **Extensions > Open store**, choisissez une extension dans le Chrome Web Store et cliquez sur **Add to Brume**. Vous pouvez aussi ajouter un fichier `.xpi`, `.crx` ou `.zip`.

WebKit n'a pas tout ce qu'offrent Chrome et Firefox : certaines extensions ne fonctionnent pas, ou seulement en partie.

| Extension | Dans Brume |
|---|---|
| Dark Reader, uBlock Origin Lite, Indie Wiki Buddy | Fonctionnent |
| Privacy Badger, Decentraleyes, Ambient Light for YouTube | Fonctionnent avec leur version Chrome |
| Bitwarden | Fonctionne jusqu'à l'écran de connexion ; non testé connecté |
| uBlock Origin | Se charge mais ne bloque rien. Prenez uBlock Origin Lite |
| Return YouTube Dislike | Ne fonctionne pas sur YouTube |
| iCloud Passwords | Ne fonctionne pas. Brume propose lui-même ces mots de passe |

Les extensions ajoutées ainsi ne se mettent pas à jour toutes seules.

## Limites

- Pas de clés d'accès (passkeys). Apple ne les autorise que dans les navigateurs qu'il a approuvés, ce qui demande un compte développeur payant. Brume l'indique aux sites, qui peuvent proposer une autre méthode de connexion. Une option expérimentale dans les réglages, désactivée par défaut, permet de se connecter avec une clé d'accès gardée sur votre téléphone en scannant un QR code. Elle ne peut pas en créer, et sa liaison avec le téléphone n'a pas eu d'audit de sécurité indépendant.
- Pas de notifications web.
- Pas de traduction automatique, de panneau latéral de favoris ni de synchronisation entre appareils.
- Certaines extensions Firefox et Chrome ne fonctionnent pas (voir plus haut).
- Peu de personnes ont utilisé Brume pour l'instant. Gardez un autre navigateur sous la main.

## Confidentialité

- Aucun compte, aucune statistique d'usage. Onglets, historique, favoris et réglages restent sur votre Mac, dans `~/Library/Application Support/Brume`.
- Une fois par jour, Brume demande à GitHub quelle est la dernière version. Cela se désactive dans les réglages.
- Vos recherches vont au moteur de recherche choisi. Les suggestions sont désactivées par défaut, car elles envoient ce que vous tapez.
- Ajouter une extension depuis la boutique la télécharge chez Google.
- **History > Clear History** efface la dernière heure, journée, semaine ou les quatre dernières semaines, tout, ou la période de votre choix.
- **History > Clear Cookies…** liste les sites que vous fréquentez peu et efface leurs cookies et données. Les sites visités souvent, en favori, épinglés ou ouverts dans un onglet sont épargnés, comme ceux marqués **Always keep**.

## Compiler depuis les sources

Il faut [Rust](https://rustup.rs) et les outils en ligne de commande d'Apple (`xcode-select --install`).

```bash
git clone https://github.com/MufinKing/Brume.git
cd Brume
./build.sh        # crée dist/Brume.app
cargo test
```

`./release.sh` crée les fichiers d'une version. [CHANGELOG.md](CHANGELOG.md) liste les changements (en anglais).

<details>
<summary>Comment les bloqueurs fonctionnent avec WebKit</summary>

L'ancienne méthode arrête chaque requête et demande à l'extension quoi faire. WebKit ne la propose pas, et Chrome l'a abandonnée aussi. La nouvelle, `declarativeNetRequest`, donne à l'avance une liste de règles au navigateur.

Certaines extensions qui utilisent ces règles ont aussi besoin de petites parties de l'interface de Chrome absentes de WebKit. Pour celles-là, Brume décompresse sa propre copie et ajoute [`assets/ext-compat.js`](assets/ext-compat.js) avant le code de l'extension. Le paquet ajouté n'est pas modifié.

</details>

## Avertissement

Projet personnel et non officiel, sans lien avec Zen Browser, Mozilla, Apple ou Google. Les noms et marques appartiennent à leurs propriétaires. Fourni sans aucune garantie : utilisez-le à vos risques.

## Licence

[MIT](LICENSE). La page de la capture d'écran vient de [Wikipédia](https://en.wikipedia.org/wiki/Fog), sous CC BY-SA 4.0.
