package dev.tether.pulse;

import android.app.Activity;
import android.graphics.Color;
import android.os.Bundle;
import android.view.View;
import android.view.Gravity;
import android.view.WindowInsets;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.TextView;

public final class Pulse extends Activity implements android.text.TextWatcher {
    private View target;
    private TextView value;
    private boolean entered;
    private boolean ready;

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        target = new View(this);
        target.setBackgroundColor(Color.BLACK);
        target.setContentDescription("Fleet timing target");
        target.setOnClickListener(view -> {
            android.util.Log.i("TetherPulse", "click");
            view.setSelected(!view.isSelected());
            view.setBackgroundColor(view.isSelected() ? Color.RED : Color.BLUE);
        });
        if (getIntent().getBooleanExtra("keyboard", false)) {
            FrameLayout surface = new FrameLayout(this);
            surface.addView(target, FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT);
            // A fresh AVD must not show the IME before the test taps the field.
            surface.setFocusableInTouchMode(true);
            getWindow().setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN);
            float dp = getResources().getDisplayMetrics().density;
            // Watch should change only for a touch near (120, 240) display points.
            // Consume other gestures, including a stray hit on the background.
            target.setOnTouchListener((view, event) ->
                Math.abs(event.getRawX() / dp - 120) > 12 || Math.abs(event.getRawY() / dp - 240) > 12);
            EditText field = new EditText(this);
            field.setContentDescription("Pulse input");
            field.setSingleLine(true);
            field.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            FrameLayout.LayoutParams position = new FrameLayout.LayoutParams((int)(178 * dp), (int)(54 * dp), Gravity.END);
            position.topMargin = (int)(52 * dp);
            surface.addView(field, position);
            TextView status = new TextView(this);
            status.setTextColor(Color.WHITE);
            FrameLayout.LayoutParams label = new FrameLayout.LayoutParams((int)(178 * dp), (int)(35 * dp), Gravity.END);
            label.topMargin = (int)(108 * dp);
            surface.addView(status, label);
            value = new TextView(this);
            value.setTextColor(Color.WHITE);
            value.setText("Pulse value []");
            FrameLayout.LayoutParams readout = new FrameLayout.LayoutParams((int)(178 * dp), (int)(30 * dp), Gravity.END);
            readout.topMargin = (int)(143 * dp);
            surface.addView(value, readout);
            field.addTextChangedListener(this);
            surface.setOnApplyWindowInsetsListener((view, insets) -> {
                status.setText(insets.isVisible(WindowInsets.Type.ime()) ? "Pulse keyboard visible" : "Pulse keyboard hidden");
                return insets;
            });
            setContentView(surface);
            surface.requestFocus();
        } else {
            setContentView(target);
        }
    }

    @Override public void beforeTextChanged(CharSequence text, int start, int count, int after) {}
    @Override public void onTextChanged(CharSequence text, int start, int before, int count) {}
    @Override public void afterTextChanged(android.text.Editable text) {
        value.setText("Pulse value [" + text + "]");
    }

    // The first drawn frame can precede input delivery during a cold launch.
    // Signal readiness only after both Android callbacks, never on refocus.
    @Override public void onEnterAnimationComplete() {
        super.onEnterAnimationComplete();
        entered = true;
        showReady();
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) showReady();
    }

    private void showReady() {
        if (!ready && entered && hasWindowFocus()) {
            ready = true;
            target.setBackgroundColor(Color.BLUE);
        }
    }
}
