package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.gen.Accessor;

import it.unimi.dsi.fastutil.booleans.BooleanConsumer;
import net.minecraft.client.gui.screens.ConfirmScreen;

/** Questions du chargement d'un monde (« continuer ? ») : le réalisateur répond oui tout seul. */
@Mixin(ConfirmScreen.class)
public interface ConfirmScreenAccessor {
	@Accessor("callback")
	BooleanConsumer mcrender$callback();
}
