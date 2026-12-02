package fr.iris.mcrender;

/**
 * Tournage pas à pas piloté par un serveur Janus (studio de clips, tools/clips de
 * Janus-moteur) : le serveur envoie des messages de chat jamais affichés.
 *
 * <pre>
 * serveur -> caméra  « janus-studio:size LxH »          (ignoré : la taille vient du tournage)
 *                    « janus-studio:start LxH fichier »  la scène commence : on filme
 *                    « janus-studio:t N »                fin du tick N, tous ses paquets sont partis
 *                    « janus-studio:stop »               fin de la scène
 * caméra -> serveur  « /studioready »                   chunks chargés, prête (répété jusqu'au start)
 *                    « /studioack N »                    image du tick N filmée : le serveur peut avancer
 * </pre>
 *
 * Le serveur n'avance que de quelques ticks au-delà du dernier accusé (et coupe le
 * pas à pas après 5 s sans accusé).
 */
public final class StudioSync {
	private static final String PREFIX = "janus-studio:";

	private static volatile boolean started, stopped;
	private static final java.util.Map<String, Integer> ACTORS = new java.util.concurrent.ConcurrentHashMap<>();
	private static volatile long firstMarker = -1, lastMarker = -1, lastMarkerMs;

	private StudioSync() {}

	static void reset() {
		started = false;
		stopped = false;
		firstMarker = -1;
		lastMarker = -1;
		ACTORS.clear();
	}

	/** Entité affichée d'un acteur de la scène (« janus-studio:actor id entité »), ou null. */
	static Integer actorEntity(String id) {
		return ACTORS.get(id);
	}

	/** Fil du rendu (réception du chat). true = message du studio, à ne pas afficher. */
	static boolean onChat(String text) {
		if (!text.startsWith(PREFIX)) return false;
		String body = text.substring(PREFIX.length());
		if (body.startsWith("t ")) {
			try {
				long n = Long.parseLong(body.substring(2).trim());
				if (firstMarker < 0) firstMarker = n;
				lastMarker = Math.max(lastMarker, n);
				lastMarkerMs = System.currentTimeMillis();
			} catch (NumberFormatException ignored) {
				// marqueur illisible
			}
		} else if (body.startsWith("actor ")) {
			String[] p = body.substring(6).trim().split(" ");
			if (p.length == 2) {
				try {
					ACTORS.put(p[0], Integer.parseInt(p[1]));
				} catch (NumberFormatException ignored) {
					// entité illisible
				}
			}
		} else if (body.startsWith("start")) {
			started = true;
		} else if (body.startsWith("stop")) {
			stopped = true;
		}
		return true;
	}

	static boolean started() {
		return started;
	}

	static boolean stopped() {
		return stopped;
	}

	/** Ticks joués (et reçus) depuis le début de la scène. */
	static long markers() {
		return firstMarker < 0 ? 0 : lastMarker - firstMarker + 1;
	}

	/** Numéro serveur du k-ième tick de la scène (k à partir de 1). */
	static long serverTick(long k) {
		return firstMarker + k - 1;
	}

	static long lastMarkerMs() {
		return lastMarkerMs;
	}
}
