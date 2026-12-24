package dev.tether.agent;

import android.content.Context;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.Bundle;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/** Waits for the emulator's restored position to reach the caches an app can read. */
public final class LocationReset {
    private LocationReset() {}

    public static void main(String[] args) {
        try {
            if (args.length != 1) throw new IllegalArgumentException();
            boolean check = "check".equals(args[0]);
            if (!check && !"restore".equals(args[0])) throw new IllegalArgumentException();
            // Keep coordinates out of command lines and diagnostics.
            String position = check ? null : new BufferedReader(
                new InputStreamReader(System.in, StandardCharsets.UTF_8)).readLine();
            if (!check && position == null) throw new IllegalArgumentException();
            if (Looper.getMainLooper() == null) Looper.prepareMainLooper();
            // app_process has no Application. Use the context of the shell running the agent.
            Class<?> type = Class.forName("android.app.ActivityThread");
            Object thread = type.getMethod("systemMain").invoke(null);
            Context system = (Context) type.getMethod("getSystemContext").invoke(thread);
            Context shell = system.createPackageContext("com.android.shell", 0);
            if (confirm(shell.getSystemService(LocationManager.class), position)) {
                System.out.println("confirmed");
                System.exit(0);
            }
        } catch (Exception | LinkageError unavailable) {
            // An image without this API cannot confirm a reset.
        }
        System.exit(1);
    }

    private static boolean confirm(LocationManager manager, String position) throws InterruptedException {
        String[] fields = position == null ? null : position.split(",");
        double latitude = fields == null ? 0 : Double.parseDouble(fields[0]);
        double longitude = fields == null ? 0 : Double.parseDouble(fields[1]);
        List<String> enabled = manager.getProviders(true);
        if (!enabled.contains(LocationManager.GPS_PROVIDER)) return false;
        List<String> providers = new ArrayList<>();
        providers.add(LocationManager.GPS_PROVIDER);
        if (enabled.contains("fused")) providers.add("fused");
        // Without an active listener the emulator can acknowledge the new position while
        // Android keeps serving the old one indefinitely. Check both caches independently.
        HandlerThread thread = new HandlerThread("TetherLocation");
        thread.start();
        LocationListener listener = new LocationListener() {
            @Override public void onLocationChanged(Location location) {}
            @Override public void onStatusChanged(String provider, int status, Bundle extras) {}
            @Override public void onProviderEnabled(String provider) {}
            @Override public void onProviderDisabled(String provider) {}
        };
        try {
            // Even a matching cached fix can be from the previous hold. A provider that
            // accepts a listener but never delivers a new fix must fail the initial check.
            long started = SystemClock.elapsedRealtimeNanos();
            for (String provider : providers) {
                manager.requestLocationUpdates(provider, 500, 0, listener, thread.getLooper());
            }
            long end = SystemClock.elapsedRealtime() + 15000;
            do {
                boolean restored = true;
                for (String provider : providers) {
                    Location fix = manager.getLastKnownLocation(provider);
                    // Allow for rounding in the emulator's GPS sentences.
                    if (fix == null || fix.getElapsedRealtimeNanos() <= started
                        || (position != null && !(Math.abs(fix.getLatitude() - latitude) < 0.00001
                            && Math.abs(fix.getLongitude() - longitude) < 0.00001))) {
                        restored = false;
                        break;
                    }
                }
                if (restored) return true;
                Thread.sleep(200);
            } while (SystemClock.elapsedRealtime() < end);
            return false;
        } finally {
            manager.removeUpdates(listener);
            thread.quitSafely();
        }
    }
}
