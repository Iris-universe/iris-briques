package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

import fr.iris.mcrender.CameraPath;
import fr.iris.mcrender.Director;

import net.minecraft.client.Camera;

/**
 * Caméra du tournage : position, orientation et champ de vision viennent du
 * script (CameraPath) au temps exact de l'image, pas du joueur. Appliqué à la fin
 * d'alignWithEntity, donc avant le calcul du frustum et de la projection.
 */
@Mixin(Camera.class)
public abstract class CameraMixin {
	@Shadow
	protected abstract void setPosition(double x, double y, double z);

	@Shadow
	protected abstract void setRotation(float yRot, float xRot);

	@Inject(method = "alignWithEntity", at = @At("RETURN"))
	private void mcrender$pose(float partialTicks, CallbackInfo ci) {
		CameraPath.Pose pose = Director.cameraPose(partialTicks);
		if (pose == null) return;
		setPosition(pose.x(), pose.y(), pose.z());
		setRotation(pose.yaw(), pose.pitch());
	}

	@Inject(method = "calculateFov", at = @At("RETURN"), cancellable = true)
	private void mcrender$fov(float partialTicks, CallbackInfoReturnable<Float> cir) {
		CameraPath.Pose pose = Director.cameraPose();
		if (pose != null && pose.fov() > 0) cir.setReturnValue(pose.fov());
	}
}
