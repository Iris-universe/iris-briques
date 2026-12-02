# iris-mcrender

Le **vrai rendu de Minecraft Java** (26.1.2), sans fenêtre : un *tournage* décrit en JSON
(un monde ou un serveur, une caméra, des commandes) devient une vidéo **MP4** ou une image **PNG**.

Ce n'est pas une imitation : c'est le client Minecraft lui-même (Fabric + le mod `mod/`),
lancé une fois avec sa fenêtre cachée, qui reste ouvert et filme plan après plan.

```
mcrender shot --flat --pos 6,-56,-6 --look 0,-59,0 --setup "summon pig 0 -60 0" -o cochon.png
mcrender render tournage.json
```

## Comment ça marche

- **Caméra** = client Minecraft 26.1.2 lancé directement en Java (ligne de lancement exportée
  par Gradle : `gradlew mcrenderLaunch`), fenêtre GLFW invisible, pilotée sur `127.0.0.1:25790`
  (une ligne JSON par requête). Démarrage ~12 s, une seule fois ; ensuite chaque plan ne coûte
  que son chargement et son tournage.
- **Taille d'image libre** (1080×1920, 4K…) : la texture de rendu prend la taille du film,
  indépendamment de la fenêtre.
- **Monde** (`world`) : une copie du dossier est ouverte dans le serveur intégré (l'original
  n'est jamais modifié), ou un monde neuf (`{"new": "flat"}`). Le tournage est **pas à pas** :
  le serveur ne joue un tick que quand le film en a besoin, et une image n'est enregistrée qu'une
  fois tous les chunks visibles construits. Le résultat ne dépend ni de la vitesse du PC ni du
  serveur (6 s de 720p tournées en ~2,6 s, 8 s de 1080p en ~6 s sur une RTX 5060 portable).
- **Serveur** (`server`) : le client rejoint le serveur (hors ligne, pseudo `McRender`) et filme
  en **temps réel** (images dupliquées si le PC rame). C'est le mode pour Janus, dont les mondes
  ne sont pas au format Anvil.
- Pas de son dans les vidéos. Sur un portable à deux GPU, la CLI demande la carte dédiée pour
  `java.exe` (préférence Windows, comme le lanceur officiel ; `MCRENDER_GPU=default` pour ne pas le faire).

## CLI

```
mcrender render <tournage.json | -> [-o sortie]
mcrender shot  (--world <dossier> | --flat | --normal [--seed n] | --server hôte:port)
               --pos x,y,z (--look x,y,z | --yaw a --pitch b) [--size 1280x720] [--fov 70]
               [--setup "commande"]... [--at secondes] [--reuse] -o image.png
mcrender start | stop | status | log [lignes] | ffmpeg
```

Options : `--visible` (fenêtre affichée, débogage), `--mod <jar>` (mod Fabric 26.1.2 en plus,
répétable : la caméra est relancée avec), `--port`, `--ffmpeg <exe>`.
Le résultat JSON sort sur stdout (code 0 si `ok`), la progression sur stderr.
`render -` lit le tournage sur l'entrée standard ; les chemins relatifs (`world`, `output`)
partent du dossier du fichier.

Variables : `MCRENDER_HOME` (données, défaut `%LOCALAPPDATA%\iris-mcrender`), `MCRENDER_MOD`
(dossier du mod), `MCRENDER_PORT`, `MCRENDER_FFMPEG`, `MCRENDER_GPU`.
ffmpeg : celui du PATH, sinon une copie téléchargée une fois (gyan.dev) dans `MCRENDER_HOME\ffmpeg`.

## Tournage (JSON)

```json
{
  "world": "C:/…/saves/Mon monde",
  "output": "plan.mp4",
  "size": [1920, 1080], "fps": 30, "duration": 8,
  "camera": {"mode": "path", "easing": "in_out", "keys": [
    {"t": 0, "pos": [-30, 90, -30], "look": [0, 66, 0]},
    {"t": 8, "pos": [40, 95, 0], "look": [10, 64, 10], "fov": 60}
  ]},
  "setup": ["time set noon", "weather clear"],
  "events": [[1.0, "summon tnt 4 64 -2 {fuse:60}"], [2.0, "summon lightning_bolt -4 64 -3"]],
  "options": {"renderDistance": 16, "fov": 70, "clouds": true},
  "reuse": true
}
```

| champ | rôle |
|---|---|
| `world` | dossier d'un monde Java 26.1.x (avec `level.dat`), copié ; ou `{"new": "flat" \| "normal", "seed": 0}` |
| `server` | `hôte:port` à rejoindre (au lieu de `world`) |
| `output` | `.mp4` (H.264) ou `.png` (une image) |
| `size` | `[l, h]` ou `"1080x1920"` (arrondi à des nombres pairs), 1280×720 par défaut |
| `fps` | 30 par défaut |
| `duration` | secondes ; par défaut la dernière image clé du chemin, sinon 5 |
| `at` | PNG : instant de l'image (secondes après le début), 0 par défaut |
| `camera` | voir plus bas ; absent = vue du joueur |
| `setup` | commandes jouées avant le tournage (monde : console du serveur intégré, tous droits ; serveur : envoyées comme commandes du joueur) |
| `events` | `[[t, "commande"], …]` jouées pendant le tournage (monde : au tick exact) |
| `options` | `renderDistance` (12), `fov` (70), `clouds`, `brightness` (luminosité 0 à 1, comme l'option du jeu) |
| `warmup` | secondes d'attente avant de tourner (1,5), en plus du chargement des chunks |
| `reuse` | `true` : garder le monde/serveur ouvert pour le plan suivant au même endroit (~2 s par image au lieu de ~5) |
| `spectator` | monde : passer le joueur en spectateur et le déplacer avec la caméra (défaut `true`) |
| `crf`, `preset` | qualité / vitesse de x264 (18, `veryfast`) |

### Studio de clips Janus (`"sync": "janus-studio"`)

Avec `server`, le tournage est **pas à pas piloté par le serveur** (studio de clips de
Janus-moteur, `tools/clips`, utilisé par IrisClips) : la caméra rejoint le serveur, se met en
place, envoie `/studioready` (répété) une fois le pack de ressources chargé et les chunks
construits ; le plugin lance alors la scène (`janus-studio:start`), envoie un repère par tick
(`janus-studio:t N`), auquel la caméra répond `/studioack N` une fois l'image filmée, puis
`janus-studio:stop`. Ces messages ne sont jamais affichés. La caméra du plugin (œil
`item_display` de Janus) est filmée telle quelle : `"camera": {"mode": "player"}`. Le mod Janus
se charge avec `--mod janus-mod.jar`.

Pendant un tournage, le joueur local (le caméraman) n'est jamais rendu, et quand la vue n'est
pas ses yeux (caméra scriptée, ou vue attachée à une autre entité) les effets plein écran de son
corps (tête dans un bloc, eau, feu) sont coupés.

Le résultat contient `messages` : la réponse de chaque commande (« Summoned new Pig »,
erreurs de syntaxe…), pratique pour vérifier une préparation.

### Caméra

Conventions Java : yaw 0 = sud (+Z), 90 = ouest (−X) ; pitch positif = vers le bas.

- `{"mode": "fixed", "pos": [x, y, z], "look": [x, y, z]}` (ou `"yaw"`, `"pitch"`), `"fov"`.
- `{"mode": "orbit", "center": [x, y, z], "radius": 8, "height": 3, "start": 0, "speed": 20, "look_height": 0}` (degrés/s).
- `{"mode": "path", "keys": [{"t", "pos", "look" | "yaw"+"pitch", "fov"}…], "smooth": true, "easing": "linear" | "in_out"}` :
  passe par chaque image clé (Catmull-Rom, vitesse continue) ; `in_out` ralentit au début et à la fin.
- `{"mode": "player"}` : vue du joueur.

Caméras qui visent une **entité affichée** (calculées à chaque image depuis sa position
interpolée, amorties, sans traverser les blocs : la caméra monte ou se décale autour de la
cible avant de se rapprocher) — `actor` (id d'acteur du studio Janus) ou `entity` (id d'entité) :

- `{"mode": "follow", "actor": "p1", "distance": 6, "height": 2.5, "angle": 160, "turn": 0.8}` : derrière / de côté ;
  l'angle suit le corps de la cible avec un lissage à part (`turn`, s).
- `{"mode": "orbit", "actor": "p1", "distance": 8, "height": 3, "start": 0, "speed": 20}`.
- `{"mode": "pov", "actor": "p1"}` : ses yeux, son regard lissé.
- `{"mode": "fixed", "pos": [x, y, z], "actor": "p1"}` : plan fixe qui la regarde.
- Options : `center` (cible tant que l'acteur n'est pas là), `smooth` (0,25 s), `collide` (true), `fov`.
  Si la cible disparaît, la caméra reste sur sa dernière position.

Sur un serveur, les chunks ne sont chargés qu'autour du joueur : placer la caméra près de lui
(ou le téléporter avec `setup`).

## Utilisation en Rust

```rust
let cfg = iris_mcrender::Config::default();
let job = serde_json::json!({"world": {"new": "flat"}, "output": "C:/tmp/a.png",
                              "camera": {"pos": [0, -55, -8], "look": [0, -60, 0]}});
let result = iris_mcrender::render(&cfg, &job, &mut |m| eprintln!("{m}"))?;
```

## Diagnostic

- `mcrender status` : état, GPU, écran ouvert (`screen`) et ce que voit la caméra (`view` :
  position du joueur, mode spectateur, entité qui porte la vue, sa position, bloc, effets).
- `mcrender log [lignes]` : journal du client (changements d'écran pendant un tournage).
- `MCRENDER_JAVA_OPTS="-Dmcrender.debug=true" mcrender start` : journal image par image (ticks
  reçus, position de la vue, nombre d'entités).
- Un serveur qui vient de démarrer est réessayé pendant 20 s (port relayé par WSL pas encore vu).

## Pilotage direct

TCP `127.0.0.1:25790`, une ligne JSON par requête : `{"cmd":"ping"}`, `{"cmd":"render","job":{…}}`
(réponse à la fin du tournage), `{"cmd":"quit"}`.
