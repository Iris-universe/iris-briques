package fr.iris.mcrender;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.network.protocol.common.custom.CustomPacketPayload;
import net.minecraft.resources.Identifier;

/** Serveur intégré -> client : « le tick n est joué, tous ses paquets sont partis ». */
public record TickPayload(long tick) implements CustomPacketPayload {
	public static final Type<TickPayload> TYPE = new Type<>(Identifier.fromNamespaceAndPath("mcrender", "tick"));
	public static final StreamCodec<RegistryFriendlyByteBuf, TickPayload> CODEC =
			CustomPacketPayload.codec(TickPayload::write, TickPayload::read);

	private static TickPayload read(FriendlyByteBuf buf) {
		return new TickPayload(buf.readVarLong());
	}

	private void write(FriendlyByteBuf buf) {
		buf.writeVarLong(tick);
	}

	@Override
	public Type<? extends CustomPacketPayload> type() {
		return TYPE;
	}
}
