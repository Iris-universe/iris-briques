package fr.iris.mcrender;

import java.util.List;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.locks.LockSupport;

import net.fabricmc.fabric.api.networking.v1.ServerPlayNetworking;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerPlayer;

/**
 * Pas à pas entre le client (qui filme) et le serveur intégré (qui joue le monde).
 *
 * Le client autorise des ticks (grant) au rythme du film ; le serveur en joue un par
 * autorisation (MinecraftServerMixin), exécute les commandes prévues pour ce tick,
 * puis envoie un marqueur (TickPayload) par la connexion du joueur. Le marqueur
 * arrive APRÈS tous les paquets du tick : quand le client l'a reçu, il peut avancer
 * son horloge sans rien rater.
 */
public final class Lockstep {
	private static volatile boolean active;
	private static final AtomicLong GRANTED = new AtomicLong();
	private static final AtomicLong TAKEN = new AtomicLong();
	private static final AtomicLong MARKERS = new AtomicLong();
	private static volatile boolean permittedTick;
	private static long ticksDone;        // fil du serveur
	private static List<Job.Event> events = List.of();
	private static int nextEvent;

	private Lockstep() {}

	public static void start(List<Job.Event> evs) {
		GRANTED.set(0);
		TAKEN.set(0);
		MARKERS.set(0);
		ticksDone = 0;
		permittedTick = false;
		events = evs;
		nextEvent = 0;
		active = true;
	}

	public static void stop() {
		active = false;
	}

	public static boolean active() {
		return active;
	}

	public static boolean permitAvailable() {
		return TAKEN.get() < GRANTED.get();
	}

	/** Client : le film a besoin de {@code total} ticks serveur depuis le début. */
	public static void grant(long total) {
		GRANTED.accumulateAndGet(total, Math::max);
	}

	/** Client : ticks serveur joués ET reçus. */
	public static long markers() {
		return MARKERS.get();
	}

	static void onMarker(long tick) {
		MARKERS.accumulateAndGet(tick, Math::max);
	}

	/** Serveur, avant un tick : attendre l'autorisation. */
	public static void takePermit(MinecraftServer server) {
		while (active && server.isRunning() && !permitAvailable()) LockSupport.parkNanos(100_000L);
		if (!active || !permitAvailable()) return;
		TAKEN.incrementAndGet();
		permittedTick = true;
	}

	static void onServerTickStart(MinecraftServer server) {
		if (!active || !permittedTick) return;
		long tick = ticksDone + 1;
		// Commande à t secondes : jouée au début du tick floor(t*20)+1.
		while (nextEvent < events.size() && (long) Math.floor(events.get(nextEvent).t() * 20) + 1 <= tick) {
			Director.runServerCommand(server, events.get(nextEvent).command());
			nextEvent++;
		}
	}

	static void onServerTickEnd(MinecraftServer server) {
		if (!permittedTick) return;
		permittedTick = false;
		ticksDone++;
		TickPayload marker = new TickPayload(ticksDone);
		for (ServerPlayer p : server.getPlayerList().getPlayers()) ServerPlayNetworking.send(p, marker);
	}
}
