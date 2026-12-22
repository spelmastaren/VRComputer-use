package se.vrcu.vr.stream;

import android.os.Bundle;

/** What one stream should be, in a form that can cross to another process. */
record StreamRequest(String address, int port, byte[] certificate, int width, int height, int fps, int kbps,
                     boolean sound) {
    static StreamRequest from(Bundle b) {
        return new StreamRequest(b.getString("address"), b.getInt("port"), b.getByteArray("certificate"),
                b.getInt("width"), b.getInt("height"), b.getInt("fps"), b.getInt("kbps"), b.getBoolean("sound"));
    }

    Bundle toBundle() {
        Bundle b = new Bundle();
        b.putString("address", address);
        b.putInt("port", port);
        b.putByteArray("certificate", certificate);
        b.putInt("width", width);
        b.putInt("height", height);
        b.putInt("fps", fps);
        b.putInt("kbps", kbps);
        b.putBoolean("sound", sound);
        return b;
    }
}
