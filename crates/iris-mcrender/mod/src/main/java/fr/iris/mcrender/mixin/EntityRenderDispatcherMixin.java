package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

import fr.iris.mcrender.Director;

import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.culling.Frustum;
import net.minecraft.client.renderer.entity.EntityRenderDispatcher;
import net.minecraft.world.entity.Entity;

/** Pendant un tournage, le joueur local est le caméraman : jamais à l'image. */
@Mixin(EntityRenderDispatcher.class)
public abstract class EntityRenderDispatcherMixin {
	@Inject(method = "shouldRender", at = @At("HEAD"), cancellable = true)
	private <E extends Entity> void mcrender$hideOperator(E entity, Frustum culler, double camX, double camY, double camZ,
			CallbackInfoReturnable<Boolean> cir) {
		if (Director.filming() && (entity == Minecraft.getInstance().player || entity.getId() == Director.hiddenEntity())) cir.setReturnValue(false);
	}
}
