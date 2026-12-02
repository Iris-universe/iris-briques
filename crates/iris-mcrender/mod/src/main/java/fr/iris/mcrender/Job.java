package fr.iris.mcrender;

import java.util.ArrayList;
import java.util.List;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;

/**
 * Un tournage (cf. README de la brique pour le format complet).
 *
 * <pre>
 * { "world": "C:/.../monde" | {"new": "flat"|"normal", "seed": 1},   ou   "server": "127.0.0.1:25565",
 *   "output": "C:/.../clip.mp4" | ".png",
 *   "size": [1280, 720], "fps": 30, "duration": 5,
 *   "camera": {...},
 *   "setup": ["time set noon"], "events": [[1.5, "summon lightning_bolt 0 70 0"]],
 *   "options": {"renderDistance": 12, "fov": 70, "clouds": true},
 *   "warmup": 1.5, "reuse": false, "spectator": true, "crf": 18, "preset": "veryfast" }
 * </pre>
 */
public final class Job {
	public record Event(double t, String command) {}

	public String world;            // dossier d'un monde existant (copié, jamais modifié)
	public String newWorld;         // "flat" | "normal"
	public long seed;
	public String server;           // hôte:port
	public String output;
	public int width = 1280, height = 720, fps = 30;
	public double duration = 5;
	public CameraPath camera;
	public final List<String> setup = new ArrayList<>();
	public final List<Event> events = new ArrayList<>();
	public int renderDistance = 12;
	public float fov = 70;
	public Boolean clouds;
	public double brightness = -1;   // option « Luminosité » de Minecraft (0 à 1) ; -1 = inchangée
	public boolean nightVision;      // éclairage de l'effet Vision nocturne (grottes, fonds marins)
	public double warmup = 1.5;
	public boolean reuse, spectator = true, lockstep;
	/** Serveur Janus du studio de clips : pas à pas piloté par ses messages (StudioSync). */
	public boolean studio;
	public int crf = 18;
	public String preset = "veryfast";

	public boolean still() {
		String o = output.toLowerCase();
		return o.endsWith(".png");
	}

	/** Identité du lieu de tournage : deux tournages au même endroit peuvent garder le monde ouvert (reuse). */
	public String placeKey() {
		if (server != null) return "server:" + server;
		if (newWorld != null) return "new:" + newWorld + ":" + seed;
		return "world:" + world;
	}

	public static Job parse(JsonObject o) {
		Job j = new Job();
		if (o.has("server")) {
			j.server = o.get("server").getAsString();
		} else if (o.has("world")) {
			JsonElement w = o.get("world");
			if (w.isJsonObject()) {
				JsonObject wo = w.getAsJsonObject();
				j.newWorld = wo.has("new") ? wo.get("new").getAsString() : "flat";
				if (!j.newWorld.equals("flat") && !j.newWorld.equals("normal")) throw new IllegalArgumentException("world.new : flat ou normal");
				j.seed = wo.has("seed") ? wo.get("seed").getAsLong() : 0;
			} else {
				j.world = w.getAsString();
			}
		} else {
			throw new IllegalArgumentException("il faut \"world\" ou \"server\"");
		}
		if (!o.has("output")) throw new IllegalArgumentException("il faut \"output\" (.mp4 ou .png)");
		j.output = o.get("output").getAsString();
		if (o.has("size")) {
			JsonElement s = o.get("size");
			if (s.isJsonArray()) {
				j.width = s.getAsJsonArray().get(0).getAsInt();
				j.height = s.getAsJsonArray().get(1).getAsInt();
			} else {
				String[] wh = s.getAsString().toLowerCase().split("x");
				j.width = Integer.parseInt(wh[0].trim());
				j.height = Integer.parseInt(wh[1].trim());
			}
		}
		j.width = Math.clamp(j.width + (j.width & 1), 64, 7680);    // pair : exigé par yuv420p
		j.height = Math.clamp(j.height + (j.height & 1), 64, 7680);
		if (o.has("fps")) j.fps = Math.clamp(o.get("fps").getAsInt(), 1, 240);
		JsonObject opts = o.has("options") ? o.getAsJsonObject("options") : new JsonObject();
		if (opts.has("renderDistance")) j.renderDistance = Math.clamp(opts.get("renderDistance").getAsInt(), 2, 32);
		if (opts.has("fov")) j.fov = opts.get("fov").getAsFloat();
		if (opts.has("clouds")) j.clouds = opts.get("clouds").getAsBoolean();
		if (opts.has("brightness")) j.brightness = Math.clamp(opts.get("brightness").getAsDouble(), 0, 1);
		if (opts.has("nightVision")) j.nightVision = opts.get("nightVision").getAsBoolean();
		j.camera = CameraPath.parse(o.has("camera") ? o.getAsJsonObject("camera") : null, j.fov);
		if (o.has("duration")) j.duration = o.get("duration").getAsDouble();
		else if (j.camera.length() > 0) j.duration = j.camera.length();
		if (j.still()) j.duration = o.has("at") ? o.get("at").getAsDouble() : 0;
		if (j.duration < 0 || j.duration > 3600) throw new IllegalArgumentException("duration : 0 à 3600 s");
		if (o.has("setup")) for (JsonElement e : o.getAsJsonArray("setup")) j.setup.add(e.getAsString());
		if (o.has("events")) {
			for (JsonElement e : o.getAsJsonArray("events")) {
				JsonArray a = e.getAsJsonArray();
				j.events.add(new Event(a.get(0).getAsDouble(), a.get(1).getAsString()));
			}
			j.events.sort((a, b) -> Double.compare(a.t, b.t));
		}
		if (o.has("warmup")) j.warmup = Math.clamp(o.get("warmup").getAsDouble(), 0, 120);
		if (o.has("reuse")) j.reuse = o.get("reuse").getAsBoolean();
		if (o.has("spectator")) j.spectator = o.get("spectator").getAsBoolean();
		if (o.has("crf")) j.crf = Math.clamp(o.get("crf").getAsInt(), 0, 51);
		if (o.has("preset")) j.preset = o.get("preset").getAsString();
		// Pas à pas (image par image, rien ne dépend de la vitesse du PC) : seulement avec le
		// serveur intégré, qu'on peut retenir. Sur un vrai serveur : temps réel.
		j.lockstep = j.server == null;
		if (o.has("sync")) {
			String sync = o.get("sync").getAsString();
			if (!sync.equals("janus-studio")) throw new IllegalArgumentException("sync inconnu : " + sync + " (janus-studio)");
			if (j.server == null) throw new IllegalArgumentException("sync janus-studio : il faut \"server\"");
			if (j.still()) throw new IllegalArgumentException("sync janus-studio : vidéo seulement");
			j.studio = true;
		}
		return j;
	}
}
