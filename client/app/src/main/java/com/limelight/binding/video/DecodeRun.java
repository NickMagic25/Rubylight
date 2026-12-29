/** One offline test on a dedicated worker. No PC or streaming session is created. */
package com.limelight.binding.video;

import android.app.ActivityManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.SurfaceTexture;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Process;
import android.preference.PreferenceManager;
import android.util.LongSparseArray;
import android.view.Surface;

import com.limelight.R;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CancellationException;
import java.util.concurrent.locks.LockSupport;

public final class DecodeRun {
    public interface Progress { void update(String codec, int stage, int percent); }
    private static final String[] CODECS = DecoderBenchmark.CODEC_NAMES;
    private static final long SECOND = 1_000_000_000L;
    private final Context app;
    private final Progress progress;
    private volatile boolean stopped;
    private long nextPts;

    public DecodeRun(Context context, Progress progress) {
        app = context.getApplicationContext();
        this.progress = progress;
    }

    public void stop() { stopped = true; }

    private boolean active() { return !stopped && !DecoderBenchmark.isStreamActive(); }

    public JSONObject run(JSONObject request) throws JSONException {
        JSONArray rows = new JSONArray();
        request.put("results", rows);
        String config = request.toString();
        JSONObject settings = new JSONObject(NightjarJni.nativeDecodeReport(config)).getJSONObject("settings");
        MediaCodecHelper.initialize(app, GlPreferences.readPreferences(app).glRenderer);
        for (int i = 0; i < CODECS.length && active(); i++) {
            JSONObject row = new JSONObject().put("codec", CODECS[i]);
            rows.put(row);
            if (i == 0 && settings.getBoolean("hdr")) {
                row.put("failure", "hdr");
                continue;
            }
            try {
                measure(i, config, settings, row);
            } catch (OutOfMemoryError e) {
                row.put("failure", "memory");
                break;
            } catch (IOException | RuntimeException e) {
                row.put("failure", "decoder");
            }
        }
        return active() ? new JSONObject(NightjarJni.nativeDecodeReport(request.toString())) : null;
    }

    private void measure(int index, String config, JSONObject settings, JSONObject row)
            throws JSONException, IOException {
        String name = CODECS[index], mime = DecoderBenchmark.MIMES[index];
        MediaCodecInfo decoder = MediaCodecHelper.findProbableSafeDecoder(mime, -1);
        if (decoder == null) {
            row.put("failure", "decoder");
            return;
        }
        progress.update(name, R.string.db_generate, 0);
        ActivityManager.MemoryInfo mem = new ActivityManager.MemoryInfo();
        ((ActivityManager) app.getSystemService(Context.ACTIVITY_SERVICE)).getMemoryInfo(mem);
        byte[][] packets = new byte[16][];
        int rate = NightjarJni.nativeDecodeClip(config, index, mem.availMem - mem.threshold,
                packets, frame -> {
                    progress.update(name, R.string.db_generate, frame * 100 / packets.length);
                    return active();
                });
        if (!active()) return;
        if (rate <= 0) {
            row.put("failure", rate < 0 ? "memory" : "generation");
            return;
        }
        row.put("actual_kbps", rate);
        int w = settings.getInt("width"), h = settings.getInt("height"), fps = settings.getInt("fps_milli");
        // API 25 requires a texture name. No picture is rendered or sampled by GL.
        SurfaceTexture texture = android.os.Build.VERSION.SDK_INT >= 26
                ? new SurfaceTexture(false) : new SurfaceTexture(0);
        texture.setDefaultBufferSize(w, h);
        Surface surface = new Surface(texture);
        MediaCodec codec = null;
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY);
            progress.update(name, R.string.db_prepare, 0);
            Set<String> rejected = new HashSet<>();
            while (active() && decoder != null && rejected.add(decoder.getName())) {
                try {
                    codec = open(decoder, mime, w, h, fps, settings.getBoolean("hdr"), surface, packets);
                    probe(codec, packets);
                    break;
                } catch (IOException | RuntimeException refused) {
                    if (codec != null) codec.release();
                    codec = null;
                    if (!active()) return;
                    decoder = MediaCodecDiscovery.findKnownSafeDecoder(mime, -1, rejected);
                    if (decoder == null) throw refused;
                }
            }
            if (codec == null) throw new IOException();
            row.put("decoder", decoder.getName()).put("hardware", !MediaCodecHelper.isSoftwareDecoder(decoder));
            JSONArray pictures = new JSONArray();
            pass(codec, packets, name, R.string.db_prepare, fps, 1, null);
            Pass paced = pass(codec, packets, name, R.string.db_testing, fps, 10, pictures);
            Pass maximum = pass(codec, packets, name, R.string.db_maximum, 0, 2, null);
            row.put("pictures", pictures).put("elapsed_ns", paced.elapsedNs)
                    .put("maximum", maximum.frames * 1e9 / maximum.elapsedNs);
        } catch (Stalled e) {
            row.put("failure", "stall");
        } finally {
            Process.setThreadPriority(Process.THREAD_PRIORITY_DEFAULT);
            try { if (codec != null) codec.release(); }
            finally { surface.release(); texture.release(); }
        }
    }

    private MediaCodec open(MediaCodecInfo decoder, String mime, int w, int h, int fps,
                            boolean hdr, Surface surface, byte[][] packets) throws IOException {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(app);
        boolean av1 = mime.equals("video/av01");
        int mode = PreferenceConfiguration.readAv1LowLatencyMode(prefs);
        boolean off = av1 && mode == PreferenceConfiguration.AV1_LOW_LATENCY_OFF;
        List<String> hung = av1 && mode != PreferenceConfiguration.AV1_LOW_LATENCY_AUTO ? null :
                VendorKeyHangs.recorded(app, VendorKeyHangs.key(decoder.getName(), mime));
        boolean android = !off && (hung == null || !hung.contains(VendorKeyHangs.ANDROID_FLAG));
        int largest = 0;
        for (byte[] packet : packets) largest = Math.max(largest, packet.length);
        for (int attempt = 0; active(); attempt++) {
            MediaFormat format = MediaFormat.createVideoFormat(mime, w, h);
            format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, largest);
            format.setFloat(MediaFormat.KEY_FRAME_RATE, fps / 1000f);
            if (hdr) {
                format.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT2020);
                format.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_ST2084);
            }
            boolean retry = MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, attempt,
                    android, !off && hung == null, true, PreferenceConfiguration.readHevcLowLatencyMode(prefs),
                    PreferenceConfiguration.readMtkLowLatencyMode(prefs), false);
            MediaCodec codec = MediaCodec.createByCodecName(decoder.getName());
            try {
                codec.configure(format, surface, null, 0);
                codec.start();
                return codec;
            } catch (RuntimeException e) {
                codec.release();
                if (!retry) throw e;
            }
        }
        throw new CancellationException();
    }

    // An accepted MediaFormat does not guarantee that this profile will produce output.
    private void probe(MediaCodec codec, byte[][] packets) {
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        long last = System.nanoTime();
        int sent = 0, ready = 0;
        while (active() && ready < 4) {
            if (System.nanoTime() - last > 3 * SECOND) throw new Stalled();
            int input = sent < 4 ? codec.dequeueInputBuffer(0) : -1;
            if (input >= 0) {
                byte[] packet = packets[sent++];
                ByteBuffer buffer = codec.getInputBuffer(input);
                buffer.clear();
                buffer.put(packet);
                codec.queueInputBuffer(input, 0, packet.length, ++nextPts, 0);
            }
            int output = codec.dequeueOutputBuffer(info, 500);
            if (output >= 0) {
                codec.releaseOutputBuffer(output, false);
                ready++;
                last = System.nanoTime();
            }
        }
        if (!active()) throw new CancellationException();
    }

    private static final class Stalled extends RuntimeException {}

    private static final class Pass {
        final long elapsedNs;
        final int frames;

        Pass(long elapsedNs, int frames) {
            this.elapsedNs = elapsedNs;
            this.frames = frames;
        }
    }

    // PTS identifies each submission even if a decoder returns pictures out of order.
    private Pass pass(MediaCodec codec, byte[][] packets, String name, int stage, int fps,
                      int seconds, JSONArray pictures) {
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        LongSparseArray<long[]> pending = new LongSparseArray<>(4);
        long start = System.nanoTime(), last = start, duration = seconds * SECOND;
        int sent = 0, done = 0, percent = -1;
        while (active()) {
            long now = System.nanoTime();
            int position = (int) Math.min(100, (now - start) * 100 / duration);
            if (position != percent) {
                percent = position;
                progress.update(name, stage, percent);
            }
            long due = fps == 0 ? now - start : sent * 1_000_000_000_000L / fps;
            boolean feeding = now - start < duration && due < duration;
            if (!feeding && pending.size() == 0) {
                long elapsed = Math.max(duration, now - start);
                if (done == 0) throw new Stalled();
                return new Pass(elapsed, done);
            }
            if (now - last > 3 * SECOND) throw new Stalled();
            if (feeding && pending.size() < 4 && now - start >= due) {
                int input = codec.dequeueInputBuffer(0);
                if (input >= 0) {
                    ByteBuffer buffer = codec.getInputBuffer(input);
                    byte[] packet = packets[sent++ % packets.length];
                    buffer.clear();
                    buffer.put(packet);
                    long pts = ++nextPts;
                    pending.put(pts, new long[]{due, System.nanoTime() - start});
                    codec.queueInputBuffer(input, 0, packet.length, pts, 0);
                    continue;
                }
            }
            int output = codec.dequeueOutputBuffer(info, 500);
            if (output >= 0) {
                long ready = System.nanoTime();
                codec.releaseOutputBuffer(output, false);
                long[] sample = pending.get(info.presentationTimeUs);
                if (sample == null) continue;
                pending.remove(info.presentationTimeUs);
                last = ready;
                done++;
                if (pictures != null) pictures.put(new JSONArray().put(sample[0]).put(sample[1]).put(ready - start));
            } else if (pending.size() == 0) {
                LockSupport.parkNanos(Math.min(1_000_000L, Math.max(0L, start + due - System.nanoTime())));
            }
        }
        throw new CancellationException();
    }
}
