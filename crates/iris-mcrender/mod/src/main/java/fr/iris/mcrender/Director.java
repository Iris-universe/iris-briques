package fr.iris.mcrender;

import java.io.IOException;
import java.nio.file.FileVisitResult;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.SimpleFileVisitor;
import java.nio.file.StandardCopyOption;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentLinkedQueue;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mojang.blaze3d.platform.Window;
import com.mojang.blaze3d.systems.RenderSystem;

import fr.iris.mcrender.mixin.BackupConfirmScreenAccessor;
import fr.iris.mcrender.mixin.ConfirmScreenAccessor;
import fr.iris.mcrender.mixin.DeltaTrackerTimerAccessor;

import net.minecraft.client.CameraType;
import net.minecraft.client.CloudStatus;
import net.minecraft.client.DeltaTracker;
import net.minecraft.client.InactivityFpsLimit;
import net.minecraft.client.Minecraft;
import net.minecraft.client.Options;
import net.minecraft.client.gui.screens.BackupConfirmScreen;
import net.minecraft.client.gui.screens.ConfirmScreen;
import net.minecraft.client.gui.screens.ConnectScreen;
import net.minecraft.client.gui.screens.DisconnectedScreen;
import net.minecraft.client.gui.screens.Screen;
import net.minecraft.client.gui.screens.TitleScreen;
import net.minecraft.client.multiplayer.ServerData;
import net.minecraft.client.multiplayer.resolver.ServerAddress;
import net.minecraft.client.player.LocalPlayer;
import net.minecraft.client.server.IntegratedServer;
import net.minecraft.commands.CommandSource;
import net.minecraft.network.chat.Component;
import net.minecraft.server.MinecraftServer;
import net.minecraft.sounds.SoundSource;
import net.minecraft.util.Util;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.phys.Vec3;

/**
 * Le réalisateur : enchaîne, sur le fil du rendu, chaque tournage reçu par Control.
 *
 * IDLE -> LOADING (ouvre le monde / rejoint le serveur) -> SETUP (commandes de départ)
 * -> WARMUP (caméra en place, chunks chargés et construits) -> RECORDING -> FINISHING.
 *
 * Pas à pas (monde = serveur intégré) : une image n'est enregistrée qu'une fois tous
 * les chunks visibles construits ; le temps du film n'avance qu'après. Temps réel
 * (vrai serveur) : on enregistre l'horloge, en dupliquant des images si le PC rame.
 */
public final class Director {
	private enum State { IDLE, LOADING, SETUP, WARMUP, RECORDING, FINISHING }

	private record Pending(Job job, CompletableFuture<JsonObject> result) {}

	private static final long LOAD_TIMEOUT_MS = 180_000, MAX_HOLD_MS = 3_000;
	private static final String SCENE_ID = "mcrender-scene";

	private static final ConcurrentLinkedQueue<Pending> QUEUE = new ConcurrentLinkedQueue<>();
	private static volatile State state = State.IDLE;
	private static volatile boolean ready;
	private static volatile String gpu, screenName;
	private static Pending current;
	private static long stateSince, jobStartNanos;
	private static String placeKey;              // monde / serveur ouvert en ce moment
	private static boolean leaveWhenIdle, busy;
	private static CompletableFuture<?> setupDone;
	private static volatile boolean openFailed;
	private static final List<String> MESSAGES = Collections.synchronizedList(new ArrayList<>());

	// Tournage
	private static Recorder recorder;
	private static long offsetMs, lastGameMs = Long.MIN_VALUE, baseMs;
	private static int frame, firstCaptured, lastFrame, captured;
	private static boolean pendingCapture;
	private static long holdSince, recordStartNanos;
	private static int holds, nextClientEvent;
	private static long lastStudioAck, lastReadyMs, unsettledMs, lastConnectMs;

	private Director() {}

	public static CompletableFuture<JsonObject> submit(Job job) {
		CompletableFuture<JsonObject> f = new CompletableFuture<>();
		QUEUE.add(new Pending(job, f));
		return f;
	}

	public static String state() {
		return state.name().toLowerCase();
	}

	public static boolean ready() {
		return ready;
	}

	public static String gpu() {
		return gpu;
	}

	/** Ce que voit la caméra (joueur, entité de la vue, bloc, effets) : diagnostic d'une image ratée. */
	public static JsonObject view() {
		return view;
	}

	private static volatile JsonObject view = new JsonObject();
	private static int viewFrames;

	private static void snapshotView(Minecraft mc) {
		if (++viewFrames % 15 != 0) return;
		JsonObject v = new JsonObject();
		if (mc.player != null && mc.level != null) {
			v.addProperty("player", String.format(java.util.Locale.ROOT, "%.2f %.2f %.2f", mc.player.getX(), mc.player.getY(), mc.player.getZ()));
			v.addProperty("spectator", mc.player.isSpectator());
			v.addProperty("gameMode", String.valueOf(mc.player.gameMode()));
			net.minecraft.world.entity.Entity cam = mc.getCameraEntity();
			v.addProperty("cameraEntity", cam == null ? "null" : cam == mc.player ? "player" : cam.getType().toString());
			Vec3 c = mc.gameRenderer.getMainCamera().position();
			v.addProperty("camera", String.format(java.util.Locale.ROOT, "%.2f %.2f %.2f", c.x, c.y, c.z));
			net.minecraft.core.BlockPos bp = net.minecraft.core.BlockPos.containing(c);
			v.addProperty("block", mc.level.getBlockState(bp).toString());
			v.addProperty("chunkLoaded", mc.level.hasChunk(bp.getX() >> 4, bp.getZ() >> 4));
			JsonArray fx = new JsonArray();
			for (var e : mc.player.getActiveEffects()) fx.add(e.toString());
			v.add("effects", fx);
		}
		view = v;
	}

	/** Écran ouvert (nom de classe) ou null : utile pour comprendre un tournage raté. */
	public static String screen() {
		return screenName;
	}

	public static boolean filming() {
		return state != State.IDLE;
	}

	public static boolean nightVision() {
		Pending p = current;
		return p != null && p.job.nightVision && state != State.IDLE;
	}

	/** Entité à ne pas afficher (la caméra est dans sa tête : vue subjective), ou -1. */
	public static int hiddenEntity() {
		Pending p = current;
		return p != null && state != State.IDLE ? p.job.camera.hiddenEntity() : -1;
	}

	/** La vue n'est pas les yeux du joueur : caméra scriptée, ou vue attachée à une autre entité. */
	public static boolean viewDetached() {
		Minecraft mc = Minecraft.getInstance();
		return filming() && (lastPose != null || (mc.player != null && mc.getCameraEntity() != mc.player));
	}

	// ── Horloge du jeu (DeltaTrackerTimerMixin) ──────────────────────────────

	public static long gameTimeMs(long realMs) {
		long t = realMs + offsetMs;
		Pending p = current;
		if (state == State.RECORDING && p != null && stepped(p.job)) {
			Job j = p.job;
			if (!pendingCapture && frame < lastFrame) {
				int next = frame + 1;
				long ticks = (long) next * 20 / j.fps;
				if (j.lockstep) Lockstep.grant(ticks);
				if ((j.lockstep ? Lockstep.markers() : StudioSync.markers()) >= ticks) {
					frame = next;
					pendingCapture = true;
					holdSince = Util.getMillis();
					if (j.studio) studioAck(Minecraft.getInstance(), ticks);
				}
			}
			t = baseMs + (long) frame * 1000 / j.fps;
		}
		if (t < lastGameMs) t = lastGameMs;   // jamais en arrière
		lastGameMs = t;
		return t;
	}

	// ── Caméra (CameraMixin) ─────────────────────────────────────────────────

	private static volatile CameraPath.Pose lastPose;

	/** Pose de la caméra pour l'image en cours de rendu (CameraMixin, avec la fraction de tick). */
	public static CameraPath.Pose cameraPose(float partial) {
		Pending p = current;
		if (p == null || !p.job.camera.scripted()) return lastPose = null;
		CameraPath.Pose pose = switch (state) {
			case WARMUP -> p.job.camera.at(0, partial);
			case RECORDING, FINISHING -> p.job.camera.at(filmTime(p.job), partial);
			default -> null;
		};
		return lastPose = pose;
	}

	/** Dernière pose calculée pour une image (champ de vision, joueur qui suit la caméra). */
	public static CameraPath.Pose cameraPose() {
		return state == State.IDLE ? null : lastPose;
	}

	/** Pas à pas : serveur intégré retenu, ou serveur Janus du studio. */
	private static boolean stepped(Job j) {
		return j.lockstep || j.studio;
	}

	/** Studio Janus : les {@code ticks} premiers ticks de la scène sont couverts par le film. */
	private static void studioAck(Minecraft mc, long ticks) {
		if (ticks < 1 || mc.player == null) return;
		long ack = StudioSync.serverTick(ticks);
		if (ack > lastStudioAck) {
			lastStudioAck = ack;
			mc.player.connection.sendCommand("studioack " + ack);
		}
	}

	private static double filmTime(Job j) {
		if (stepped(j)) return (double) frame / j.fps;
		return Math.min(j.duration, (Util.getNanos() - recordStartNanos) / 1e9);
	}

	/** Début de chaque tick client : le joueur (spectateur) suit la caméra pour que les chunks se chargent autour d'elle. */
	static void onClientTick(Minecraft mc) {
		Pending p = current;
		if (p == null || (p.job.server != null && !p.job.studio) || !p.job.spectator) return;
		if (state != State.WARMUP && state != State.RECORDING) return;
		CameraPath.Pose pose = cameraPose();
		LocalPlayer pl = mc.player;
		if (pose == null || pl == null || !pl.isSpectator()) return;
		double y = pose.y() - pl.getEyeHeight();
		pl.setPos(pose.x(), y, pose.z());
		pl.xo = pose.x();
		pl.yo = y;
		pl.zo = pose.z();
		pl.setDeltaMovement(Vec3.ZERO);
		pl.setYRot(pose.yaw());
		pl.setXRot(pose.pitch());
		pl.getAbilities().flying = true;
	}

	// ── Boucle (MinecraftMixin, après chaque image) ──────────────────────────

	public static void onFrameRendered() {
		if (busy) return;   // disconnect() et les chargements rendent des images eux-mêmes
		busy = true;
		Minecraft mc = Minecraft.getInstance();
		try {
			if (gpu == null) gpu = RenderSystem.getDevice().getRenderer() + " (" + RenderSystem.getDevice().getVendor() + ")";
			ready = mc.getOverlay() == null && mc.isGameLoadFinished();
			snapshotView(mc);
			String sc = mc.getOverlay() != null ? mc.getOverlay().getClass().getSimpleName()
					: mc.screen != null ? mc.screen.getClass().getName() : null;
			if (!java.util.Objects.equals(sc, screenName)) {
				screenName = sc;
				if (state != State.IDLE) McRender.LOGGER.info("[mcrender] écran ({}) : {}", state, sc);
			}
			step(mc);
		} catch (Throwable t) {
			McRender.LOGGER.error("[mcrender] tournage interrompu", t);
			fail(mc, t.getMessage() != null ? t.getMessage() : t.toString());
		} finally {
			busy = false;
		}
	}

	private static void step(Minecraft mc) throws IOException {
		switch (state) {
			case IDLE -> {
				if (!ready) return;
				Pending p = QUEUE.poll();
				if (p != null) {
					begin(mc, p);
				} else if (leaveWhenIdle && Util.getMillis() - stateSince > 1000) {
					leave(mc);
				}
			}
			case LOADING -> loading(mc);
			case SETUP -> {
				if (setupDone == null || setupDone.isDone()) {
					setupDone = null;
					setState(State.WARMUP);
				}
			}
			case WARMUP -> warmup(mc);
			case RECORDING -> recording(mc);
			case FINISHING -> finishing(mc);
		}
	}

	private static void setState(State s) {
		if (s == State.IDLE) lastPose = null;
		state = s;
		stateSince = Util.getMillis();
	}

	private static void begin(Minecraft mc, Pending p) throws IOException {
		current = p;
		jobStartNanos = Util.getNanos();
		MESSAGES.clear();
		openFailed = false;
		StudioSync.reset();
		unsettledMs = Util.getMillis();
		lastStudioAck = 0;
		lastReadyMs = 0;
		Job j = p.job;
		applyOptions(mc, j);
		resize(mc, j.width, j.height);
		String key = j.placeKey();
		boolean connected = mc.getConnection() != null && mc.getConnection().getConnection().isConnected();
		if (j.reuse && key.equals(placeKey) && mc.level != null && mc.player != null && connected) {
			leaveWhenIdle = false;
			startSetup(mc);
			return;
		}
		if (mc.level != null || mc.getConnection() != null) leave(mc);
		leaveWhenIdle = false;
		placeKey = key;
		setState(State.LOADING);
		if (j.server != null) {
			connect(mc, j.server);
			return;
		}
		Path dir = mc.getLevelSource().getBaseDir().resolve(SCENE_ID);
		deleteTree(dir);
		if (j.newWorld != null) {
			LevelSettings settings = new LevelSettings("McRender", GameType.SPECTATOR, LevelSettings.DifficultySettings.DEFAULT, true,
					WorldDataConfiguration.DEFAULT);
			WorldOptions options = new WorldOptions(j.seed, j.newWorld.equals("normal"), false);
			mc.createWorldOpenFlows().createFreshLevel(SCENE_ID, settings, options,
					j.newWorld.equals("flat") ? WorldPresets::createFlatWorldDimensions : WorldPresets::createNormalWorldDimensions,
					new TitleScreen());
		} else {
			Path src = Path.of(j.world);
			if (!Files.isRegularFile(src.resolve("level.dat"))) throw new IOException("pas de level.dat dans " + src);
			copyTree(src, dir);
			mc.createWorldOpenFlows().openWorld(SCENE_ID, () -> openFailed = true);
		}
	}

	private static void loading(Minecraft mc) {
		Screen s = mc.screen;
		long elapsed = Util.getMillis() - stateSince;
		// Questions du chargement d'une copie : toujours oui (sauvegarde inutile, copie jetable).
		if (s instanceof BackupConfirmScreen b) {
			((BackupConfirmScreenAccessor) b).mcrender$onProceed().proceed(false, false);
			return;
		}
		if (s instanceof ConfirmScreen c) {
			((ConfirmScreenAccessor) c).mcrender$callback().accept(true);
			return;
		}
		if (s instanceof DisconnectedScreen) {
			// Serveur qui vient de démarrer (ou port relayé par WSL pas encore vu) : on réessaie.
			if (current.job.server != null && elapsed < 20_000) {
				if (Util.getMillis() - lastConnectMs > 1000) connect(mc, current.job.server);
				return;
			}
			throw new IllegalStateException("connexion refusée ou perdue (" + s.getTitle().getString() + ")");
		}
		if (openFailed || (elapsed > 3000 && mc.level == null && s instanceof TitleScreen)) {
			throw new IllegalStateException("impossible d'ouvrir " + current.job.placeKey());
		}
		if (elapsed > LOAD_TIMEOUT_MS) throw new IllegalStateException("chargement trop long (" + current.job.placeKey() + ")");
		if (mc.level == null || mc.player == null) return;
		// Sur un serveur, un menu peut s'ouvrir à l'arrivée : on le ferme (il serait filmé).
		if (s == null || (current.job.server != null && elapsed > 4000)) startSetup(mc);
	}

	private static void connect(Minecraft mc, String server) {
		lastConnectMs = Util.getMillis();
		ServerData data = new ServerData("McRender", server, ServerData.Type.OTHER);
		data.setResourcePackStatus(ServerData.ServerPackStatus.ENABLED);   // pack du serveur accepté sans question
		ConnectScreen.startConnecting(new TitleScreen(), mc, ServerAddress.parseString(server), data, false, null);
	}

	private static void startSetup(Minecraft mc) {
		Job j = current.job;
		if (j.server == null) {
			IntegratedServer server = mc.getSingleplayerServer();
			if (server == null) throw new IllegalStateException("pas de serveur intégré");
			List<String> commands = new ArrayList<>();
			if (j.spectator) commands.add("gamemode spectator @a");
			commands.addAll(j.setup);
			setupDone = server.submit(() -> {
				for (String c : commands) runServerCommand(server, c);
			});
		} else {
			if (mc.screen != null) mc.setScreen(null);
			for (String c : j.setup) sendClientCommand(mc, c);
			setupDone = null;
		}
		setState(State.SETUP);
	}

	private static void warmup(Minecraft mc) throws IOException {
		Job j = current.job;
		if (mc.level == null || mc.player == null) throw new IllegalStateException("monde fermé pendant la préparation");
		if (mc.screen != null && j.server != null) mc.setScreen(null);
		long elapsed = Util.getMillis() - stateSince;
		resize(mc, j.width, j.height);   // si le chargement a remis la taille de la fenêtre
		if (j.studio && StudioSync.started()) {   // la scène a commencé : on filme, prêt ou non
			beginRecording(mc);
			return;
		}
		// Prête = ni rechargement des ressources (pack du serveur) ni menu, chunks chargés et
		// construits, et tout ça stable depuis 1 s (un pack reçu à l'arrivée recharge tout).
		boolean calm = mc.getOverlay() == null && mc.screen == null && chunksAroundCamera(mc) && mc.levelRenderer.hasRenderedAllSections();
		if (!calm) unsettledMs = Util.getMillis();
		if (elapsed < j.warmup * 1000) return;
		boolean settled = calm && Util.getMillis() - unsettledMs >= 1000;
		if (!j.studio) {
			if (settled || elapsed > j.warmup * 1000 + 30_000) beginRecording(mc);
			return;
		}
		// Studio : « prête » (répété : le plugin a pu être rechargé entre-temps), puis attendre le départ.
		if ((settled || elapsed > j.warmup * 1000 + 30_000) && Util.getMillis() - lastReadyMs > 2000) {
			lastReadyMs = Util.getMillis();
			mc.player.connection.sendCommand("studioready");
		}
		if (elapsed > j.warmup * 1000 + 120_000) throw new IllegalStateException("le studio n'a pas lancé la scène (janus-studio:start jamais reçu)");
	}

	private static boolean chunksAroundCamera(Minecraft mc) {
		CameraPath.Pose pose = cameraPose();
		double x = pose != null ? pose.x() : mc.player.getX(), z = pose != null ? pose.z() : mc.player.getZ();
		int cx = (int) Math.floor(x) >> 4, cz = (int) Math.floor(z) >> 4;
		int r = Math.min(2, current.job.renderDistance - 1);
		for (int dx = -r; dx <= r; dx++) {
			for (int dz = -r; dz <= r; dz++) {
				if (!mc.level.hasChunk(cx + dx, cz + dz)) return false;
			}
		}
		return true;
	}

	private static void beginRecording(Minecraft mc) throws IOException {
		Job j = current.job;
		recorder = Recorder.open(j, j.width, j.height);
		int frames = (int) Math.round(j.duration * j.fps);
		firstCaptured = j.still() ? frames : 0;
		lastFrame = j.still() ? frames : Math.max(1, frames) - 1;
		if (j.studio) lastFrame += 60 * j.fps;   // studio : c'est « janus-studio:stop » qui finit la scène
		frame = 0;
		captured = 0;
		holds = 0;
		nextClientEvent = 0;
		pendingCapture = true;
		holdSince = Util.getMillis();
		baseMs = lastGameMs;
		if (mc.getDeltaTracker() instanceof DeltaTracker.Timer timer) {
			((DeltaTrackerTimerAccessor) timer).mcrender$setLastMs(baseMs);
			((DeltaTrackerTimerAccessor) timer).mcrender$setResidual(0);
		}
		recordStartNanos = Util.getNanos();
		if (j.lockstep) Lockstep.start(j.events);
		setState(State.RECORDING);
		McRender.LOGGER.info("[mcrender] tournage : {} image(s) {}x{} à {} i/s -> {}", lastFrame - firstCaptured + 1, j.width, j.height,
				j.fps, recorder.output());
	}

	private static void recording(Minecraft mc) {
		Job j = current.job;
		if (recorder.error() != null) throw new IllegalStateException(recorder.error());
		if (mc.level == null) throw new IllegalStateException("monde fermé pendant le tournage");
		if (stepped(j)) {
			if (j.studio) {
				while (nextClientEvent < j.events.size() && j.events.get(nextClientEvent).t() <= (double) frame / j.fps) {
					sendClientCommand(mc, j.events.get(nextClientEvent++).command());
				}
			}
			if (!pendingCapture) {
				if (studioOver(j)) {
					finishRecording();
				} else if (Util.getMillis() - holdSince > 20_000) {
					throw new IllegalStateException(j.studio ? "le serveur du studio n'envoie plus ses ticks" : "le serveur intégré ne joue plus ses ticks");
				}
				return;
			}
			if (!mc.levelRenderer.hasRenderedAllSections() && Util.getMillis() - holdSince < MAX_HOLD_MS) {
				holds++;   // chunks pas encore construits : on rend encore le même instant
				return;
			}
			if (frame >= firstCaptured) {
				recorder.capture(mc.getMainRenderTarget(), 1);
				captured++;
			}
			if (Boolean.getBoolean("mcrender.debug") && frame % 15 == 0) {
				net.minecraft.world.entity.Entity ce = mc.getCameraEntity();
				Vec3 cp = mc.gameRenderer.getMainCamera().position();
				McRender.LOGGER.info("[mcrender] image {} : ticks reçus {} (lockstep {}), vue {}#{} {} {} {}, entités {}", frame,
						j.studio ? StudioSync.markers() : Lockstep.markers(), j.lockstep, ce == null ? "?" : ce.getType().toShortString(),
						ce == null ? 0 : ce.getId(), Math.round(cp.x * 100) / 100.0, Math.round(cp.y * 100) / 100.0, Math.round(cp.z * 100) / 100.0,
						mc.level.getEntityCount());
				for (net.minecraft.world.entity.player.Player pl : mc.level.players()) {
					if (pl == mc.player) continue;
					net.minecraft.core.BlockPos f = pl.blockPosition();
					StringBuilder col = new StringBuilder();
					for (int dy = -1; dy <= 3; dy++) {
						String id = mc.level.getBlockState(f.above(dy)).getBlock().getDescriptionId();
						col.append(' ').append(f.getY() + dy).append('=').append(id.substring(id.lastIndexOf('.') + 1));
					}
					McRender.LOGGER.info("[mcrender]   acteur {} {} {} {} pose {} :{}", pl.getScoreboardName(),
							Math.round(pl.getX() * 100) / 100.0, Math.round(pl.getY() * 100) / 100.0, Math.round(pl.getZ() * 100) / 100.0,
							pl.getPose(), col);
				}
			}
			pendingCapture = false;
			if (frame >= lastFrame || studioOver(j)) finishRecording();
			return;
		}
		double elapsed = (Util.getNanos() - recordStartNanos) / 1e9;
		while (nextClientEvent < j.events.size() && j.events.get(nextClientEvent).t() <= elapsed) {
			sendClientCommand(mc, j.events.get(nextClientEvent++).command());
		}
		if (j.still()) {
			if (elapsed >= j.duration) {
				recorder.capture(mc.getMainRenderTarget(), 1);
				captured = 1;
				finishRecording();
			}
			return;
		}
		int total = lastFrame + 1;
		int due = Math.min(total, (int) Math.floor(elapsed * j.fps) + 1);
		if (due > captured) {
			recorder.capture(mc.getMainRenderTarget(), due - captured);
			captured = due;
		}
		if (captured >= total) finishRecording();
	}

	/** Studio : scène finie et plus aucun tick reçu à filmer. */
	private static boolean studioOver(Job j) {
		return j.studio && StudioSync.stopped() && (long) (frame + 1) * 20 / j.fps > StudioSync.markers();
	}

	private static void finishRecording() {
		Lockstep.stop();
		offsetMs = lastGameMs - Util.getMillis();   // l'horloge du jeu reprend sans saut
		setState(State.FINISHING);
	}

	private static void finishing(Minecraft mc) {
		recorder.pollFinish();
		if (!recorder.done()) {
			if (Util.getMillis() - stateSince > 120_000) throw new IllegalStateException("l'encodage ne se termine pas");
			return;
		}
		if (recorder.error() != null) throw new IllegalStateException(recorder.error());
		Job j = current.job;
		JsonObject r = new JsonObject();
		r.addProperty("ok", true);
		r.addProperty("output", recorder.output().toString());
		r.addProperty("frames", recorder.framesWritten());
		r.addProperty("width", j.width);
		r.addProperty("height", j.height);
		r.addProperty("fps", j.fps);
		r.addProperty("duration", j.still() ? 0 : (double) (j.studio ? captured : lastFrame + 1) / j.fps);
		r.addProperty("mode", j.lockstep ? "lockstep" : j.studio ? "janus-studio" : "realtime");
		r.addProperty("seconds", Math.round((Util.getNanos() - jobStartNanos) / 1e7) / 100.0);
		r.addProperty("recordSeconds", Math.round((Util.getNanos() - recordStartNanos) / 1e7) / 100.0);
		r.addProperty("holds", holds);
		r.addProperty("gpu", gpu);
		r.add("messages", messages());
		Pending p = current;
		current = null;
		recorder = null;
		leaveWhenIdle = !j.reuse;
		setState(State.IDLE);
		p.result.complete(r);
	}

	private static void fail(Minecraft mc, String error) {
		Lockstep.stop();
		if (recorder != null) recorder.abort();
		recorder = null;
		if (state == State.RECORDING) offsetMs = lastGameMs - Util.getMillis();
		Pending p = current;
		current = null;
		setupDone = null;
		leaveWhenIdle = true;
		setState(State.IDLE);
		if (p != null) {
			JsonObject r = new JsonObject();
			r.addProperty("ok", false);
			r.addProperty("error", error);
			r.add("messages", messages());
			p.result.complete(r);
		}
	}

	private static JsonArray messages() {
		JsonArray a = new JsonArray();
		synchronized (MESSAGES) {
			for (String m : MESSAGES) a.add(m);
		}
		return a;
	}

	private static void leave(Minecraft mc) {
		leaveWhenIdle = false;
		placeKey = null;
		if (mc.level != null || mc.getConnection() != null) mc.disconnect(new TitleScreen(), false);
	}

	// ── Commandes ────────────────────────────────────────────────────────────

	/** Fil du serveur intégré. Les réponses (et erreurs) des commandes reviennent dans le résultat. */
	static void runServerCommand(MinecraftServer server, String command) {
		String c = command.startsWith("/") ? command.substring(1) : command;
		CommandSource sink = new CommandSource() {
			@Override
			public void sendSystemMessage(Component message) {
				MESSAGES.add(c + " -> " + message.getString());
			}

			@Override
			public boolean acceptsSuccess() {
				return true;
			}

			@Override
			public boolean acceptsFailure() {
				return true;
			}

			@Override
			public boolean shouldInformAdmins() {
				return false;
			}
		};
		server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSource(sink), c);
	}

	private static void sendClientCommand(Minecraft mc, String command) {
		if (mc.player == null) return;
		String c = command.startsWith("/") ? command.substring(1) : command;
		mc.player.connection.sendCommand(c);
		MESSAGES.add(c + " -> envoyée au serveur");
	}

	// ── Réglages ─────────────────────────────────────────────────────────────

	private static void applyOptions(Minecraft mc, Job j) {
		Options o = mc.options;
		o.hideGui = true;
		o.pauseOnLostFocus = false;
		o.setCameraType(CameraType.FIRST_PERSON);
		o.fov().set(Math.clamp((int) j.fov, 30, 110));
		o.fovEffectScale().set(0.0);
		o.screenEffectScale().set(0.0);
		o.damageTiltStrength().set(0.0);
		o.bobView().set(false);
		o.chunkSectionFadeInTime().set(0.0);
		o.renderDistance().set(j.renderDistance);
		o.enableVsync().set(false);
		o.framerateLimit().set(260);
		o.inactivityFpsLimit().set(InactivityFpsLimit.MINIMIZED);
		o.getSoundSourceOptionInstance(SoundSource.MASTER).set(0.0);
		if (j.clouds != null) o.cloudStatus().set(j.clouds ? CloudStatus.FANCY : CloudStatus.OFF);
		if (j.brightness >= 0) o.gamma().set(j.brightness);
	}

	/** Taille de l'image indépendante de la fenêtre (cachée) : la texture principale prend la taille du film. */
	private static void resize(Minecraft mc, int w, int h) {
		Window win = mc.getWindow();
		if (win.getWidth() != w || win.getHeight() != h) {
			win.setWidth(w);
			win.setHeight(h);
			mc.resizeGui();
		}
		// Directement : le drapeau « redimensionnée » de la fenêtre est remis à zéro au début
		// de chaque boucle, avant que le rendu ne le lise.
		if (mc.getMainRenderTarget().width != w || mc.getMainRenderTarget().height != h) mc.gameRenderer.resize(w, h);
	}

	// ── Fichiers ─────────────────────────────────────────────────────────────

	private static void copyTree(Path src, Path dst) throws IOException {
		Files.walkFileTree(src, new SimpleFileVisitor<>() {
			@Override
			public FileVisitResult preVisitDirectory(Path dir, BasicFileAttributes attrs) throws IOException {
				Files.createDirectories(dst.resolve(src.relativize(dir).toString()));
				return FileVisitResult.CONTINUE;
			}

			@Override
			public FileVisitResult visitFile(Path file, BasicFileAttributes attrs) throws IOException {
				if (!file.getFileName().toString().equals("session.lock")) {
					Files.copy(file, dst.resolve(src.relativize(file).toString()), StandardCopyOption.REPLACE_EXISTING);
				}
				return FileVisitResult.CONTINUE;
			}
		});
	}

	private static void deleteTree(Path dir) throws IOException {
		if (!Files.exists(dir)) return;
		Files.walkFileTree(dir, new SimpleFileVisitor<>() {
			@Override
			public FileVisitResult visitFile(Path file, BasicFileAttributes attrs) throws IOException {
				Files.delete(file);
				return FileVisitResult.CONTINUE;
			}

			@Override
			public FileVisitResult postVisitDirectory(Path d, IOException e) throws IOException {
				Files.delete(d);
				return FileVisitResult.CONTINUE;
			}
		});
	}
}
