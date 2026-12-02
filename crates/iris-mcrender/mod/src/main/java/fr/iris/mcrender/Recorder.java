package fr.iris.mcrender;

import java.io.BufferedOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.atomic.AtomicInteger;

import org.lwjgl.system.MemoryUtil;

import com.mojang.blaze3d.pipeline.RenderTarget;
import com.mojang.blaze3d.platform.NativeImage;

import net.minecraft.client.Screenshot;

/**
 * Lit les images rendues (copie GPU -> mémoire asynchrone de Screenshot) et les
 * écrit, dans l'ordre, dans ffmpeg (MP4) ou dans un PNG. Un fil à part écrit dans
 * ffmpeg : le rendu n'attend que si 16 images sont déjà en file.
 */
final class Recorder {
	private record Frame(byte[] rgba, int repeat) {}

	private static final Frame END = new Frame(null, 0);

	private final Path output;
	private final boolean png;
	private final int width, height;
	private final AtomicInteger requested = new AtomicInteger(), delivered = new AtomicInteger();
	private final BlockingQueue<Frame> queue = new ArrayBlockingQueue<>(16);
	private Process ffmpeg;
	private OutputStream pipe;
	private volatile boolean done, endQueued;
	private volatile String error;
	private long written;

	private Recorder(Path output, int width, int height) {
		this.output = output;
		this.png = output.getFileName().toString().toLowerCase().endsWith(".png");
		this.width = width;
		this.height = height;
	}

	static Recorder open(Job job, int width, int height) throws IOException {
		Path out = Path.of(job.output).toAbsolutePath();
		if (out.getParent() != null) Files.createDirectories(out.getParent());
		Files.deleteIfExists(out);
		Recorder r = new Recorder(out, width, height);
		if (!r.png) r.startEncoder(job);
		return r;
	}

	private void startEncoder(Job job) throws IOException {
		List<String> cmd = new ArrayList<>(List.of(
				System.getProperty("mcrender.ffmpeg", "ffmpeg"), "-y", "-loglevel", "error",
				"-f", "rawvideo", "-pix_fmt", "rgba", "-s", width + "x" + height, "-framerate", String.valueOf(job.fps),
				"-i", "-",
				"-c:v", "libx264", "-preset", job.preset, "-crf", String.valueOf(job.crf),
				"-pix_fmt", "yuv420p", "-movflags", "+faststart", output.toString()));
		File log = new File(output + ".ffmpeg.log");
		try {
			ffmpeg = new ProcessBuilder(cmd).redirectErrorStream(true).redirectOutput(log).start();
		} catch (IOException e) {
			throw new IOException("ffmpeg introuvable (" + cmd.getFirst() + ") : " + e.getMessage(), e);
		}
		pipe = new BufferedOutputStream(ffmpeg.getOutputStream(), 1 << 22);
		Thread writer = new Thread(this::writeLoop, "mcrender-writer");
		writer.setDaemon(true);
		writer.start();
	}

	/** Fil du rendu : l'image qui vient d'être rendue, {@code repeat} fois dans la vidéo. */
	void capture(RenderTarget target, int repeat) {
		if (target.width != width || target.height != height) {
			error = "image " + target.width + "x" + target.height + " au lieu de " + width + "x" + height;
			return;
		}
		requested.incrementAndGet();
		Screenshot.takeScreenshot(target, image -> {
			try (NativeImage img = image) {
				if (png) {
					img.writeToFile(output);
					done = true;
				} else {
					int n = img.getWidth() * img.getHeight() * 4;
					ByteBuffer src = MemoryUtil.memByteBuffer(img.getPointer(), n);
					byte[] copy = new byte[n];
					src.get(copy);
					queue.put(new Frame(copy, repeat));
				}
			} catch (IOException e) {
				error = "écriture de " + output + " : " + e.getMessage();
				done = true;
			} catch (InterruptedException e) {
				Thread.currentThread().interrupt();
			} finally {
				delivered.incrementAndGet();
			}
		});
	}

	/** Fil du rendu, à chaque image après la dernière capture : ferme la vidéo quand tout est arrivé. */
	void pollFinish() {
		if (png || endQueued || delivered.get() < requested.get()) return;
		endQueued = true;
		try {
			queue.put(END);
		} catch (InterruptedException e) {
			Thread.currentThread().interrupt();
		}
	}

	private void writeLoop() {
		try {
			while (true) {
				Frame f = queue.take();
				if (f == END) break;
				for (int i = 0; i < f.repeat(); i++) pipe.write(f.rgba());
				written += f.repeat();
			}
			pipe.close();
			int code = ffmpeg.waitFor();
			if (code != 0) error = "ffmpeg a échoué (code " + code + ", cf. " + output + ".ffmpeg.log)";
		} catch (IOException | InterruptedException e) {
			error = "vidéo interrompue : " + e.getMessage();
			if (ffmpeg != null) ffmpeg.destroy();
		}
		if (error == null) {
			try {
				Files.deleteIfExists(Path.of(output + ".ffmpeg.log"));
			} catch (IOException ignored) {
				// journal vide laissé là
			}
		}
		done = true;
	}

	void abort() {
		if (ffmpeg != null) ffmpeg.destroyForcibly();
		done = true;
	}

	boolean done() {
		return done;
	}

	String error() {
		return error;
	}

	long framesWritten() {
		return png ? (done && error == null ? 1 : 0) : written;
	}

	Path output() {
		return output;
	}
}
