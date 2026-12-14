package com.example.lakeside;

/** The distance from the device to the cabin, as Your trip's Distance row shows it. */
final class Distance {
    static final double CABIN_LATITUDE = 46.6944;
    static final double CABIN_LONGITUDE = 12.0853;
    /** The mean radius of the Earth, the one the iOS app uses too, so both show the same number. */
    private static final double EARTH_RADIUS_KM = 6371.0;

    private Distance() {}

    /** Great-circle (haversine) distance to the cabin in kilometres. */
    static double kilometresToCabin(double latitude, double longitude) {
        double phi1 = Math.toRadians(latitude);
        double phi2 = Math.toRadians(CABIN_LATITUDE);
        double deltaPhi = Math.toRadians(CABIN_LATITUDE - latitude);
        double deltaLambda = Math.toRadians(CABIN_LONGITUDE - longitude);
        double a = Math.sin(deltaPhi / 2) * Math.sin(deltaPhi / 2)
            + Math.cos(phi1) * Math.cos(phi2) * Math.sin(deltaLambda / 2) * Math.sin(deltaLambda / 2);
        return 2 * EARTH_RADIUS_KM * Math.asin(Math.min(1, Math.sqrt(a)));
    }

    /** Whole kilometres as shown: 0 under one kilometre, otherwise rounded to the nearest. */
    static long shownKilometres(double kilometres) {
        return kilometres < 1 ? 0 : Math.round(kilometres);
    }
}
