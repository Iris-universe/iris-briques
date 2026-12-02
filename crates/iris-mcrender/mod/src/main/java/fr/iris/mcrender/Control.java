package fr.iris.mcrender;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.Writer;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;

import com.google.gson.Gson;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;

import net.minecraft.SharedConstants;
import net.minecraft.client.Minecraft;

/**
 * Pilotage local : TCP sur 127.0.0.1, une requête JSON par ligne, une réponse JSON par ligne.
 *
 * <pre>
 * {"cmd":"ping"}                 -> {"ok":true,"ready":true,"state":"idle","gpu":"...","minecraft":"26.1.2"}
 * {"cmd":"render","job":{...}}   -> (à la fin du tournage) {"ok":true,"output":"...","frames":150,...}
 * {"cmd":"quit"}                 -> {"ok":true} puis le client s'arrête
 * </pre>
 */
final class Control {
	private static final Gson GSON = new Gson();

	private Control() {}

	static void start(int port) {
		Thread t = new Thread(() -> serve(port), "mcrender-control");
		t.setDaemon(true);
		t.start();
	}

	private static void serve(int port) {
		try (ServerSocket server = new ServerSocket(port, 8, InetAddress.getLoopbackAddress())) {
			McRender.LOGGER.info("[mcrender] pilotage sur 127.0.0.1:{}", port);
			while (true) {
				Socket s = server.accept();
				Thread t = new Thread(() -> handle(s), "mcrender-client");
				t.setDaemon(true);
				t.start();
			}
		} catch (IOException e) {
			McRender.LOGGER.error("[mcrender] port {} indisponible : {}", port, e.getMessage());
		}
	}

	private static void handle(Socket s) {
		try (s; BufferedReader in = new BufferedReader(new InputStreamReader(s.getInputStream(), StandardCharsets.UTF_8));
				Writer out = new OutputStreamWriter(s.getOutputStream(), StandardCharsets.UTF_8)) {
			String line;
			while ((line = in.readLine()) != null) {
				if (line.isBlank()) continue;
				JsonObject reply;
				try {
					reply = answer(JsonParser.parseString(line).getAsJsonObject());
				} catch (RuntimeException e) {
					reply = error(e.getMessage() != null ? e.getMessage() : e.toString());
				}
				out.write(GSON.toJson(reply));
				out.write('\n');
				out.flush();
			}
		} catch (IOException ignored) {
			// client parti
		}
	}

	private static JsonObject answer(JsonObject req) {
		String cmd = req.has("cmd") ? req.get("cmd").getAsString() : "";
		switch (cmd) {
			case "ping" -> {
				JsonObject r = new JsonObject();
				r.addProperty("ok", true);
				r.addProperty("ready", Director.ready());
				r.addProperty("state", Director.state());
				r.addProperty("gpu", Director.gpu());
				r.addProperty("screen", Director.screen());
				r.add("view", Director.view());
				r.addProperty("minecraft", SharedConstants.getCurrentVersion().name());
				return r;
			}
			case "render" -> {
				if (!req.has("job")) return error("il faut \"job\"");
				Job job = Job.parse(req.getAsJsonObject("job"));
				return Director.submit(job).join();
			}
			case "quit" -> {
				Minecraft mc = Minecraft.getInstance();
				mc.execute(mc::stop);
				JsonObject r = new JsonObject();
				r.addProperty("ok", true);
				return r;
			}
			default -> {
				return error("commande inconnue : " + cmd);
			}
		}
	}

	private static JsonObject error(String message) {
		JsonObject r = new JsonObject();
		r.addProperty("ok", false);
		r.addProperty("error", message);
		return r;
	}
}
