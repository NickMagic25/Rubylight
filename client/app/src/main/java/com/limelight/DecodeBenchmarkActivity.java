/** Offline decoder comparison for phones and TV remotes. */
package com.limelight;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.os.Bundle;
import android.view.View;
import android.view.WindowManager;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.Spinner;
import android.widget.TextView;

import com.limelight.binding.video.DecodeRun;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.preferences.SubPage;
import com.limelight.ui.NightjarActivity;
import com.limelight.utils.UiHelper;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.Locale;
import java.util.concurrent.Executors;
import java.util.concurrent.Executor;

public final class DecodeBenchmarkActivity extends NightjarActivity {
    private static final Executor WORKER = Executors.newSingleThreadExecutor(r -> new Thread(r, "Decoder benchmark"));
    private static final String[] SIZES = {"1280 × 720", "1920 × 1080", "2560 × 1440", "3840 × 2160"};
    private static final String[] RATES = {"30", "60", "90", "120", "144", "165", "240"};
    private static String width = "1920", height = "1080", rate = "60", bitrate = "20";
    private static int sizeIndex = 1, rateIndex = 1;
    private static boolean hdr;
    private Spinner sizes, rates;
    private EditText w, h, hz, mbps;
    private CheckBox high;
    private TextView start, copy, report, progress;
    private DecodeRun running;
    private String json;

    @Override protected void onCreate(Bundle state) {
        UiHelper.setLocale(this);
        super.onCreate(state);
        FrameLayout content = SubPage.alone(this, R.string.db_title, this::finish);
        getLayoutInflater().inflate(R.layout.decode_bench, content, true);
        w = field(R.id.db_width, width);
        h = field(R.id.db_height, height);
        hz = field(R.id.db_hz, rate);
        mbps = field(R.id.db_mbps, bitrate);
        high = findViewById(R.id.db_hdr);
        high.setChecked(hdr);
        sizes = spinner(R.id.db_resolution, R.string.db_resolution, SIZES, sizeIndex, w, h);
        rates = spinner(R.id.db_rate, R.string.db_rate, RATES, rateIndex, hz);
        start = findViewById(R.id.db_start);
        progress = findViewById(R.id.db_progress);
        report = findViewById(R.id.db_report);
        copy = findViewById(R.id.db_copy);
        copy.setOnClickListener(v -> {
            ClipboardManager clipboard = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
            clipboard.setPrimaryClip(ClipData.newPlainText(getString(R.string.db_title), json));
            copy.setText(R.string.latency_benchmark_copied);
        });
        start.setOnClickListener(v -> {
            if (running == null) begin();
            else cancel();
        });
    }

    private EditText field(int id, String value) {
        EditText field = findViewById(id);
        field.setText(value);
        field.setSelectAllOnFocus(true);
        return field;
    }

    private Spinner spinner(int id, int label, String[] values, int selected, View... custom) {
        Spinner box = findViewById(id);
        ArrayAdapter<String> adapter = new ArrayAdapter<>(this, android.R.layout.simple_spinner_item);
        adapter.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        for (String value : values) adapter.add(getString(label) + " · " + value + (values == RATES ? " Hz" : ""));
        adapter.add(getString(label) + " · " + getString(R.string.db_custom));
        box.setAdapter(adapter);
        box.setSelection(selected);
        box.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override public void onNothingSelected(AdapterView<?> parent) {}
            @Override public void onItemSelected(AdapterView<?> parent, View view, int position, long item) {
                for (View field : custom) field.setVisibility(position == values.length ? View.VISIBLE : View.GONE);
            }
        });
        return box;
    }

    private void save() {
        sizeIndex = sizes.getSelectedItemPosition();
        rateIndex = rates.getSelectedItemPosition();
        width = w.getText().toString();
        height = h.getText().toString();
        rate = hz.getText().toString();
        bitrate = mbps.getText().toString();
        hdr = high.isChecked();
    }

    private void begin() {
        save();
        String[] size = sizeIndex == SIZES.length ? new String[]{width, height} : SIZES[sizeIndex].split(" × ");
        JSONObject request = new JSONObject();
        progress.setVisibility(View.VISIBLE);
        report.setVisibility(View.GONE);
        copy.setVisibility(View.GONE);
        try {
            request.put("width", size[0]).put("height", size[1]).put("hdr", hdr).put("mbps", bitrate)
                    .put("hz", rateIndex == RATES.length ? rate : RATES[rateIndex]).put("results", new JSONArray());
            if (!NightjarJni.isAvailable()) {
                progress.setText(R.string.db_failure);
                return;
            }
            if (NightjarJni.nativeDecodeReport(request.toString()) == null) {
                progress.setText(R.string.db_invalid);
                return;
            }
        } catch (JSONException e) {
            progress.setText(R.string.db_invalid);
            return;
        }
        busy(true);
        progress.setText(R.string.db_prepare);
        running = new DecodeRun(this, (codec, stage, percent) -> runOnUiThread(() -> {
            if (running != null && start.isEnabled())
                progress.setText(String.format(Locale.getDefault(), "%s · %s %d%%", codec, getString(stage), percent));
        }));
        DecodeRun job = running;
        WORKER.execute(() -> {
            JSONObject result = null;
            int error = R.string.db_failure;
            try {
                result = job.run(request);
                error = 0;
            } catch (OutOfMemoryError e) {
                error = R.string.db_memory;
            } catch (JSONException | RuntimeException | LinkageError e) {
                error = R.string.db_failure;
            } finally {
                JSONObject completed = result;
                int failure = error;
                runOnUiThread(() -> finishRun(completed, failure));
            }
        });
    }

    private void busy(boolean value) {
        for (View v : new View[]{sizes, rates, high, w, h, hz, mbps}) v.setEnabled(!value);
        start.setEnabled(true);
        start.setText(value ? R.string.db_stop : R.string.db_start);
        if (value) getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        else getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    }

    private void cancel() {
        if (running == null) return;
        running.stop();
        start.setEnabled(false);
        progress.setText(R.string.db_stopping);
        getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    }

    @Override protected void onPause() {
        save();
        cancel();
        super.onPause();
    }

    private void finishRun(JSONObject result, int error) {
        if (isDestroyed()) return;
        running = null;
        boolean cancelled = !start.isEnabled();
        busy(false);
        if (error != 0 && !cancelled) { progress.setText(error); return; }
        progress.setVisibility(View.GONE);
        if (result == null || cancelled) return;
        json = result.toString();
        try {
            JSONArray rows = result.getJSONArray("results");
            JSONObject settings = result.getJSONObject("settings");
            StringBuilder text = new StringBuilder(String.format(Locale.getDefault(),
                    "%d × %d · %.3f Hz · %.3f Mbps · %s", settings.getInt("width"), settings.getInt("height"),
                    settings.getInt("fps_milli") / 1000.0, settings.getInt("bitrate_kbps") / 1000.0,
                    settings.getBoolean("hdr") ? "HDR" : "SDR"));
            int best = result.optInt("recommended", -1);
            text.append("\n").append(getString(R.string.db_recommended)).append(" · ")
                    .append(best < 0 ? "—" : rows.getJSONObject(best).getString("codec"));
            for (int i = 0; i < rows.length(); i++) appendRow(text, rows.getJSONObject(i));
            report.setText(text);
            report.setVisibility(View.VISIBLE);
            copy.setText(R.string.db_copy);
            copy.setVisibility(View.VISIBLE);
            copy.setFocusableInTouchMode(true);
            copy.requestFocus();
            copy.post(() -> copy.requestRectangleOnScreen(new android.graphics.Rect(0, 0, copy.getWidth(), copy.getHeight()), true));
        } catch (JSONException e) {
            progress.setVisibility(View.VISIBLE);
            progress.setText(R.string.db_failure);
        }
    }

    private void appendRow(StringBuilder text, JSONObject row) throws JSONException {
        text.append("\n\n").append(row.getString("codec")).append(" · ");
        JSONObject stats = row.optJSONObject("stats");
        if (stats == null) {
            int reason;
            switch (row.optString("failure")) {
                case "hdr": reason = R.string.db_hdr_skip; break;
                case "memory": reason = R.string.db_memory; break;
                case "stall": reason = R.string.db_stall; break;
                case "generation": reason = R.string.db_failure; break;
                default: reason = R.string.db_decoder;
            }
            text.append(getString(reason));
            return;
        }
        String verdict = stats.getString("verdict");
        text.append(getString("Smooth".equals(verdict) ? R.string.db_smooth :
                "Borderline".equals(verdict) ? R.string.db_border : R.string.db_slow));
        text.append(String.format(Locale.getDefault(),
                " · %.2f fps · %s %d/%d · %s %.2f\np50/95/99 %.2f / %.2f / %.2f ms · %.3f Mbps\n%s · %s",
                stats.getDouble("fps"), getString(R.string.db_late), stats.getInt("late"), stats.getInt("frames"),
                getString(R.string.db_maximum), stats.getDouble("highest_fps"), stats.getDouble("p50_ms"),
                stats.getDouble("p95_ms"), stats.getDouble("p99_ms"), row.getInt("actual_kbps") / 1000.0,
                row.getString("decoder"), getString(row.getBoolean("hardware") ? R.string.db_hardware : R.string.db_software)));
    }
}
