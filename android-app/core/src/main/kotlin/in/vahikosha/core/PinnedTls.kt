package `in`.vahikosha.core

import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager
import okhttp3.OkHttpClient

/**
 * Trusts exactly one certificate: the office server's, by SHA-256 of its DER encoding.
 * The phone learns the fingerprint from the pairing QR code, so a look-alike server on the
 * same Wi-Fi is refused. The TLS handshake still proves the server holds the matching key.
 */
class PinnedTrustManager(pinHex: String) : X509TrustManager {
    private val pin: ByteArray = Fingerprint.normalise(pinHex)?.chunked(2)?.map { it.toInt(16).toByte() }?.toByteArray()
        ?: throw IllegalArgumentException("security check number must be 64 hex characters")

    /** Set when a server showed a different certificate, so the app can say so plainly. */
    val mismatchSeen = AtomicBoolean(false)

    override fun checkServerTrusted(chain: Array<out X509Certificate>, authType: String) {
        val leaf = chain.firstOrNull() ?: throw CertificateException("no certificate")
        val got = MessageDigest.getInstance("SHA-256").digest(leaf.encoded)
        if (!MessageDigest.isEqual(got, pin)) {
            mismatchSeen.set(true)
            throw CertificateException("server certificate does not match the paired security check number")
        }
        leaf.checkValidity()
    }

    override fun checkClientTrusted(chain: Array<out X509Certificate>, authType: String) =
        throw CertificateException("client certificates are not used")

    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
}

/** Where the office server is. `certSha256` is required for anything except this device itself. */
data class Endpoint(val baseUrl: String, val certSha256: String?) {
    companion object {
        fun lan(host: String, port: Int, certSha256: String): Endpoint {
            val h = if (host.contains(':') && !host.startsWith("[")) "[$host]" else host
            return Endpoint("https://$h:$port", certSha256)
        }
    }
}

internal fun pinnedClient(endpoint: Endpoint): Pair<OkHttpClient, PinnedTrustManager?> {
    val builder = OkHttpClient.Builder()
        .connectTimeout(5, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .followRedirects(false)
        .followSslRedirects(false)
    if (endpoint.baseUrl.startsWith("http://")) {
        val host = endpoint.baseUrl.removePrefix("http://").substringBefore('/').substringBeforeLast(':')
        require(host == "127.0.0.1" || host == "localhost" || host == "[::1]") {
            "plain HTTP is only allowed to this device itself"
        }
        return builder.build() to null
    }
    val tm = PinnedTrustManager(endpoint.certSha256 ?: throw IllegalArgumentException("a security check number is needed"))
    val ctx = SSLContext.getInstance("TLS").apply { init(null, arrayOf(tm), SecureRandom()) }
    // The certificate is pinned, so the host name in it does not matter (phones often use the IP).
    return builder.sslSocketFactory(ctx.socketFactory, tm).hostnameVerifier { _, _ -> true }.build() to tm
}
