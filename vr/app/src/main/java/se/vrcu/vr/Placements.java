package se.vrcu.vr;

import java.util.List;
import se.vrcu.core.Workspace;
import se.vrcu.core.math.Plate;
import se.vrcu.core.math.Pose;

/** Packs places in the room the way {@link NativeRoom#placeLayer} reads them. */
final class Placements {
    private Placements() {}

    static float[] of(Plate plate) {
        float[] out = new float[NativeRoom.PLACEMENT_FLOATS];
        write(out, 0, plate.pose(), plate.width(), plate.height());
        return out;
    }

    static float[] of(List<Workspace.Mark> marks) {
        float[] out = new float[marks.size() * NativeRoom.PLACEMENT_FLOATS];
        for (int i = 0; i < marks.size(); i++) {
            Workspace.Mark m = marks.get(i);
            write(out, i * NativeRoom.PLACEMENT_FLOATS, m.pose(), m.size(), m.size());
        }
        return out;
    }

    private static void write(float[] out, int at, Pose pose, float width, float height) {
        out[at] = pose.position().x();
        out[at + 1] = pose.position().y();
        out[at + 2] = pose.position().z();
        out[at + 3] = pose.rotation().x();
        out[at + 4] = pose.rotation().y();
        out[at + 5] = pose.rotation().z();
        out[at + 6] = pose.rotation().w();
        out[at + 7] = width;
        out[at + 8] = height;
    }
}
