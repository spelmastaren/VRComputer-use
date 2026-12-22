package se.vrcu.vr.draw;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;

/** Shared look. Drawings are in millimetres, and the see-through colours let the real table and hands show. */
final class Style {
    static final int PLATE = 0xB0101820, KEY = 0xC8263440, KEY_DARK = 0xC81B262F, LIT = 0xFF5CC8FF;
    static final int TEXT = 0xFFF2F6F8, SECOND = 0xFFFFC46B, THIRD = 0xFF8FD8FF, LIT_TEXT = 0xFF06131C;
    static final int WARN = 0xFFE2553F;

    private static final Typeface FACE = Typeface.create("sans-serif-medium", Typeface.NORMAL);
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint text = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.SUBPIXEL_TEXT_FLAG);
    private final RectF rect = new RectF();

    Style() { text.setTypeface(FACE); }

    void box(Canvas c, float x, float y, float w, float h, float radius, int colour) {
        fill.setColor(colour);
        rect.set(x, y, x + w, y + h);
        c.drawRoundRect(rect, radius, radius, fill);
    }

    /** Text centred on a point, made smaller if it would not fit. */
    void centred(Canvas c, String s, float x, float y, float size, float room, int colour) {
        draw(c, s, x, y, size, room, colour, Paint.Align.CENTER);
    }

    void left(Canvas c, String s, float x, float y, float size, float room, int colour) {
        draw(c, s, x, y, size, room, colour, Paint.Align.LEFT);
    }

    private void draw(Canvas c, String s, float x, float y, float size, float room, int colour, Paint.Align align) {
        if (s.isEmpty()) return;
        text.setTextAlign(align);
        text.setColor(colour);
        // Glyphs are laid out ten times too large, since Android rounds text this small.
        text.setTextSize(size * 10);
        float width = text.measureText(s) / 10;
        if (width > room) text.setTextSize(size * 10 * room / width);
        c.save();
        c.translate(x, y);
        c.scale(0.1f, 0.1f);
        c.drawText(s, 0, -(text.ascent() + text.descent()) / 2, text);
        c.restore();
    }
}
