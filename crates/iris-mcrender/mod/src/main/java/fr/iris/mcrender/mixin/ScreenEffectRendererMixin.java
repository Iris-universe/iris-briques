package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

import fr.iris.mcrender.Director;

import net.minecraft.client.renderer.ScreenEffectRenderer;
import net.minecraft.client.renderer.SubmitNodeCollector;

/**
 * Effets plein écran du CORPS du joueur (tête dans un bloc, eau, feu) : faux quand la
 * vue n'est pas ses yeux (caméra scriptée, ou vue attachée à une autre entité comme
 * l'œil de la caméra Janus). Vanilla les calcule toujours depuis le joueur.
 */
@Mixin(ScreenEffectRenderer.class)
public abstract class ScreenEffectRendererMixin {
	@Inject(method = "renderScreenEffect", at = @At("HEAD"), cancellable = true)
	private void mcrender$detachedView(boolean isFirstPerson, boolean isSleeping, float partialTicks, SubmitNodeCollector submitNodeCollector,
			boolean hideGui, CallbackInfo ci) {
		if (Director.viewDetached()) ci.cancel();
	}
}
