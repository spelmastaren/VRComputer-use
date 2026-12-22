package se.vrcu.core;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import se.vrcu.core.input.*;
import se.vrcu.core.input.SwedishKeyboard.*;
import se.vrcu.core.math.*;
import se.vrcu.core.net.HostSession.State;
import se.vrcu.core.ui.ControlPanel;
import se.vrcu.core.ui.ControlPanel.Action;

/** Moves simulated fingers through the room at 90 frames a second and looks at what reaches the host. */
class WorkspaceTest {
    private static final long FRAME = 11_111_111;
    private static final float RADIUS = 0.007f;
    private static final int LEFT = Fingertip.LEFT_INDEX, RIGHT = Fingertip.RIGHT_INDEX, MIDDLE = 7;

    private final Recorder host = new Recorder();
    private final List<Action> actions = new ArrayList<>();
    private final Workspace w = new Workspace(host, actions::add);
    private final Pose head = new Pose(new Vec3(0.3f, 1.2f, -0.5f), Quat.yaw(0.5f));
    private final java.util.Map<Integer, Vec3> fingers = new java.util.TreeMap<>();
    private long now = 5_000_000_000L;

    @BeforeEach void connect() {
        w.setConnection(true, true);
        w.setPanel(panel(State.CONNECTED, false));
        frames(1);
    }

    private static ControlPanel panel(State state, boolean open) {
        return ControlPanel.build(new ControlPanel.Input(state, "", 12, false, open, true, false, true, false, false, true));
    }

    private void frames(int count) {
        for (int i = 0; i < count; i++) {
            now += FRAME;
            w.frame(now, head, fingers.entrySet().stream()
                    .map(e -> new Fingertip(e.getKey(), e.getValue(), RADIUS)).toList());
        }
    }

    /** Places a finger over a plate, with the height measured from the skin. */
    private void put(int finger, Plate p, float u, float v, float height) {
        fingers.put(finger, p.pose().toWorld(new Vec3(u - p.width() / 2, p.height() / 2 - v, height + RADIUS)));
        frames(1);
    }

    private void touch(int finger, Plate p, float u, float v) {
        for (float h = 0.03f; h >= 0; h -= 0.006f) put(finger, p, u, v, h);
        put(finger, p, u, v, 0);
    }

    private void lift(int finger, Plate p, float u, float v) {
        for (float h = 0; h <= 0.03f; h += 0.006f) put(finger, p, u, v, h);
    }

    private void tapKey(int finger, int code) {
        float[] c = centre(code);
        touch(finger, w.keyboardPlate(), c[0], c[1]);
        lift(finger, w.keyboardPlate(), c[0], c[1]);
    }

    private static float[] centre(int code) {
        Rect r = SwedishKeyboard.byScancode(code).areas().get(0);
        return new float[] {(r.x() + r.w() / 2) * SwedishKeyboard.UNIT, (r.y() + r.h() / 2) * SwedishKeyboard.UNIT};
    }

    @Test void everyKeyCanBePressedWithAFinger() {
        for (Key k : SwedishKeyboard.KEYS) {
            host.log.clear();
            tapKey(RIGHT, k.scancode());
            String hex = Integer.toHexString(k.scancode());
            assertEquals("+" + hex, host.log.get(0), k.label());
            w.setForced(false, false);
            w.setConnection(false, true);
            w.setConnection(true, true);
            assertEquals("-" + hex, host.log.get(host.log.size() - 1), k.label());
        }
    }

    @Test void keyboardLiesLevelWithEscFarAwayToTheLeft() {
        Plate k = w.keyboardPlate();
        assertEquals(1, k.pose().rotation().rotate(new Vec3(0, 0, 1)).y(), 1e-4);
        Vec3 esc = head.toLocal(k.pose().toWorld(new Vec3(-k.width() / 2, k.height() / 2, 0)));
        Vec3 space = head.toLocal(k.pose().toWorld(new Vec3(0, -k.height() / 2, 0)));
        assertTrue(esc.x() < -0.1 && esc.z() < space.z());
        assertTrue(w.trackpadPlate().pose().position().y() == k.pose().position().y());
    }

    @Test void trackingNoiseOnARestingFingerTypesOnce() {
        float[] c = centre(0x1E);
        touch(RIGHT, w.keyboardPlate(), c[0], c[1]);
        for (int i = 0; i < 20; i++) put(RIGHT, w.keyboardPlate(), c[0], c[1], i % 2 == 0 ? -0.004f : 0.008f);
        lift(RIGHT, w.keyboardPlate(), c[0], c[1]);
        assertEquals(List.of("+1e", "-1e"), host.log);
    }

    @Test void fingerSlidingInFromTheSideOrBelowDoesNotType() {
        Plate k = w.keyboardPlate();
        for (float u = -0.05f; u < 0.2f; u += 0.01f) put(RIGHT, k, u, 0.06f, 0);
        fingers.clear();
        for (float h = -0.1f; h < 0.05f; h += 0.004f) put(RIGHT, k, 0.1f, 0.06f, h);
        assertTrue(host.log.isEmpty());
    }

    @Test void ringAndLittleFingersMayRest() {
        float[] c = centre(0x1E);
        touch(4, w.keyboardPlate(), c[0], c[1]);
        touch(8, w.keyboardPlate(), c[0], c[1]);
        assertTrue(host.log.isEmpty());
    }

    @Test void altGrTappedFirstGivesAtSign() {
        tapKey(RIGHT, 0xE038);
        tapKey(RIGHT, 0x03);
        tapKey(RIGHT, 0x1E);
        assertEquals(List.of("+e038", "+3", "-3", "-e038", "+1e", "-1e"), host.log);
    }

    @Test void shiftHeldWithTheOtherHandEndsWhenLifted() {
        float[] s = centre(0x2A);
        touch(LEFT, w.keyboardPlate(), s[0], s[1]);
        tapKey(RIGHT, 0x1E);
        tapKey(RIGHT, 0x1F);
        lift(LEFT, w.keyboardPlate(), s[0], s[1]);
        assertEquals("+2a", host.log.get(0));
        assertEquals("-2a", host.log.get(host.log.size() - 1));
        assertEquals(6, host.log.size());
        assertTrue(w.litKeys().isEmpty());
    }

    @Test void secondTapOnShiftLetsGo() {
        tapKey(RIGHT, 0x2A);
        assertEquals(java.util.Set.of(0x2A), w.litKeys());
        tapKey(RIGHT, 0x2A);
        assertEquals(List.of("+2a", "-2a"), host.log);
    }

    @Test void aHeldKeyIsSentOnceAndTheWindowsKeyIsNotLatched() {
        for (int code : new int[] {0x1E, 0xE05B}) {
            host.log.clear();
            float[] c = centre(code);
            touch(RIGHT, w.keyboardPlate(), c[0], c[1]);
            frames(120);
            lift(RIGHT, w.keyboardPlate(), c[0], c[1]);
            String hex = Integer.toHexString(code);
            assertEquals(List.of("+" + hex, "-" + hex), host.log);
        }
    }

    @Test void trackpadMovesClicksAndRightClicks() {
        Plate p = w.trackpadPlate();
        touch(RIGHT, p, 0.05f, 0.05f);
        for (int i = 0; i < 20; i++) put(RIGHT, p, 0.05f + i * 0.002f, 0.05f, 0);
        lift(RIGHT, p, 0.09f, 0.05f);
        assertTrue(host.mouseX > 200, "moved " + host.mouseX);
        assertEquals(0, host.mouseY, 2);
        assertTrue(host.log.isEmpty(), "a stroke is not a click");

        touch(RIGHT, p, 0.05f, 0.05f);
        lift(RIGHT, p, 0.05f, 0.05f);
        frames(40);
        assertEquals(List.of("+left", "-left"), host.log);

        host.log.clear();
        for (float h : new float[] {0.03f, 0, 0, 0.03f}) {
            put(RIGHT, p, 0.05f, 0.05f, h);
            put(MIDDLE, p, 0.07f, 0.05f, h);
        }
        frames(40);
        assertEquals(List.of("+right", "-right"), host.log);
    }

    @Test void doubleTapIsADoubleClickAndTapThenStrokeDrags() {
        Plate p = w.trackpadPlate();
        for (int i = 0; i < 2; i++) {
            touch(RIGHT, p, 0.05f, 0.05f);
            lift(RIGHT, p, 0.05f, 0.05f);
        }
        frames(40);
        assertEquals(List.of("+left", "-left", "+left", "-left"), host.log);

        host.log.clear();
        touch(RIGHT, p, 0.05f, 0.05f);
        lift(RIGHT, p, 0.05f, 0.05f);
        touch(RIGHT, p, 0.05f, 0.05f);
        for (int i = 0; i < 40; i++) put(RIGHT, p, 0.05f + i * 0.001f, 0.05f, 0);
        assertEquals(List.of("+left"), host.log);
        lift(RIGHT, p, 0.09f, 0.05f);
        assertEquals(List.of("+left", "-left"), host.log);
        assertTrue(host.mouseX > 50);
    }

    @Test void twoFingersScroll() {
        Plate p = w.trackpadPlate();
        touch(RIGHT, p, 0.05f, 0.03f);
        touch(MIDDLE, p, 0.07f, 0.03f);
        for (int i = 0; i < 20; i++) {
            put(RIGHT, p, 0.05f, 0.03f + i * 0.002f, 0);
            put(MIDDLE, p, 0.07f, 0.03f + i * 0.002f, 0);
        }
        assertTrue(host.wheelY > 240, "scrolled " + host.wheelY);
        assertEquals(0, host.mouseX);
        assertEquals(0, host.wheelX);
    }

    @Test void trackpadButtonHoldsWhileTheOtherHandMoves() {
        Plate p = w.trackpadPlate();
        touch(LEFT, p, 0.03f, p.height() - 0.01f);
        touch(RIGHT, p, 0.1f, 0.05f);
        for (int i = 0; i < 20; i++) put(RIGHT, p, 0.1f, 0.05f - i * 0.002f, 0);
        assertEquals(List.of("+left"), host.log);
        assertTrue(host.mouseY < -50);
        lift(LEFT, p, 0.03f, p.height() - 0.01f);
        assertEquals(List.of("+left", "-left"), host.log);
    }

    @Test void eachRealDeviceHidesOnlyItsVirtualTwin() {
        assertTrue(w.keyboardShown() && w.trackpadShown());
        w.setPhysical(true, false);
        assertTrue(w.keyboardShown() && !w.trackpadShown());
        w.setPhysical(false, true);
        assertTrue(!w.keyboardShown() && w.trackpadShown());
        w.setPhysical(true, true);
        assertFalse(w.keyboardShown() || w.trackpadShown());
        w.setForced(true, false);
        assertTrue(w.keyboardShown());
        w.setForced(false, false);
        w.setPhysical(false, false);
        assertTrue(w.keyboardShown() && w.trackpadShown());
    }

    @Test void hidingTheKeyboardLetsGoOfTheHeldKey() {
        float[] a = centre(0x1E);
        touch(RIGHT, w.keyboardPlate(), a[0], a[1]);
        w.setPhysical(false, true);
        assertEquals(List.of("+1e", "-1e"), host.log);
    }

    @Test void desktopClientInControlHidesBoth() {
        w.setConnection(true, false);
        assertFalse(w.keyboardShown() || w.trackpadShown());
        w.setForced(true, true);
        assertFalse(w.keyboardShown() || w.trackpadShown());
    }

    @Test void placingFollowsTheTableAndTheHands() {
        w.placeOnTable(now);
        assertFalse(w.keyboardShown());
        Vec3 left = new Vec3(0.1f, 0.74f, -1.0f), right = new Vec3(0.4f, 0.74f, -1.1f);
        fingers.put(LEFT, left);
        fingers.put(RIGHT, right);
        frames(90);
        assertTrue(w.placing(), "waits for the finger that pressed the button");
        frames(180);
        assertFalse(w.placing());
        Plate k = w.keyboardPlate();
        Vec3 middle = k.pose().position();
        assertEquals(0.25f, middle.x(), 1e-3);
        assertEquals(0.74f - RADIUS, middle.y(), 1e-3);
        Vec3 across = k.pose().rotation().rotate(new Vec3(1, 0, 0));
        assertEquals(1, across.dot(right.minus(left).times(1 / right.minus(left).length())), 1e-4);
        assertTrue(host.log.isEmpty(), "the resting fingers type nothing");
        frames(30);
        assertTrue(host.log.isEmpty());
    }

    @Test void savedPlaceFromAnotherRoomIsNotUsed() {
        Workspace other = new Workspace(host, actions::add);
        other.restore(1, new Pose(new Vec3(6, 0.7f, 6), Quat.IDENTITY));
        other.frame(now, head, List.of());
        assertTrue(other.table().position().minus(head.position()).length() < 1);
        Pose saved = new Pose(new Vec3(0.3f, 0.7f, -0.9f), Quat.yaw(0.4f));
        Workspace same = new Workspace(host, actions::add);
        same.restore(1, saved);
        same.frame(now, head, List.of());
        assertEquals(saved, same.table());
    }

    @Test void panelButtonsWorkAndFaceTheUser() {
        w.setPanel(panel(State.LOOKS_OFF, true));
        for (ControlPanel.Button b : panel(State.LOOKS_OFF, true).buttons()) {
            touch(RIGHT, w.panelPlate(), b.x() + b.w() / 2, b.y() + b.h() / 2);
            lift(RIGHT, w.panelPlate(), b.x() + b.w() / 2, b.y() + b.h() / 2);
        }
        assertEquals(List.of(Action.START, Action.RETRY, Action.PLACE_ON_TABLE, Action.CENTRE_SCREENS,
                Action.LARGER, Action.SMALLER, Action.KEYBOARD, Action.TRACKPAD, Action.ROOM, Action.QUIT), actions);
        Plate p = w.panelPlate();
        Vec3 normal = p.pose().rotation().rotate(new Vec3(0, 0, 1));
        assertTrue(normal.dot(head.position().minus(p.pose().position())) > 0);
        Vec3 top = p.pose().rotation().rotate(new Vec3(0, 1, 0));
        assertTrue(top.y() > 0.5);
        assertTrue(host.log.isEmpty());
    }

    @Test void startIsOfferedOnlyWhenTheComputerLooksOff() {
        for (State s : State.values()) {
            boolean offered = panel(s, true).buttons().stream().anyMatch(
                    b -> b.action() == Action.START || b.action() == Action.CONFIRM_START);
            assertEquals(s == State.LOOKS_OFF || s == State.CONFIRM_START, offered, s.name());
        }
    }
}
