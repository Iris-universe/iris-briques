package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

import fr.iris.mcrender.Director;

import net.minecraft.client.renderer.LightmapRenderStateExtractor;
import net.minecraft.client.renderer.state.LightmapRenderState;

/** Option « nightVision » d'un tournage : éclairage de l'effet Vision nocturne (grottes lisibles). */
@Mixin(LightmapRenderStateExtractor.class)
public abstract class LightmapNightVisionMixin {
	@Inject(method = "extract", at = @At("RETURN"))
	private void mcrender$nightVision(LightmapRenderState renderState, float partialTicks, CallbackInfo ci) {
		if (Director.nightVision()) renderState.nightVisionEffectIntensity = 1.0F;
	}
}
