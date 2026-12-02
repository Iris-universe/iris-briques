package fr.iris.mcrender;

import com.google.gson.JsonObject;

import net.minecraft.client.Minecraft;
import net.minecraft.util.Mth;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.level.ClipContext;
import net.minecraft.world.phys.HitResult;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.phys.shapes.CollisionContext;

/**
 * Caméra de cinéma qui vise une entité affichée chez le client : calculée à CHAQUE
 * image depuis sa position interpolée (aucun à-coup à 20 Hz), amortie, et qui ne
 * traverse pas les blocs (elle se rapproche de la cible, comme la vue à la troisième
 * personne de Minecraft, puis recule doucement).
 *
 * <pre>
 * {"mode":"follow", "actor":"p1" | "entity":123, "distance":6, "height":2.5, "angle":160}
 * {"mode":"orbit",  "actor":"p1" | "center":[x,y,z], "distance":8, "height":3, "start":0, "speed":20}
 * {"mode":"pov",    "actor":"p1"}
 * {"mode":"fixed",  "pos":[x,y,z], "actor":"p1"}            (plan fixe qui regarde l'acteur)
 * options : "center" (cible tant que l'acteur n'est pas là), "smooth" (0,25 s),
 *           "turn" (lissage de l'angle de suivi, 0,8 s), "collide" (true), "fov"
 * </pre>
 *
 * L'acteur ("actor") est résolu par StudioSync (messages « janus-studio:actor id entité »),
 * ou directement par "entity".
 */
final class CameraRig {
	private final String mode;
	private final String actor;
	private final int entity;
	private final double[] center, fixedPos;
	private final double distance, height, angle, start, speed, smooth, turn;
	private final boolean collide;
	private final float fov;

	// État (temps du film) : rejoué à l'identique d'un tournage à l'autre.
	private double lastT = Double.NaN;
	private CameraPath.Pose last;
	private final double[] pos = new double[3], posVel = new double[3];
	private final double[] look = new double[3], lookVel = new double[3];
	private double ang, angVel, zoom = -1, zoomVel;
	private int lastUp, lastSide;
	private Vec3 lastTarget;          // cible vue en dernier : la caméra y reste si l'acteur disparaît
	private double lastTargetYaw, lastLookH = 1.2;
	// Espace trop étroit pour se placer derrière (tunnel, grotte) : fondu vers la vue subjective.
	private double pov, povVel;
	private boolean povWanted;
	private volatile int hidden = -1;   // dernier repli choisi (gardé tant qu'il reste dégagé)

	private CameraRig(JsonObject o, String mode, float fov) {
		this.mode = mode;
		this.actor = o.has("actor") ? o.get("actor").getAsString() : null;
		this.entity = o.has("entity") ? o.get("entity").getAsInt() : -1;
		this.center = o.has("center") ? CameraPath.vec(o, "center") : null;
		this.fixedPos = o.has("pos") ? CameraPath.vec(o, "pos") : null;
		this.distance = CameraPath.num(o, "distance", CameraPath.num(o, "radius", mode.equals("orbit") ? 8 : 6));
		this.height = CameraPath.num(o, "height", mode.equals("orbit") ? 3 : 2.5);
		this.angle = CameraPath.num(o, "angle", 160);
		this.start = CameraPath.num(o, "start", 0);
		this.speed = CameraPath.num(o, "speed", mode.equals("orbit") ? 20 : 12);
		this.smooth = Math.max(0, CameraPath.num(o, "smooth", mode.equals("pov") ? 0.08 : 0.25));
		this.turn = Math.max(0, CameraPath.num(o, "turn", 0.8));
		this.collide = !o.has("collide") || o.get("collide").getAsBoolean();
		this.fov = o.has("fov") ? o.get("fov").getAsFloat() : fov;
	}

	/** Mode dynamique (vise une entité) ? Sinon CameraPath s'en charge. */
	int hiddenEntity() {
		return hidden;
	}

	static boolean wants(JsonObject o, String mode) {
		return mode.equals("follow") || mode.equals("pov") || ((mode.equals("orbit") || mode.equals("fixed")) && (o.has("actor") || o.has("entity")));
	}

	static CameraRig parse(JsonObject o, String mode, float fov) {
		return new CameraRig(o, mode, fov);
	}

	private Entity target(Minecraft mc) {
		if (mc.level == null) return null;
		int id = entity;
		if (id < 0 && actor != null) {
			Integer e = StudioSync.actorEntity(actor);
			id = e != null ? e : -1;
		}
		return id >= 0 ? mc.level.getEntity(id) : null;
	}

	CameraPath.Pose at(double t, float partial) {
		if (!Double.isNaN(lastT) && t <= lastT && last != null) return last;   // même instant (image reprise)
		Minecraft mc = Minecraft.getInstance();
		Entity e = target(mc);
		double dt = Double.isNaN(lastT) ? 0 : t - lastT;
		lastT = t;

		Vec3 tp;
		double tyaw = 0, lookH = 1.2;
		if (e != null) {
			tp = e.getPosition(partial);
			tyaw = e instanceof LivingEntity le ? Mth.rotLerp(partial, le.yBodyRotO, le.yBodyRot) : e.getViewYRot(partial);
			lookH = Math.min(1.2, e.getBbHeight() * 0.7);
			lastTarget = tp;
			lastTargetYaw = tyaw;
			lastLookH = lookH;
		} else if (lastTarget != null) {
			tp = lastTarget;
			tyaw = lastTargetYaw;
			lookH = lastLookH;
		} else if (center != null) {
			tp = new Vec3(center[0], center[1], center[2]);
		} else if (last != null) {
			return last;
		} else {
			tp = mc.player != null ? mc.player.position() : Vec3.ZERO;
		}

		if (mode.equals("pov")) {
			hidden = e != null ? e.getId() : -1;
			Vec3 eye = e != null ? e.getEyePosition(partial) : tp.add(0, 1.62, 0);
			float yaw = e != null ? e.getViewYRot(partial) : 0, pitch = e != null ? e.getViewXRot(partial) : 0;
			double[] want = { eye.x, eye.y, eye.z };
			damp(pos, posVel, want, smooth, dt);
			// Regard : un point devant les yeux, lissé lui aussi (pas de tremblement de tête).
			Vec3 dir = Vec3.directionFromRotation(pitch, yaw);
			double[] lk = { eye.x + dir.x * 4, eye.y + dir.y * 4, eye.z + dir.z * 4 };
			damp(look, lookVel, lk, smooth, dt);
			return last = pose(pos, look);
		}

		double[] lookAt = { tp.x, tp.y + lookH, tp.z };
		damp(look, lookVel, lookAt, Math.min(smooth, 0.12), dt);

		double[] want;
		if (mode.equals("fixed")) {
			want = fixedPos != null ? fixedPos.clone() : new double[] { tp.x + 6, tp.y + 3, tp.z + 6 };
		} else {
			double a;
			if (mode.equals("follow")) {
				double target = tyaw + angle;
				if (dt == 0) {
					ang = target;
				} else {   // angle lissé à part : la caméra ne pivote pas à chaque coup de tête
					double d = Mth.wrapDegrees(target - ang);
					double[] cur = { 0 }, vel = { angVel };
					damp(cur, vel, new double[] { d }, turn, dt);
					ang += cur[0];
					angVel = vel[0];
				}
				a = Math.toRadians(ang);
			} else {
				a = Math.toRadians(start + speed * t);
			}
			want = new double[] { tp.x - Math.sin(a) * distance, tp.y + height, tp.z + Math.cos(a) * distance };
			if (collide && mc.level != null) want = clearSpot(mc, lookAt, want);
		}
		damp(pos, posVel, want, smooth, dt);

		double[] p = pos.clone();
		double[] lk = look.clone();
		if (collide && mc.level != null) {
			p = avoidBlocks(mc, look, p, dt);
			// Plus de place à 1,8 bloc : vue subjective (on revient au-delà de 2,6 : pas de va-et-vient).
			if (e != null && !mode.equals("fixed")) {
				if (zoom < 1.8) povWanted = true;
				else if (zoom > 2.6) povWanted = false;
			} else {
				povWanted = false;
			}
			double[] b = { pov }, bv = { povVel };
			damp(b, bv, new double[] { povWanted ? 1 : 0 }, 0.3, dt);
			pov = Math.clamp(b[0], 0, 1);
			povVel = bv[0];
			if (pov > 0.001 && e != null) {
				Vec3 eye = e.getEyePosition(partial);
				Vec3 dir = Vec3.directionFromRotation(e.getViewXRot(partial), e.getViewYRot(partial));
				double[] eyeA = { eye.x, eye.y, eye.z }, lookA = { eye.x + dir.x * 4, eye.y + dir.y * 4, eye.z + dir.z * 4 };
				for (int k = 0; k < 3; k++) {
					p[k] += (eyeA[k] - p[k]) * pov;
					lk[k] += (lookA[k] - lk[k]) * pov;
				}
			}
		}
		hidden = pov > 0.5 && e != null ? e.getId() : -1;
		return last = pose(p, lk);
	}

	/**
	 * Vue bouchée : comme un cadreur, on monte puis on se décale autour de la cible
	 * (par pas de 0,8 bloc et de 20°) jusqu'à une place dégagée, avant de se rapprocher.
	 */
	private double[] clearSpot(Minecraft mc, double[] look, double[] want) {
		if (clear(mc, look, want)) {
			lastUp = lastSide = 0;
			return want;
		}
		double[] prev = spot(look, want, lastUp, lastSide);
		if ((lastUp != 0 || lastSide != 0) && clear(mc, look, prev)) return prev;
		int[] sides = { 0, 1, -1, 2, -2, 3, -3 };
		for (int up = 0; up <= 5; up++) {
			for (int side : sides) {
				if (up == 0 && side == 0) continue;
				double[] c = spot(look, want, up, side);
				if (clear(mc, look, c)) {
					lastUp = up;
					lastSide = side;
					return c;
				}
			}
		}
		return want;
	}

	private static double[] spot(double[] look, double[] want, int up, int side) {
		double dx = want[0] - look[0], dz = want[2] - look[2];
		double r = Math.toRadians(side * 20.0), c = Math.cos(r), s = Math.sin(r);
		return new double[] { look[0] + dx * c - dz * s, want[1] + up * 0.8, look[2] + dx * s + dz * c };
	}

	private static boolean clear(Minecraft mc, double[] from, double[] to) {
		Vec3 a = new Vec3(from[0], from[1], from[2]), b = new Vec3(to[0], to[1], to[2]);
		Vec3 dir = b.subtract(a);
		double full = dir.length();
		if (full < 1e-3) return true;
		Vec3 end = b.add(dir.scale(0.4 / full));
		for (int i = 0; i < 8; i++) {
			Vec3 off = new Vec3(((i & 1) * 2 - 1) * 0.12, ((i >> 1 & 1) * 2 - 1) * 0.12, ((i >> 2 & 1) * 2 - 1) * 0.12);
			if (mc.level.clip(new ClipContext(a.add(off), end.add(off), ClipContext.Block.VISUAL, ClipContext.Fluid.NONE,
					CollisionContext.empty())).getType() != HitResult.Type.MISS) return false;
		}
		return true;
	}

	/** Recule la caméra devant le premier bloc entre la cible et elle (8 rayons, comme Camera.getMaxZoom). */
	private double[] avoidBlocks(Minecraft mc, double[] from, double[] to, double dt) {
		Vec3 a = new Vec3(from[0], from[1], from[2]), b = new Vec3(to[0], to[1], to[2]);
		Vec3 dir = b.subtract(a);
		double full = dir.length();
		if (full < 1e-3) return to;
		dir = dir.scale(1 / full);
		double free = full;
		for (int i = 0; i < 8; i++) {
			Vec3 off = new Vec3(((i & 1) * 2 - 1) * 0.12, ((i >> 1 & 1) * 2 - 1) * 0.12, ((i >> 2 & 1) * 2 - 1) * 0.12);
			HitResult hit = mc.level.clip(new ClipContext(a.add(off), b.add(off).add(dir.scale(0.3)), ClipContext.Block.VISUAL,
					ClipContext.Fluid.NONE, CollisionContext.empty()));
			if (hit.getType() != HitResult.Type.MISS) free = Math.min(free, hit.getLocation().subtract(a.add(off)).length() - 0.3);
		}
		free = Math.max(1.2, free);   // jamais collée au visage : mieux vaut une feuille dans le champ
		if (zoom < 0 || dt == 0) {
			zoom = free;
		} else {   // rentre vite derrière un obstacle, ressort doucement
			double[] z = { zoom }, v = { zoomVel };
			damp(z, v, new double[] { free }, free < zoom ? 0.05 : 0.5, dt);
			zoom = Math.min(z[0], free);
			zoomVel = v[0];
		}
		double d = Math.min(zoom, full);
		return new double[] { a.x + dir.x * d, a.y + dir.y * d, a.z + dir.z * d };
	}

	private CameraPath.Pose pose(double[] p, double[] l) {
		double dx = l[0] - p[0], dy = l[1] - p[1], dz = l[2] - p[2];
		float yaw = (float) Math.toDegrees(Math.atan2(-dx, dz));
		float pitch = (float) -Math.toDegrees(Math.atan2(dy, Math.sqrt(dx * dx + dz * dz)));
		return new CameraPath.Pose(p[0], p[1], p[2], yaw, pitch, fov);
	}

	/** Amortissement critique (SmoothDamp) : rejoint la cible en ~`time` s, sans dépasser ; dt = 0 : saut direct. */
	private static void damp(double[] cur, double[] vel, double[] target, double time, double dt) {
		for (int k = 0; k < cur.length; k++) {
			if (dt <= 0 || time <= 0) {
				cur[k] = target[k];
				vel[k] = 0;
				continue;
			}
			double omega = 2 / time, x = omega * dt;
			double exp = 1 / (1 + x + 0.48 * x * x + 0.235 * x * x * x);
			double change = cur[k] - target[k];
			double temp = (vel[k] + omega * change) * dt;
			vel[k] = (vel[k] - omega * temp) * exp;
			cur[k] = target[k] + (change + temp) * exp;
		}
	}
}
