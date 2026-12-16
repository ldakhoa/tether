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
    private EditText field;
    private boolean entered;
    private int focusGeneration;
    private boolean ready;

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        android.util.Log.i("TetherPulse", "create");
        target = new View(this);
        target.setSelected(saved != null && saved.getBoolean("red"));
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
            field = new EditText(this) {
                @Override public android.view.inputmethod.InputConnection onCreateInputConnection(
                        android.view.inputmethod.EditorInfo attributes) {
                    android.view.inputmethod.InputConnection connection = super.onCreateInputConnection(attributes);
                    if (connection != null) android.util.Log.i("TetherPulse", "editor");
                    return connection;
                }
                @Override public boolean onKeyPreIme(int code, android.view.KeyEvent event) {
                    if (event.getAction() == android.view.KeyEvent.ACTION_DOWN) {
                        android.util.Log.i("TetherPulse", "preIme");
                    }
                    return super.onKeyPreIme(code, event);
                }
            };
            field.setOnFocusChangeListener((view, focused) ->
                android.util.Log.i("TetherPulse", focused ? "focus" : "blur"));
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

    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putBoolean("red", target.isSelected());
    }

    @Override public void beforeTextChanged(CharSequence text, int start, int count, int after) {}
    @Override public void onTextChanged(CharSequence text, int start, int before, int count) {}
    @Override public void afterTextChanged(android.text.Editable text) {
        android.util.Log.i("TetherPulse", text.length() > 0 ? "updated" : "empty");
        value.setText("Pulse value [" + text + "]");
    }

    @Override public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        if (field != null && event.getAction() == android.view.KeyEvent.ACTION_DOWN) {
            android.util.Log.i("TetherPulse", field.isFocused() ? "key" : "elsewhere");
        }
        return super.dispatchKeyEvent(event);
    }

    // On a fresh AVD the focused window may keep drawing without an entry
    // animation callback. Require focus and either the animation completing
    // or a frame submitted during this same focus interval. The probe still
    // has to decode the new blue picture before sending its one-shot input.
    @Override public void onEnterAnimationComplete() {
        super.onEnterAnimationComplete();
        entered = true;
        showReady();
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (field != null) android.util.Log.i("TetherPulse", focused ? "front" : "back");
        int generation = ++focusGeneration;
        if (!focused || ready) return;
        if (entered) {
            showReady();
        } else if (android.os.Build.VERSION.SDK_INT >= 29 && target.isHardwareAccelerated()) {
            target.getViewTreeObserver().registerFrameCommitCallback(() -> {
                if (generation == focusGeneration) showReady();
            });
            target.invalidate();
        }
    }

    private void showReady() {
        if (!ready && hasWindowFocus() && target.isShown()) {
            ready = true;
            android.util.Log.i("TetherPulse", entered ? "animation" : "frame");
            target.setBackgroundColor(target.isSelected() ? Color.RED : Color.BLUE);
        }
    }
}
