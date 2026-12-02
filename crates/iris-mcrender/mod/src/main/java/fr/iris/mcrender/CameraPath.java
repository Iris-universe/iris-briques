package fr.iris.mcrender;

import java.util.ArrayList;
import java.util.List;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;

/**
 * Caméra scriptée, évaluée au temps exact de chaque image (secondes depuis le
 * début du film). Conventions Java : yaw 0 = sud (+Z), 90 = ouest (-X) ;
 * pitch positif = regarde vers le bas.
 *
 * <pre>
 * {"mode":"fixed", "pos":[x,y,z], "look":[x,y,z] | "yaw":0,"pitch":0, "fov":70}
 * {"mode":"orbit", "center":[x,y,z], "radius":8, "height":3, "start":0, "speed":20, "fov":70}
 * {"mode":"path",  "keys":[{"t":0,"pos":[..],"look":[..]}, {"t":4,"pos":[..],"yaw":90,"pitch":10,"fov":50}],
 *                  "easing":"linear" | "in_out", "smooth":true}
 * {"mode":"player"}   (vue du joueur : rien n'est imposé)
 * </pre>
 */
public final class CameraPath {
	public record Pose(double x, double y, double z, float yaw, float pitch, float fov) {}

	private record Key(double t, double[] pos, double[] look, float yaw, float pitch, float fov) {}

	private final String mode;
	private final float fov;
	// fixed
	private Pose fixed;
	// orbit
	private double[] center;
	private double radius, height, start, speed, lookHeight;
	// path
	private final List<Key> keys = new ArrayList<>();
	private boolean smooth, inOut, allLook;
	// follow / pov / orbit et fixed qui visent un acteur : caméra dynamique (CameraRig)
	private CameraRig rig;

	private CameraPath(String mode, float fov) {
		this.mode = mode;
		this.fov = fov;
	}

	public static CameraPath parse(JsonObject o, float defaultFov) {
		if (o == null) return new CameraPath("player", 0);
		String mode = o.has("mode") ? o.get("mode").getAsString()
				: o.has("keys") ? "path" : o.has("center") ? "orbit" : o.has("pos") ? "fixed" : "player";
		float fov = o.has("fov") ? o.get("fov").getAsFloat() : defaultFov;
		if (CameraRig.wants(o, mode)) {
			CameraPath r = new CameraPath("rig", fov);
			r.rig = CameraRig.parse(o, mode, fov);
			return r;
		}
		CameraPath c = new CameraPath(mode, fov);
		switch (mode) {
			case "fixed" -> {
				Key k = key(o, 0, fov);
				c.fixed = pose(k.pos, k.look, k.yaw, k.pitch, k.fov);
			}
			case "orbit" -> {
				c.center = vec(o, "center");
				c.radius = num(o, "radius", 8);
				c.height = num(o, "height", 3);
				c.start = num(o, "start", 0);
				c.speed = num(o, "speed", 20);
				c.lookHeight = num(o, "look_height", 0);
			}
			case "path" -> {
				JsonArray arr = o.getAsJsonArray("keys");
				if (arr == null || arr.isEmpty()) throw new IllegalArgumentException("camera.keys vide");
				for (JsonElement e : arr) {
					JsonObject k = e.getAsJsonObject();
					c.keys.add(key(k, num(k, "t", 0), fov));
				}
				c.keys.sort((a, b) -> Double.compare(a.t, b.t));
				c.smooth = !o.has("smooth") || o.get("smooth").getAsBoolean();
				c.inOut = o.has("easing") && o.get("easing").getAsString().equals("in_out");
				c.allLook = c.keys.stream().allMatch(k -> k.look != null);
			}
			case "player" -> {
			}
			default -> throw new IllegalArgumentException("camera.mode inconnu : " + mode);
		}
		return c;
	}

	/** Entité dans laquelle se trouve la caméra (vue subjective), à ne pas afficher ; -1 sinon. */
	public int hiddenEntity() {
		return rig != null ? rig.hiddenEntity() : -1;
	}

	public boolean scripted() {
		return !mode.equals("player");
	}

	/** Durée naturelle du chemin (dernière image clé), 0 sinon. */
	public double length() {
		return mode.equals("path") ? keys.getLast().t : 0;
	}

	public Pose at(double t) {
		return at(t, 1f);
	}

	/** Pose au temps t du film ; `partial` = fraction de tick (positions interpolées des entités visées). */
	public Pose at(double t, float partial) {
		return switch (mode) {
			case "rig" -> rig.at(t, partial);
			case "fixed" -> fixed;
			case "orbit" -> {
				double a = Math.toRadians(start + speed * t);
				double[] p = { center[0] + radius * Math.sin(a), center[1] + height, center[2] - radius * Math.cos(a) };
				double[] look = { center[0], center[1] + lookHeight, center[2] };
				yield pose(p, look, 0, 0, fov);
			}
			case "path" -> pathAt(t);
			default -> null;
		};
	}

	private Pose pathAt(double t) {
		int n = keys.size();
		if (n == 1) {
			Key k = keys.getFirst();
			return pose(k.pos, k.look, k.yaw, k.pitch, k.fov);
		}
		double t0 = keys.getFirst().t, t1 = keys.getLast().t;
		if (inOut && t1 > t0) {
			double u = Math.clamp((t - t0) / (t1 - t0), 0, 1);
			u = u * u * (3 - 2 * u);
			t = t0 + u * (t1 - t0);
		}
		if (t <= t0) return keyPose(keys.getFirst());
		if (t >= t1) return keyPose(keys.getLast());
		int i = 0;
		while (i < n - 2 && t > keys.get(i + 1).t) i++;
		Key a = keys.get(i), b = keys.get(i + 1);
		Key pa = keys.get(Math.max(0, i - 1)), nb = keys.get(Math.min(n - 1, i + 2));
		double u = (t - a.t) / Math.max(1e-9, b.t - a.t);
		double[] pos = interp(pa.pos, a.pos, b.pos, nb.pos, u);
		float f = (float) (a.fov + (b.fov - a.fov) * u);
		if (allLook) return pose(pos, interp(pa.look, a.look, b.look, nb.look, u), 0, 0, f);
		Pose pA = keyPose(a), pB = keyPose(b);
		float dy = wrap(pB.yaw() - pA.yaw());
		return new Pose(pos[0], pos[1], pos[2], (float) (pA.yaw() + dy * u), (float) (pA.pitch() + (pB.pitch() - pA.pitch()) * u), f);
	}

	private double[] interp(double[] p0, double[] p1, double[] p2, double[] p3, double u) {
		double[] r = new double[3];
		for (int k = 0; k < 3; k++) {
			if (!smooth) {
				r[k] = p1[k] + (p2[k] - p1[k]) * u;
			} else {   // Catmull-Rom : passe par chaque image clé, vitesse continue
				double u2 = u * u, u3 = u2 * u;
				r[k] = 0.5 * (2 * p1[k] + (-p0[k] + p2[k]) * u + (2 * p0[k] - 5 * p1[k] + 4 * p2[k] - p3[k]) * u2
						+ (-p0[k] + 3 * p1[k] - 3 * p2[k] + p3[k]) * u3);
			}
		}
		return r;
	}

	private static Pose keyPose(Key k) {
		return pose(k.pos, k.look, k.yaw, k.pitch, k.fov);
	}

	private static Key key(JsonObject o, double t, float defFov) {
		double[] pos = vec(o, "pos");
		double[] look = o.has("look") ? vec(o, "look") : null;
		float fov = o.has("fov") ? o.get("fov").getAsFloat() : defFov;
		return new Key(t, pos, look, (float) num(o, "yaw", 0), (float) num(o, "pitch", 0), fov);
	}

	private static Pose pose(double[] pos, double[] look, float yaw, float pitch, float fov) {
		if (look != null) {
			double dx = look[0] - pos[0], dy = look[1] - pos[1], dz = look[2] - pos[2];
			yaw = (float) Math.toDegrees(Math.atan2(-dx, dz));
			pitch = (float) -Math.toDegrees(Math.atan2(dy, Math.sqrt(dx * dx + dz * dz)));
		}
		return new Pose(pos[0], pos[1], pos[2], yaw, pitch, fov);
	}

	private static float wrap(float deg) {
		deg %= 360;
		if (deg >= 180) deg -= 360;
		if (deg < -180) deg += 360;
		return deg;
	}

	static double[] vec(JsonObject o, String name) {
		JsonArray a = o.getAsJsonArray(name);
		if (a == null || a.size() != 3) throw new IllegalArgumentException("camera." + name + " : [x, y, z] attendu");
		return new double[] { a.get(0).getAsDouble(), a.get(1).getAsDouble(), a.get(2).getAsDouble() };
	}

	static double num(JsonObject o, String name, double def) {
		return o.has(name) ? o.get(name).getAsDouble() : def;
	}
}
