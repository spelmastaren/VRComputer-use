package se.vrcu.core.math;

/**
 * A flat rectangle in the room. Local x runs right, local y runs up the plate and local z points
 * out of its front, with the origin in the middle.
 */
public record Plate(Pose pose, float width, float height) {
    /** Distance from the left and top edges, in metres, plus height above the surface. */
    public Vec3 fromTopLeft(Vec3 world) {
        Vec3 p = pose.toLocal(world);
        return new Vec3(p.x() + width / 2, height / 2 - p.y(), p.z());
    }

    public boolean contains(float u, float v) { return u >= 0 && v >= 0 && u <= width && v <= height; }
}
