package se.vrcu.core.input;

/** Motion and buttons from a real mouse, kept as whole pixels without losing the fractions. */
public final class PhysicalMouse {
    private static final String[] NAMES = {"left", "right", "middle", "x1", "x2"};

    private final InputSink sink;
    private float restX, restY, wheelX, wheelY;
    private int buttons;

    public PhysicalMouse(InputSink sink) { this.sink = sink; }

    public void move(float dx, float dy) {
        restX += dx;
        restY += dy;
        int x = (int) restX, y = (int) restY;
        restX -= x;
        restY -= y;
        sink.moveMouse(x, y);
    }

    /** In notches. */
    public void scroll(float dx, float dy) {
        wheelX += dx * 120;
        wheelY += dy * 120;
        int x = (int) wheelX, y = (int) wheelY;
        wheelX -= x;
        wheelY -= y;
        sink.wheel(x, y);
    }

    /** Android's button mask, whose five lowest bits are left, right, middle, back and forward. */
    public void setButtons(int mask) {
        for (int i = 0; i < NAMES.length; i++) {
            int bit = 1 << i;
            if (((mask ^ buttons) & bit) != 0) sink.mouseButton(NAMES[i], (mask & bit) != 0);
        }
        buttons = mask;
    }
}
