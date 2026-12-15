package dev.tether.pulse;

import android.app.Activity;
import android.graphics.Color;
import android.os.Bundle;
import android.view.View;

public final class Pulse extends Activity {
    private View target;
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
        setContentView(target);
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
