# Capture et Spotlight sur Windows

## Périmètre de la revue

Revue du 3 décembre 2026. Pour Capture, la référence est CleanShot X 5.0.4, y compris les fonctions locales de Studio introduites en 5.0. La comparaison porte sur la documentation publique de l’éditeur et sur le code et les exécutables WacOS. Les comptes, l’hébergement et le partage par lien sont hors périmètre à la demande de l’utilisateur. [Fonctions](https://cleanshot.com/features) · [Capture d’image](https://cleanshot.com/screenshots) · [Historique des versions](https://cleanshot.com/changelog)

### Point de départ vérifié sur develop-d83cbf1

| Parcours | Comportement vérifié | Écarts à traiter |
|---|---|---|
| Déclencher une capture | Écran, fenêtre et zone en PNG, région et écran en MP4. Choix des destinations dans le menu caméra. | Raccourcis modifiables par action, capture défilante dans les deux axes, dimensions et proportions précises, reconnaissance locale de texte et de codes QR. |
| Reprendre une capture | Le clic molette sur la caméra ouvre une galerie avec des vignettes PNG et MP4. La vignette d’un PNG ouvre l’éditeur. | Filtrer par type, restaurer la vignette, personnaliser sa position et sa durée, épingler une image de référence avec opacité et verrouillage. |
| Éditer une image | Recadrage et annotation sauvegardés puis relus sur un PNG synthétique. Transparence, résolution et date de création vérifiées. | Masquage opaque, flou et mosaïque, surlignage, numérotation des étapes, composition de plusieurs images, arrière-plans et préréglages, projets rééditables. |
| Enregistrer une démonstration | Fichiers H.264 vérifiés en 4K paysage et portrait, avec une piste AAC sur un fichier témoin. | Vidéo d’une fenêtre isolée, réglages de cadence, GIF, sources audio simultanées, caméra, affichage facultatif du pointeur, des clics et des raccourcis. |
| Monter une vidéo | La galerie ouvre le MP4 dans le lecteur associé. | Découpe, zooms, lissage du curseur, personnalisation des effets, du fond et du cadrage, export d’une copie. Le montage doit conserver l’original. |

### Critères d’usage

Une fonction de Capture doit être accessible depuis l’outil installé. Pour les raccourcis, le test doit couvrir l’usage depuis une autre application, les conflits et le redémarrage. Pour les effets d’image ou de vidéo, la vérification porte sur les pixels et sur le fichier rouvert après export. Une capture de fenêtre doit exclure les autres fenêtres qui la recouvrent. Un projet rééditable et l’image aplatie à partager ont des usages distincts.

### Parcours implémentés sur le fork

| Depuis WacOS | Ce qui a été vérifié |
|---|---|
| Caméra → Raccourcis clavier | Les raccourcis globaux par défaut sont Alt + 1, 2 ou 3 pour photographier un écran, une fenêtre ou une zone. Ajouter Maj déclenche la vidéo correspondante. Le formulaire français permet d’affecter, d’effacer et de rétablir les combinaisons. Un conflit simulé avec un autre programme conserve l’affectation précédente. |
| Caméra → Autres captures | Sélection de texte ou de QR, décodage local et copie. Une fenêtre de test que l’on fait défiler à la verticale ou à l’horizontale a produit un assemblage identique au contenu d’origine. Ce mode demande de faire défiler la zone en laissant une partie de la vue précédente visible. |
| Vignette et historique | Le clic molette sur la caméra ouvre l’historique. Il permet de filtrer les images, vidéos et GIF, restaurer une vignette, épingler une image ou retirer puis réafficher une entrée. Le retrait laisse le fichier en place. Le verrouillage d’une image épinglée laisse passer les clics vers la fenêtre située dessous. |
| Éditeur d’images | Flèches, formes, texte, surlignage, numérotation, projecteur, flou, mosaïque et masque opaque. Les images déposées deviennent des calques repositionnables. Recadrage, redimensionnement exact, arrière-plans et préréglages sont disponibles dans l’éditeur. Les tests ont rouvert un rendu aplati avec masquage et un projet local avec source et calques séparés. Le projet peut contenir l’original, y compris sous un masque. |
| Enregistrement | Captures écran, zone et fenêtre isolée, choix du format et de la cadence, pause et reprise. Le test d’isolation a filmé une fenêtre synthétique rouge entièrement recouverte par une fenêtre bleue. L’enregistrement contenait la fenêtre rouge. Le test de mixage utilise deux sources audio synthétiques. |
| Studio vidéo | L’ouverture d’une vidéo depuis l’historique donne accès au montage, au cadrage, aux zooms, au pointeur, à la caméra et à l’export MP4 ou GIF. Un export MP4 avec caméra synthétique a été relu après retrait de la piste caméra de travail. Un GIF animé a également été décodé. Les tests de webcam et de micro n’ont utilisé aucun périphérique personnel. |

Le moteur OCR utilise les langues disponibles dans Windows. Les supports de travail du Studio sont locaux. Les pistes de caméra et de pointeur servent au montage lorsque leurs options sont activées. La vidéo exportée peut être partagée seule. Le mode présentation sait suspendre les notifications de WacOS. Le démarrage programmatique d’une session de concentration Windows complète est une fonctionnalité à accès restreint. [Documentation Microsoft](https://learn.microsoft.com/en-us/uwp/api/windows.ui.shell.focussessionmanager.trystartfocussession)

Le format image par défaut reste le PNG. Le JPEG se choisit avec sa qualité dans les options de Capture. En JPEG, la transparence est composée sur blanc. Un test a vérifié la signature JPEG, les dimensions et la résolution du fichier à sa réouverture. Pour le glisser-déposer depuis l’éditeur, une cible OLE locale a reçu un unique PNG aplati, avec masque opaque et sans métadonnées textuelles ou EXIF. La remise des données à la cible a été vérifiée indépendamment du déplacement physique de la souris vers une autre application.

Le Studio peut retirer plusieurs intervalles à l’intérieur d’une vidéo et annuler une coupe. Un essai avec trois scènes et du son synthétiques a vérifié les deux passages conservés, la continuité du son à la jonction et le résultat des exports MP4 et GIF. Le suivi du pointeur, les clics, la caméra et l’affichage des combinaisons de touches sont optionnels. Les combinaisons affichées sont incrustées pendant l’enregistrement.

## Spotlight

Alfred documente les actions contextuelles sur un résultat et les recherches de fichiers par mot-clé. Raycast propose aussi un catalogue de commandes utilisables au clavier. Pour WacOS, les cas prioritaires sont la recherche indexée, les actions sur fichiers et l’identification d’un processus par nom, PID ou port local. [Alfred](https://www.alfredapp.com/help/features/) · [Raycast](https://www.raycast.com/)

Le Spotlight de départ tient déjà son propre index de noms en mémoire, le sauvegarde sur disque et écoute les changements du système de fichiers. Il peut aussi interroger Windows Search. Il apprend quelles applications sont ouvertes et adapte son interface aux thèmes de WacOS. La mesure de performance doit distinguer le premier affichage, une recherche sur index chaud et le comportement si Windows Search est indisponible. Une réponse arrivée en retard ne doit pas remplacer les résultats de la saisie suivante.

Pour arrêter le propriétaire d’un port, le lanceur doit afficher le nom, le PID et l’adresse locale avant confirmation. Il doit revérifier l’identité du processus et la possession du port au moment de l’arrêt. Les essais de terminaison utilisent exclusivement un processus témoin créé pour le test.

### Résultats de la revue de Spotlight

| Vérification | Résultat observé |
|---|---|
| Recherche par port | Deux processus témoins partageaient le même numéro de port. L’un écoutait en TCP et l’autre avait ouvert une socket UDP. Spotlight a identifié les adresses IPv4 et IPv6. Après sélection et confirmation du processus TCP, le témoin UDP était toujours actif. |
| Changement de cible | Une date de création différente, un PID invalide ou un port qui n’appartenait plus au processus ont empêché l’arrêt. La vérification de l’identité et l’arrêt utilisent le même handle Windows. |
| Recherche de fichier pendant la frappe | Sur un index de 3 015 875 entrées, 126 requêtes ont reproduit une saisie progressive et des retours arrière. Les chemins, les scores et l’ordre des résultats ont été comparés entre les deux modes. |
| Temps du moteur sur cet essai | Sans réutiliser les résultats intermédiaires, médiane de 56,13 ms et 95ᵉ percentile de 77,59 ms. Avec le cache de préfixes, médiane de 0,42 ms et 95ᵉ percentile de 68,27 ms. Ces mesures excluent le délai de saisie de 45 ms et le rendu de la fenêtre. Une nouvelle recherche sans préfixe réutilisable parcourt l’index. |

Le panneau **Actions** s’ouvre au clavier avec **Ctrl + K**. Sur un fichier, il propose l’ouverture, l’affichage dans le Finder et la copie du chemin. Sur un processus, il propose aussi la copie du PID et l’arrêt avec confirmation. Les commandes locales acceptent notamment `processus node`, `pid 1234`, `port 3000` et `kill port 3000`. [Actions dans Alfred](https://www.alfredapp.com/help/features/) · [Recherche de fichiers dans Raycast](https://manual.raycast.com/file-search)

Les commandes **liens** et **extraits** ouvrent deux bibliothèques locales. Un lien rapide peut contenir `{query}`. Le lanceur encode la saisie avant d’ouvrir l’URL. Un extrait peut contenir plusieurs lignes et se copie dans le presse-papiers sur demande. Les essais ont couvert la persistance du texte Unicode, le changement de mot-clé et la suppression d’une entrée.
