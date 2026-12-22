package se.vrcu.vr;

import android.hardware.input.InputManager;
import android.os.Handler;
import android.os.Looper;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import se.vrcu.core.input.InputGate;
import se.vrcu.core.input.PhysicalMouse;
import se.vrcu.core.input.ScanCodes;

/** A real mouse and keyboard connected to the headset, by Bluetooth or USB. Used on the main thread. */
final class PhysicalInput implements InputManager.InputDeviceListener {
    interface Listener { void onDevices(boolean mouse, boolean keyboard); }

    private static final int BUTTONS = MotionEvent.BUTTON_PRIMARY | MotionEvent.BUTTON_SECONDARY
            | MotionEvent.BUTTON_TERTIARY | MotionEvent.BUTTON_BACK | MotionEvent.BUTTON_FORWARD;

    private final InputManager devices;
    private final View view;
    private final InputGate gate;
    private final PhysicalMouse mouse;
    private final Listener listener;
    private boolean hasMouse, hasKeyboard;

    PhysicalInput(InputManager devices, View view, InputGate gate, Listener listener) {
        this.devices = devices;
        this.view = view;
        this.gate = gate;
        this.listener = listener;
        mouse = new PhysicalMouse(gate);
        view.setOnCapturedPointerListener((v, event) -> onCaptured(event));
        devices.registerInputDeviceListener(this, new Handler(Looper.getMainLooper()));
        look();
    }

    void close() { devices.unregisterInputDeviceListener(this); }

    @Override public void onInputDeviceAdded(int id) { look(); }
    @Override public void onInputDeviceRemoved(int id) { look(); }
    @Override public void onInputDeviceChanged(int id) { look(); }

    private void look() {
        boolean hadMouse = hasMouse, hadKeyboard = hasKeyboard;
        hasMouse = hasKeyboard = false;
        for (int id : devices.getInputDeviceIds()) {
            InputDevice d = devices.getInputDevice(id);
            if (d == null || !isReal(d)) continue;
            hasMouse |= d.supportsSource(InputDevice.SOURCE_MOUSE) || d.supportsSource(InputDevice.SOURCE_TOUCHPAD);
            hasKeyboard |= d.supportsSource(InputDevice.SOURCE_KEYBOARD)
                    && d.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC;
        }
        // What was held on a device that is gone will never be let go.
        if (hadMouse && !hasMouse || hadKeyboard && !hasKeyboard) gate.releaseAll();
        listener.onDevices(hasMouse, hasKeyboard);
        capture();
    }

    private static boolean isReal(InputDevice d) { return !d.isVirtual() && d.isExternal(); }

    /** Takes the mouse from the headset, so it has no pointer of its own and never stops at an edge. */
    void capture() { if (hasMouse && view.hasWindowFocus() && !view.hasPointerCapture()) view.requestPointerCapture(); }

    void onFocus(boolean focused) {
        if (focused) capture();
        else gate.releaseAll();
    }

    /** @return whether the event came from a real keyboard and has been dealt with */
    boolean onKey(KeyEvent event) {
        InputDevice d = event.getDevice();
        if (d == null || !isReal(d)) return false;
        int code = ScanCodes.fromLinux(event.getScanCode());
        if (code != 0 && event.getAction() != KeyEvent.ACTION_MULTIPLE && event.getRepeatCount() == 0) {
            gate.key(code, event.getAction() == KeyEvent.ACTION_DOWN);
        }
        // Also when there is no code: Android turns some mouse buttons into Back, which would close the room.
        return true;
    }

    private boolean onCaptured(MotionEvent event) {
        float dx = 0, dy = 0;
        if (event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE) && event.getActionMasked() != MotionEvent.ACTION_SCROLL) {
            for (int i = 0; i < event.getHistorySize(); i++) {
                dx += event.getHistoricalX(i);
                dy += event.getHistoricalY(i);
            }
            dx += event.getX();
            dy += event.getY();
        }
        return apply(event, dx, dy);
    }

    /** In case the headset refuses to hand over the mouse, its movement can still be read. */
    boolean onMotion(MotionEvent event) {
        if (!event.isFromSource(InputDevice.SOURCE_MOUSE)) return false;
        InputDevice d = event.getDevice();
        if (d == null || !isReal(d)) return false;
        return apply(event, event.getAxisValue(MotionEvent.AXIS_RELATIVE_X),
                event.getAxisValue(MotionEvent.AXIS_RELATIVE_Y));
    }

    private boolean apply(MotionEvent event, float dx, float dy) {
        mouse.move(dx, dy);
        mouse.setButtons(event.getButtonState() & BUTTONS);
        if (event.getActionMasked() == MotionEvent.ACTION_SCROLL) {
            mouse.scroll(event.getAxisValue(MotionEvent.AXIS_HSCROLL), event.getAxisValue(MotionEvent.AXIS_VSCROLL));
        }
        return true;
    }
}
