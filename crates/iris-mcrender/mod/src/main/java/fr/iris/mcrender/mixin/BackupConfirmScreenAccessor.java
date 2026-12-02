package fr.iris.mcrender.mixin;

import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.gen.Accessor;

import net.minecraft.client.gui.screens.BackupConfirmScreen;

/** « Sauvegarder avant d'ouvrir ce monde ? » : inutile, on travaille sur une copie. */
@Mixin(BackupConfirmScreen.class)
public interface BackupConfirmScreenAccessor {
	@Accessor("onProceed")
	BackupConfirmScreen.Listener mcrender$onProceed();
}
