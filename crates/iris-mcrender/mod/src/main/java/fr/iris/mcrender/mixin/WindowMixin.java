package fr.iris.mcrender.mixin;

import org.lwjgl.glfw.GLFW;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

import com.mojang.blaze3d.platform.Window;

import fr.iris.mcrender.McRender;

/** Fenêtre jamais affichée : le jeu rend dans ses textures, la vidéo les lit. */
@Mixin(Window.class)
public abstract class WindowMixin {
	@Inject(method = "createGlfwWindow", at = @At("HEAD"))
	private static void mcrender$hidden(CallbackInfoReturnable<Long> cir) {
		if (McRender.hidden()) {
			GLFW.glfwWindowHint(GLFW.GLFW_VISIBLE, GLFW.GLFW_FALSE);
			GLFW.glfwWindowHint(GLFW.GLFW_FOCUS_ON_SHOW, GLFW.GLFW_FALSE);
		}
	}
}
