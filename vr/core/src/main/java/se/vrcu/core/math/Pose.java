package se.vrcu.core.math;

public record Pose(Vec3 position, Quat rotation) {
    public static final Pose IDENTITY = new Pose(Vec3.ZERO, Quat.IDENTITY);

    public Vec3 toWorld(Vec3 local) { return rotation.rotate(local).plus(position); }
    public Vec3 toLocal(Vec3 world) { return rotation.inverse().rotate(world.minus(position)); }
    public Pose times(Pose local) { return new Pose(toWorld(local.position), rotation.times(local.rotation)); }
}
