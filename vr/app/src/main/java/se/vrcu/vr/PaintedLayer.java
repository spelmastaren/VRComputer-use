package se.vrcu.vr;

import android.graphics.Canvas;
import android.os.Handler;
import android.util.Log;
import android.view.Surface;
import java.util.function.Consumer;
import se.vrcu.core.math.Plate;

/** A layer with a drawing on it. Drawing happens on its own thread, so it can never delay a frame. */
final class PaintedLayer {
    private final int id, order;
    private final Surface surface;
    private final Handler painter;
    private Consumer<Canvas> next;
    private boolean scheduled, closed;

    PaintedLayer(int id, int order, int width, int height, Handler painter) {
        this.id = id;
        this.order = order;
        this.painter = painter;
        surface = NativeRoom.createLayer(id, width, height);
    }

    /** If several drawings are asked for in a row, only the last is made. */
    synchronized void paint(Consumer<Canvas> drawing) {
        next = drawing;
        if (scheduled || surface == null) return;
        scheduled = true;
        painter.post(this::draw);
    }

    private synchronized void draw() {
        scheduled = false;
        if (closed) return;
        try {
            Canvas canvas = surface.lockHardwareCanvas();
            try {
                next.accept(canvas);
            } finally {
                surface.unlockCanvasAndPost(canvas);
            }
        } catch (IllegalStateException | IllegalArgumentException e) {
            // Leaving the room takes the surfaces away without waiting for this thread.
            Log.w("vrcu", "layer " + id + " was not drawn", e);
        }
    }

    void place(Plate plate) { NativeRoom.placeLayer(id, order, Placements.of(plate), 1); }
    void hide() { NativeRoom.placeLayer(id, order, new float[0], 0); }

    synchronized void close() {
        closed = true;
        NativeRoom.destroyLayer(id);
    }
}
