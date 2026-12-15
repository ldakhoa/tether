package dev.tether.pulse;

import android.app.Activity;
import android.graphics.Color;
import android.os.Bundle;
import android.view.View;

public final class Pulse extends Activity {
    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        View target = new View(this);
        target.setBackgroundColor(Color.BLUE);
        target.setContentDescription("Fleet timing target");
        target.setOnClickListener(view -> {
            android.util.Log.i("TetherPulse", "click");
            view.setSelected(!view.isSelected());
            view.setBackgroundColor(view.isSelected() ? Color.RED : Color.BLUE);
        });
        setContentView(target);
    }
}
