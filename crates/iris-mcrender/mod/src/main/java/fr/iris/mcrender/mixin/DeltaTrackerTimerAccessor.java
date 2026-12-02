package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.gen.Accessor;

import net.minecraft.client.DeltaTracker;

@Mixin(DeltaTracker.Timer.class)
public interface DeltaTrackerTimerAccessor {
	@Accessor("deltaTickResidual")
	void mcrender$setResidual(float residual);

	@Accessor("lastMs")
	void mcrender$setLastMs(long ms);
}
