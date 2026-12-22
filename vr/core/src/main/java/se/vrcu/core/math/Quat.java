package se.vrcu.core.math;

/** A unit rotation. */
public record Quat(float x, float y, float z, float w) {
    public static final Quat IDENTITY = new Quat(0, 0, 0, 1);

    /** Turn to the left for positive angles, seen from above. */
    public static Quat yaw(float radians) {
        return new Quat(0, (float) Math.sin(radians / 2), 0, (float) Math.cos(radians / 2));
    }

    /** Tilt upwards for positive angles. */
    public static Quat pitch(float radians) {
        return new Quat((float) Math.sin(radians / 2), 0, 0, (float) Math.cos(radians / 2));
    }

    /** Applies {@code o} first, then this. */
    public Quat times(Quat o) {
        return new Quat(
                w * o.x + x * o.w + y * o.z - z * o.y,
                w * o.y - x * o.z + y * o.w + z * o.x,
                w * o.z + x * o.y - y * o.x + z * o.w,
                w * o.w - x * o.x - y * o.y - z * o.z);
    }

    public Quat inverse() { return new Quat(-x, -y, -z, w); }

    public Vec3 rotate(Vec3 v) {
        float tx = 2 * (y * v.z() - z * v.y());
        float ty = 2 * (z * v.x() - x * v.z());
        float tz = 2 * (x * v.y() - y * v.x());
        return new Vec3(
                v.x() + w * tx + y * tz - z * ty,
                v.y() + w * ty + z * tx - x * tz,
                v.z() + w * tz + x * ty - y * tx);
    }

    /** The heading only, so a tilted head still gives a level workspace. */
    public float yaw() {
        Vec3 f = rotate(new Vec3(0, 0, -1));
        return (float) Math.atan2(-f.x(), -f.z());
    }
}
