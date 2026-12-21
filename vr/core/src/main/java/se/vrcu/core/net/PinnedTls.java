package se.vrcu.core.net;

import java.io.IOException;
import java.net.InetAddress;
import java.net.Socket;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.concurrent.TimeUnit;
import javax.net.SocketFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;
import okhttp3.OkHttpClient;

/** TLS against the host's self signed certificate, recognised by its fingerprint. */
final class PinnedTls implements X509TrustManager {
    private final String expected;

    /** @param expected lowercase hex SHA-256 */
    PinnedTls(String expected) { this.expected = expected; }

    OkHttpClient client() {
        try {
            SSLContext tls = SSLContext.getInstance("TLS");
            tls.init(null, new TrustManager[] {this}, null);
            return new OkHttpClient.Builder()
                    .sslSocketFactory(tls.getSocketFactory(), this)
                    // The certificate itself is checked, so the name in it says nothing more.
                    .hostnameVerifier((name, session) -> true)
                    .socketFactory(new NoDelaySockets())
                    .connectTimeout(4, TimeUnit.SECONDS)
                    // Until the host has said hello. The connection library accepts at once, also for a host that is gone.
                    .readTimeout(4, TimeUnit.SECONDS)
                    .pingInterval(5, TimeUnit.SECONDS)
                    .retryOnConnectionFailure(false)
                    .build();
        } catch (GeneralSecurityException e) {
            throw new IllegalStateException(e);
        }
    }

    @Override public void checkServerTrusted(X509Certificate[] chain, String type) throws CertificateException {
        if (!expected.equals(fingerprint(chain[0]))) {
            throw new CertificateException("the host's certificate is not the one it was paired with");
        }
    }

    @Override public void checkClientTrusted(X509Certificate[] chain, String type) throws CertificateException {
        throw new CertificateException("not a server");
    }

    @Override public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }

    static String fingerprint(X509Certificate certificate) throws CertificateException {
        try {
            byte[] hash = MessageDigest.getInstance("SHA-256").digest(certificate.getEncoded());
            StringBuilder hex = new StringBuilder();
            for (byte b : hash) hex.append(String.format("%02x", b));
            return hex.toString();
        } catch (GeneralSecurityException e) {
            throw new CertificateException(e);
        }
    }

    /** Without this, small mouse messages wait for each other to fill a packet. */
    private static final class NoDelaySockets extends SocketFactory {
        @Override public Socket createSocket() throws IOException {
            Socket s = new Socket();
            s.setTcpNoDelay(true);
            return s;
        }

        @Override public Socket createSocket(String host, int port) { throw new UnsupportedOperationException(); }
        @Override public Socket createSocket(String host, int port, InetAddress local, int localPort) { throw new UnsupportedOperationException(); }
        @Override public Socket createSocket(InetAddress host, int port) { throw new UnsupportedOperationException(); }
        @Override public Socket createSocket(InetAddress host, int port, InetAddress local, int localPort) { throw new UnsupportedOperationException(); }
    }
}
