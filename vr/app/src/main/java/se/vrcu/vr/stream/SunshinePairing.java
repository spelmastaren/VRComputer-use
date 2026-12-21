package se.vrcu.vr.stream;

import android.content.Context;
import android.os.Build;
import com.limelight.binding.crypto.AndroidCryptoProvider;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.PairingManager.PairState;
import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.cert.X509Certificate;
import org.xmlpull.v1.XmlPullParserException;
import se.vrcu.core.net.ControlClient;
import se.vrcu.core.net.HostRoute;
import se.vrcu.vr.Settings;

/**
 * Pairs with one of the host's Sunshine instances without involving the user. The headset makes up the
 * PIN and sends it over the control channel, which is already trusted, and the host enters it.
 */
final class SunshinePairing {
    private SunshinePairing() {}

    /** Blocks. @return the instance's certificate */
    static X509Certificate ensure(Context context, Settings settings, HostRoute route, int port, ControlClient control)
            throws IOException {
        HostRoute.Endpoint host = route.resolve(port);
        ComputerDetails.AddressTuple address = new ComputerDetails.AddressTuple(host.address(), host.port());
        AndroidCryptoProvider identity = new AndroidCryptoProvider(context);
        try {
            X509Certificate known = settings.sunshineCertificate(port);
            if (known != null && new NvHTTP(address, 0, "", known, identity).getPairState() == PairState.PAIRED) {
                return known;
            }
            NvHTTP http = new NvHTTP(address, 0, "", null, identity);
            String info = http.getServerInfo(true);
            String pin = PairingManager.generatePinString();
            control.sunshinePair(port, pin, Build.MODEL);
            PairState result = http.getPairingManager().pair(info, pin);
            if (result != PairState.PAIRED) throw new IOException("Sunshine godkände inte headsetet (" + result + ").");
            X509Certificate certificate = http.getPairingManager().getPairedCert();
            settings.setSunshineCertificate(port, certificate);
            return certificate;
        } catch (XmlPullParserException | GeneralSecurityException e) {
            throw new IOException("Sunshine svarade på ett oväntat sätt.", e);
        }
    }
}
