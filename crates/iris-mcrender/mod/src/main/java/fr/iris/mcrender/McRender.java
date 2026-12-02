package fr.iris.mcrender;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

import net.fabricmc.api.ClientModInitializer;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents;
import net.fabricmc.fabric.api.client.message.v1.ClientReceiveMessageEvents;
import net.fabricmc.fabric.api.client.networking.v1.ClientPlayNetworking;
import net.fabricmc.fabric.api.event.lifecycle.v1.ServerTickEvents;
import net.fabricmc.fabric.api.networking.v1.PayloadTypeRegistry;

/**
 * McRender : le client Minecraft devient une caméra pilotée.
 *
 * Propriétés (passées par la CLI mcrender) :
 *   mcrender.port    port TCP local du pilotage (Control) ; sans lui, le mod ne fait rien
 *   mcrender.hidden  false = fenêtre visible (débogage) ; cachée par défaut
 *   mcrender.ffmpeg  chemin de ffmpeg
 */
public final class McRender implements ClientModInitializer {
	public static final Logger LOGGER = LoggerFactory.getLogger("mcrender");

	public static boolean enabled() {
		return Integer.getInteger("mcrender.port", 0) > 0;
	}

	public static boolean hidden() {
		return enabled() && !"false".equals(System.getProperty("mcrender.hidden"));
	}

	@Override
	public void onInitializeClient() {
		PayloadTypeRegistry.clientboundPlay().register(TickPayload.TYPE, TickPayload.CODEC);
		ClientPlayNetworking.registerGlobalReceiver(TickPayload.TYPE, (payload, context) -> Lockstep.onMarker(payload.tick()));
		ServerTickEvents.START_SERVER_TICK.register(Lockstep::onServerTickStart);
		ServerTickEvents.END_SERVER_TICK.register(Lockstep::onServerTickEnd);
		ClientTickEvents.START_CLIENT_TICK.register(Director::onClientTick);
		ClientReceiveMessageEvents.ALLOW_GAME.register((message, overlay) -> !(enabled() && StudioSync.onChat(message.getString())));
		if (enabled()) Control.start(Integer.getInteger("mcrender.port"));
	}
}
