package fr.iris.mcrender.mixin;

import java.util.concurrent.locks.LockSupport;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

import fr.iris.mcrender.Lockstep;

import net.minecraft.client.server.IntegratedServer;
import net.minecraft.server.MinecraftServer;
import net.minecraft.util.Util;

/**
 * Serveur intégré au pas : pendant un tournage, il ne joue un tick que quand le
 * client lui en donne le droit (Lockstep.grant), et charge les chunks entre deux.
 * Le film ne dépend donc ni de la vitesse du PC ni de celle du serveur.
 */
@Mixin(MinecraftServer.class)
public abstract class MinecraftServerMixin {
	@Shadow
	private long nextTickTimeNanos;

	private boolean mcrender$integrated() {
		return (Object) this instanceof IntegratedServer;
	}

	/** « Encore du temps avant le prochain tick ? » = tant qu'aucun tick n'est autorisé. */
	@Inject(method = "haveTime", at = @At("HEAD"), cancellable = true)
	private void mcrender$haveTime(CallbackInfoReturnable<Boolean> cir) {
		if (Lockstep.active() && mcrender$integrated()) cir.setReturnValue(!Lockstep.permitAvailable());
	}

	/** Attente courte (l'échéance normale du tick n'a plus de sens). */
	@Inject(method = "waitForTasks", at = @At("HEAD"), cancellable = true)
	private void mcrender$park(CallbackInfo ci) {
		if (Lockstep.active() && mcrender$integrated()) {
			LockSupport.parkNanos(100_000L);
			ci.cancel();
		}
	}

	@Inject(method = "processPacketsAndTick", at = @At("HEAD"))
	private void mcrender$takePermit(boolean sprinting, CallbackInfo ci) {
		if (Lockstep.active() && mcrender$integrated()) {
			Lockstep.takePermit((MinecraftServer) (Object) this);
			nextTickTimeNanos = Util.getNanos();   // jamais « en retard » : pas de rattrapage
		}
	}
}
