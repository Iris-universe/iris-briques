package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

import fr.iris.mcrender.Director;

import net.minecraft.client.Minecraft;

/** Chaque image rendue passe par le réalisateur (enregistrée ou non). */
@Mixin(Minecraft.class)
public abstract class MinecraftMixin {
	@Inject(method = "renderFrame", at = @At("RETURN"))
	private void mcrender$frame(boolean advanceGameTime, CallbackInfo ci) {
		Director.onFrameRendered();
	}
}
