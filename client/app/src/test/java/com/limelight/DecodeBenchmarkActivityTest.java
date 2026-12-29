/** Settings, report and remote focus for the offline decoder test. */
package com.limelight;

import android.app.Application;
import android.view.View;
import android.widget.EditText;
import android.widget.Spinner;
import android.widget.TextView;

import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class DecodeBenchmarkActivityTest {
    @Test public void customFieldsAndCopyFocus() throws Exception {
        try (ActivityController<DecodeBenchmarkActivity> controller =
                     Robolectric.buildActivity(DecodeBenchmarkActivity.class).setup()) {
            DecodeBenchmarkActivity activity = controller.get();
            Spinner size = activity.findViewById(R.id.db_resolution);
            int custom = size.getCount() - 1;
            size.getOnItemSelectedListener().onItemSelected(size, null, custom, custom);
            assertEquals(View.VISIBLE, activity.findViewById(R.id.db_width).getVisibility());
            size.getOnItemSelectedListener().onItemSelected(size, null, 0, 0);
            assertEquals(View.GONE, activity.findViewById(R.id.db_height).getVisibility());
            JSONObject result = new JSONObject("{settings:{width:1920,height:1080,fps_milli:60000,"
                    + "bitrate_kbps:20000,hdr:false},results:[{codec:HEVC,failure:memory}]}");
            ReflectionHelpers.callInstanceMethod(activity, "finishRun",
                    ClassParameter.from(JSONObject.class, result), ClassParameter.from(int.class, 0));
            assertTrue(activity.findViewById(R.id.db_copy).hasFocus());
            TextView text = activity.findViewById(R.id.db_report);
            assertTrue(text.getText().toString().contains(activity.getString(R.string.db_memory)));
        }
    }

    @Test public void invalidBitrateDoesNotStartWorker() {
        try (ActivityController<DecodeBenchmarkActivity> controller =
                     Robolectric.buildActivity(DecodeBenchmarkActivity.class).setup()) {
            DecodeBenchmarkActivity activity = controller.get();
            EditText rate = activity.findViewById(R.id.db_mbps);
            rate.setText("501");
            activity.findViewById(R.id.db_start).performClick();
            assertNull(ReflectionHelpers.getField(activity, "running"));
            TextView message = activity.findViewById(R.id.db_progress);
            assertEquals(activity.getString(R.string.db_invalid), message.getText().toString());
            rate.setText("20");
        }
    }
}
