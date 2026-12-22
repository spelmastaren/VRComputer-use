package se.vrcu.vr.stream;

import android.content.Context;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLSurface;
import android.opengl.GLES20;
import android.view.Surface;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.crypto.AndroidCryptoProvider;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import java.io.ByteArrayInputStream;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.concurrent.atomic.AtomicBoolean;

/** One Moonlight connection to the Sunshine instance that captures one monitor. */
final class MonitorConnection implements NvConnectionListener {
    interface Listener {
        void onShowing();
        /** Called once, after which this connection is of no more use. */
        void onLost(String why);
    }

    /** Small enough to pass through the encrypted connection whole. A split packet is lost if either half is. */
    private static final int PACKET_SIZE = 1024;

    private final Context context;
    private final StreamRequest request;
    private final Surface surface;
    private final Listener listener;
    private final AtomicBoolean lost = new AtomicBoolean();
    private NvConnection connection;
    /** Set while Moonlight holds its connection lock for us. Stopping at any other time breaks the next start. */
    private boolean running;
    private volatile String reason = "";

    MonitorConnection(Context context, StreamRequest request, Surface surface, Listener listener) {
        this.context = context;
        this.request = request;
        this.surface = surface;
        this.listener = listener;
    }

    void start() {
        MediaCodecHelper.initialize(context, gpuName());
        PreferenceConfiguration wishes = new PreferenceConfiguration();
        wishes.width = request.width();
        wishes.height = request.height();
        wishes.fps = request.fps();
        wishes.bitrate = request.kbps();
        MediaCodecDecoderRenderer decoder = new MediaCodecDecoderRenderer(context, wishes, e -> { },
                0, false, false, "", text -> { });
        decoder.setRenderTarget(surface);

        int formats = MoonBridge.VIDEO_FORMAT_H264;
        if (decoder.isHevcSupported()) formats |= MoonBridge.VIDEO_FORMAT_H265;
        StreamConfiguration configuration = new StreamConfiguration.Builder()
                .setApp(new NvApp("Desktop"))
                .setResolution(request.width(), request.height())
                .setLaunchRefreshRate(request.fps())
                .setRefreshRate(request.fps())
                .setClientRefreshRateX100(request.fps() * 100)
                .setBitrate(request.kbps())
                // Never let the host change the game's or the monitor's settings to suit the stream.
                .setEnableSops(false)
                .enableLocalAudioPlayback(!request.sound())
                .setMaxPacketSize(PACKET_SIZE)
                // The host is always on this address of the headset itself, whatever the real way there is.
                .setRemoteConfiguration(StreamConfiguration.STREAM_CFG_LOCAL)
                .setSupportedVideoFormats(formats)
                .setAudioConfiguration(MoonBridge.AUDIO_CONFIGURATION_STEREO)
                .setColorSpace(decoder.getPreferredColorSpace())
                .setColorRange(decoder.getPreferredColorRange())
                .build();
        X509Certificate certificate;
        try {
            certificate = (X509Certificate) CertificateFactory.getInstance("X.509")
                    .generateCertificate(new ByteArrayInputStream(request.certificate()));
        } catch (CertificateException e) {
            lose("Certifikatet går inte att läsa.");
            return;
        }
        connection = new NvConnection(context, new ComputerDetails.AddressTuple(request.address(), request.port()),
                0, "", configuration, new AndroidCryptoProvider(context), certificate);
        connection.start(request.sound() ? new AndroidAudioRenderer(context, false) : new Silence(), decoder, this);
    }

    void stop() {
        lost.set(true);
        release();
    }

    private void release() {
        synchronized (this) {
            if (!running) return;
            running = false;
        }
        connection.stop();
    }

    private void lose(String why) { if (lost.compareAndSet(false, true)) listener.onLost(why); }

    @Override public void connectionStarted() {
        synchronized (this) { running = true; }
        if (lost.get()) {
            // Stopped while it was still starting. The lock has to be given back, but not from this thread,
            // which is inside the call that holds it.
            new Thread(this::release, "late-stop").start();
            return;
        }
        listener.onShowing();
    }

    @Override public void connectionTerminated(int errorCode) {
        lose(errorCode == MoonBridge.ML_ERROR_GRACEFUL_TERMINATION
                ? "Datorn avslutade strömmen." : "Strömmen bröts (" + errorCode + ").");
    }

    @Override public void stageFailed(String stage, int portFlags, int errorCode) {
        lose(reason.isEmpty() ? "Kunde inte ansluta (" + stage + ", " + errorCode + ")." : reason);
    }

    @Override public void displayMessage(String message) { reason = String.valueOf(message); }

    @Override public void stageStarting(String stage) {}
    @Override public void stageComplete(String stage) {}
    @Override public void connectionStatusUpdate(int status) {}
    @Override public void displayTransientMessage(String message) {}
    @Override public void rumble(short controller, short low, short high) {}
    @Override public void rumbleTriggers(short controller, short left, short right) {}
    @Override public void setHdrMode(boolean enabled, byte[] metadata) {}
    @Override public void setMotionEventState(short controller, byte type, short rate) {}
    @Override public void setControllerLED(short controller, byte r, byte g, byte b) {}

    /** Sound comes from the primary monitor's stream only. */
    private static final class Silence implements AudioRenderer {
        @Override public int setup(MoonBridge.AudioConfiguration c, int rate, int samples) { return 0; }
        @Override public void start() {}
        @Override public void stop() {}
        @Override public void playDecodedAudio(short[] data) {}
        @Override public void cleanup() {}
    }

    /** Moonlight picks decoder workarounds by the graphics chip's name, which only OpenGL can tell. */
    private static String gpuName() {
        EGLDisplay display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        int[] version = new int[2], count = new int[1];
        EGLConfig[] configs = new EGLConfig[1];
        EGL14.eglInitialize(display, version, 0, version, 1);
        EGL14.eglChooseConfig(display, new int[] {EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
                EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT, EGL14.EGL_NONE}, 0, configs, 0, 1, count, 0);
        if (count[0] == 0) return "";
        EGLContext gl = EGL14.eglCreateContext(display, configs[0], EGL14.EGL_NO_CONTEXT,
                new int[] {EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE}, 0);
        EGLSurface pixel = EGL14.eglCreatePbufferSurface(display, configs[0],
                new int[] {EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE}, 0);
        EGL14.eglMakeCurrent(display, pixel, pixel, gl);
        String name = GLES20.glGetString(GLES20.GL_RENDERER);
        EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
        EGL14.eglDestroySurface(display, pixel);
        EGL14.eglDestroyContext(display, gl);
        return name == null ? "" : name;
    }
}
