package `in`.vahikosha.core

import java.security.MessageDigest
import java.security.SecureRandom
import java.net.InetAddress
import java.net.Socket
import java.security.Principal
import java.security.PrivateKey
import java.security.cert.CertificateException
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.KeyManager
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.X509ExtendedKeyManager
import javax.net.ssl.X509TrustManager
import okhttp3.Dns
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

/** The device's key and the certificate the office issued for it (for coming in from outside). */
class ClientIdentity(val key: PrivateKey, val chain: List<X509Certificate>) {
    companion object {
        fun fromPem(key: PrivateKey, certificatePem: String): ClientIdentity {
            val cf = CertificateFactory.getInstance("X.509")
            val certs = cf.generateCertificates(certificatePem.byteInputStream()).map { it as X509Certificate }
            require(certs.isNotEmpty()) { "no certificate in the office's answer" }
            return ClientIdentity(key, certs)
        }
    }
}

/**
 * Where the office server is. `certSha256` is required for anything except this device itself.
 * `identity` is shown in the TLS handshake (required through the relay). `connectTo` makes the
 * connection go to that address whatever the host name says (tests only).
 */
data class Endpoint(
    val baseUrl: String,
    val certSha256: String?,
    val identity: ClientIdentity? = null,
    val connectTo: String? = null,
) {
    val viaRelay: Boolean get() = identity != null

    companion object {
        fun lan(host: String, port: Int, certSha256: String): Endpoint {
            val h = if (host.contains(':') && !host.startsWith("[")) "[$host]" else host
            return Endpoint("https://$h:$port", certSha256)
        }

        /** From outside the office: the relay address the office gave, with the device certificate. */
        fun relay(url: String, certSha256: String, identity: ClientIdentity): Endpoint {
            require(url.startsWith("https://")) { "the outside address must be https" }
            return Endpoint(url.trimEnd('/'), certSha256, identity)
        }
    }
}

/** Offers the device certificate when the office asks for one. */
private class DeviceKeyManager(private val id: ClientIdentity) : X509ExtendedKeyManager() {
    override fun getClientAliases(keyType: String?, issuers: Array<out Principal>?) = arrayOf(ALIAS)
    override fun chooseClientAlias(keyType: Array<out String>?, issuers: Array<out Principal>?, socket: Socket?) = ALIAS
    override fun chooseEngineClientAlias(keyType: Array<out String>?, issuers: Array<out Principal>?, engine: SSLEngine?) = ALIAS
    override fun getCertificateChain(alias: String?) = id.chain.toTypedArray()
    override fun getPrivateKey(alias: String?) = id.key
    override fun getServerAliases(keyType: String?, issuers: Array<out Principal>?) = null
    override fun chooseServerAlias(keyType: String?, issuers: Array<out Principal>?, socket: Socket?) = null

    companion object { const val ALIAS = "vahikosha-device" }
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
    val km = endpoint.identity?.let { arrayOf<KeyManager>(DeviceKeyManager(it)) }
    val ctx = SSLContext.getInstance("TLS").apply { init(km, arrayOf(tm), SecureRandom()) }
    // The office Wi-Fi is never reached through a proxy; the relay may be (some networks need one).
    if (!endpoint.viaRelay || endpoint.connectTo != null) builder.proxy(java.net.Proxy.NO_PROXY)
    endpoint.connectTo?.let { ip ->
        val addr = InetAddress.getByName(ip)
        builder.dns(object : Dns { override fun lookup(hostname: String) = listOf(addr) })
    }
    // The certificate is pinned, so the host name in it does not matter (phones often use the IP).
    return builder.sslSocketFactory(ctx.socketFactory, tm).hostnameVerifier { _, _ -> true }.build() to tm
}
