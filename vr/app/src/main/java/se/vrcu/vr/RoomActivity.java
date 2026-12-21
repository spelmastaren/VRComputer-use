package se.vrcu.vr;

import android.app.Activity;
import android.content.Intent;
import android.hardware.input.InputManager;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;

/** The immersive room. Android only gives it a window for real mice and keyboards to send their events to. */
public final class RoomActivity extends Activity {
    static final String ERROR = "error";

    private PhysicalInput physical;
    private Room room;

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        Settings settings = new Settings(this);
        if (!settings.paired()) {
            finish();
            return;
        }
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        View view = new View(this);
        view.setFocusable(true);
        view.setFocusableInTouchMode(true);
        setContentView(view);
        view.requestFocus();

        startService(new Intent(this, LinkService.class));
        room = new Room(this, settings, NativeRoom::requestExit);
        physical = new PhysicalInput(getSystemService(InputManager.class), view, room.gate(), room::setPhysical);
        new Thread(() -> {
            String error = NativeRoom.run(this, room);
            room.close();
            stopService(new Intent(this, LinkService.class));
            runOnUiThread(() -> leave(error));
        }, "room").start();
    }

    /** The user may have paired again in the settings meanwhile. */
    @Override protected void onResume() {
        super.onResume();
        if (room != null) room.retry();
    }

    private void leave(String error) {
        if (isFinishing()) return;
        startActivity(new Intent(this, SetupActivity.class).putExtra(ERROR, error)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        finish();
    }

    @Override protected void onDestroy() {
        if (physical != null) physical.close();
        NativeRoom.requestExit();
        super.onDestroy();
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (physical != null) physical.onFocus(focused);
    }

    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        return physical != null && physical.onKey(event) || super.dispatchKeyEvent(event);
    }

    @Override public boolean dispatchGenericMotionEvent(MotionEvent event) {
        return physical != null && physical.onMotion(event) || super.dispatchGenericMotionEvent(event);
    }

    @Override public boolean dispatchTouchEvent(MotionEvent event) {
        return physical != null && physical.onMotion(event) || super.dispatchTouchEvent(event);
    }
}
