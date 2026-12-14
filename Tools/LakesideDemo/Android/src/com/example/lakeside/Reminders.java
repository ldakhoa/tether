package com.example.lakeside;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;

/**
 * The local notification Your trip's Reminder row schedules: five seconds after the press, on a
 * channel of high importance so it also shows as a banner while Lakeside is in front. Opening it
 * brings Lakeside back on Your trip.
 */
final class Reminders {
    /** The action of the intent the notification opens; MainActivity shows Your trip for it. */
    static final String ACTION_OPEN_TRIP = "com.example.lakeside.OPEN_TRIP";
    static final String CHANNEL = "trip";
    static final String TITLE = "Your stay is confirmed";
    static final String BODY = "Lakeside Cabin, Jun 12 – 15. Confirmation LK-2048.";
    static final long DELAY_MS = 5000;
    private static final int NOTIFICATION_ID = 2048;
    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    private Reminders() {}

    static boolean enabled(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        return manager != null && manager.areNotificationsEnabled();
    }

    /**
     * Schedules the reminder in this process. A delay of five seconds is shorter than any inexact
     * alarm's window and an exact alarm needs a permission of its own, so a timer is used; the
     * reminder is lost only if the process ends within those five seconds.
     */
    static void schedule(Context context) {
        Context application = context.getApplicationContext();
        createChannel(application);
        MAIN.postDelayed(() -> post(application), DELAY_MS);
        Events.info("reminder scheduled");
    }

    /**
     * Names the channel in the language shown, once it exists: the system's notification settings
     * show the name, and creating a channel that exists only renames it.
     */
    static void renameChannel(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        if (manager != null && manager.getNotificationChannel(CHANNEL) != null) createChannel(context);
    }

    private static void createChannel(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        if (manager == null) return;
        NotificationChannel channel = new NotificationChannel(CHANNEL, Texts.t("Trip reminders"), NotificationManager.IMPORTANCE_HIGH);
        channel.setDescription(Texts.t("Reminders about your stay."));
        manager.createNotificationChannel(channel);
    }

    private static void post(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        if (manager == null || !manager.areNotificationsEnabled()) return;
        Intent open = new Intent(context, MainActivity.class)
            .setAction(ACTION_OPEN_TRIP)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        PendingIntent content = PendingIntent.getActivity(context, 0, open,
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification notification = new Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(Texts.t(TITLE))
            .setContentText(Texts.t(BODY))
            .setStyle(new Notification.BigTextStyle().bigText(Texts.t(BODY)))
            .setCategory(Notification.CATEGORY_REMINDER)
            .setColor(0xFF105BFF)
            .setContentIntent(content)
            .setAutoCancel(true)
            .build();
        manager.notify(NOTIFICATION_ID, notification);
    }
}
