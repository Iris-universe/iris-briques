package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.ModifyVariable;

import fr.iris.mcrender.Director;

import net.minecraft.client.DeltaTracker;

/**
 * Pendant un tournage pas à pas, l'horloge du jeu n'est plus l'heure réelle mais
 * le temps du film : elle avance d'une image (1/fps s) quand l'image précédente
 * est enregistrée et que le serveur a joué les ticks qu'il faut (cf. Director).
 */
@Mixin(DeltaTracker.Timer.class)
public abstract class DeltaTrackerTimerMixin {
	@ModifyVariable(method = "advanceGameTime", at = @At("HEAD"), argsOnly = true)
	private long mcrender$filmTime(long nowMs) {
		return Director.gameTimeMs(nowMs);
	}
}
