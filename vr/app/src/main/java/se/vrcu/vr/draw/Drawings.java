package se.vrcu.vr.draw;

import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.PorterDuff;
import java.util.List;
import java.util.Set;
import se.vrcu.core.input.SwedishKeyboard;
import se.vrcu.core.input.SwedishKeyboard.Key;
import se.vrcu.core.input.SwedishKeyboard.Rect;
import se.vrcu.core.input.VirtualTrackpad;
import se.vrcu.core.ui.ControlPanel;
import se.vrcu.core.ui.ControlPanel.Action;

/** Draws the keyboard, trackpad, panel and finger marks. The canvas is scaled so that one unit is a millimetre. */
public final class Drawings {
    public static final int PIXELS_PER_MM = 4;
    private static final float U = SwedishKeyboard.UNIT * 1000, INSET = 0.7f;

    private final Style style = new Style();

    private static void begin(Canvas c) {
        c.drawColor(Color.TRANSPARENT, PorterDuff.Mode.CLEAR);
        c.save();
        c.scale(PIXELS_PER_MM, PIXELS_PER_MM);
    }

    public void keyboard(Canvas c, Set<Integer> lit) {
        begin(c);
        style.box(c, 0, 0, SwedishKeyboard.COLUMNS * U, SwedishKeyboard.ROWS * U, 5, Style.PLATE);
        for (Key k : SwedishKeyboard.KEYS) key(c, k, lit.contains(k.scancode()));
        c.restore();
    }

    private void key(Canvas c, Key k, boolean lit) {
        boolean character = k.label().length() == 1 && "⌫↑↓←→".indexOf(k.label().charAt(0)) < 0 || k.scancode() == 0x39;
        int colour = lit ? Style.LIT : character ? Style.KEY : Style.KEY_DARK;
        List<Rect> areas = k.areas();
        if (areas.size() == 2) enter(c, areas, colour);
        else box(c, areas.get(0), colour);

        Rect r = areas.get(0);
        float x = r.x() * U, y = r.y() * U, w = r.w() * U, h = r.h() * U;
        int main = lit ? Style.LIT_TEXT : Style.TEXT;
        int second = lit ? Style.LIT_TEXT : Style.SECOND, third = lit ? Style.LIT_TEXT : Style.THIRD;
        if (k.shift().isEmpty() && k.altGr().isEmpty()) {
            style.centred(c, k.label(), x + w / 2, y + h / 2, k.label().length() == 1 ? 7 : 4.4f, w - 4, main);
        } else if (k.shift().isEmpty()) {
            style.centred(c, k.label(), x + w / 2 - 2, y + h / 2 - 1, 7, w, main);
            style.centred(c, k.altGr(), x + w - 5, y + h - 5, 4.6f, w, third);
        } else {
            style.centred(c, k.shift(), x + 5.5f, y + 5.5f, 5, w, second);
            style.centred(c, k.label(), x + 5.5f, y + h - 6, 6, w, main);
            style.centred(c, k.altGr(), x + w - 5, y + h - 6, 5, w, third);
        }
    }

    private void box(Canvas c, Rect r, int colour) {
        style.box(c, r.x() * U + INSET, r.y() * U + INSET, r.w() * U - 2 * INSET, r.h() * U - 2 * INSET, 2.4f, colour);
    }

    /** One shape from two overlapping boxes. The overlap is clipped, or see-through colours would add up there. */
    private void enter(Canvas c, List<Rect> areas, int colour) {
        Rect top = areas.get(0), bottom = areas.get(1);
        box(c, top, colour);
        c.save();
        c.clipRect(0, top.y() * U + top.h() * U - INSET, SwedishKeyboard.COLUMNS * U, SwedishKeyboard.ROWS * U);
        box(c, new Rect(bottom.x(), bottom.y() - 0.5f, bottom.w(), bottom.h() + 0.5f), colour);
        c.restore();
    }

    public void trackpad(Canvas c, boolean left, boolean right) {
        begin(c);
        float w = VirtualTrackpad.WIDTH * 1000, h = VirtualTrackpad.HEIGHT * 1000, b = VirtualTrackpad.BUTTONS * 1000;
        style.box(c, 0, 0, w, h, 6, Style.PLATE);
        style.box(c, 2, 2, w - 4, h - b - 3, 5, Style.KEY);
        style.box(c, 2, h - b, w / 2 - 3, b - 2, 4, left ? Style.LIT : Style.KEY_DARK);
        style.box(c, w / 2 + 1, h - b, w / 2 - 3, b - 2, 4, right ? Style.LIT : Style.KEY_DARK);
        style.centred(c, "Vänster", w / 4, h - b / 2 - 1, 4.4f, w, left ? Style.LIT_TEXT : Style.TEXT);
        style.centred(c, "Höger", w * 3 / 4, h - b / 2 - 1, 4.4f, w, right ? Style.LIT_TEXT : Style.TEXT);
        c.restore();
    }

    public void panel(Canvas c, ControlPanel panel, ControlPanel.Button pressed) {
        begin(c);
        float w = panel.width() * 1000, h = panel.height() * 1000;
        style.box(c, 0, 0, w, h, 6, panel.title().isEmpty() ? Style.PLATE : 0xE0101820);
        style.left(c, panel.title(), 12, 20, 13, w - 24, Style.TEXT);
        style.left(c, panel.text(), 12, 42, 8.5f, w - 24, 0xFFC4D0D8);
        for (ControlPanel.Button b : panel.buttons()) {
            // Buttons are made anew when the panel changes, so the action tells them apart.
            boolean down = pressed != null && pressed.action() == b.action();
            boolean main = b.action() == Action.START || b.action() == Action.CONFIRM_START;
            int colour = down ? Style.LIT : main ? Style.WARN : Style.KEY;
            float x = b.x() * 1000, y = b.y() * 1000, bw = b.w() * 1000, bh = b.h() * 1000;
            style.box(c, x + 1, y + 1, bw - 2, bh - 2, 5, colour);
            style.centred(c, b.label(), x + bw / 2, y + bh / 2, 8.5f, bw - 8, down ? Style.LIT_TEXT : Style.TEXT);
        }
        c.restore();
    }

    /** A ring that is seen on both light and dark. */
    public void mark(Canvas c, int size) {
        c.drawColor(Color.TRANSPARENT, PorterDuff.Mode.CLEAR);
        Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        p.setColor(0xC0000000);
        c.drawCircle(size / 2f, size / 2f, size * 0.48f, p);
        p.setColor(0xF0FFFFFF);
        c.drawCircle(size / 2f, size / 2f, size * 0.38f, p);
    }
}
