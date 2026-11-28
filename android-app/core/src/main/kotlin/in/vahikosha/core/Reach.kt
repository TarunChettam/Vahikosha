package `in`.vahikosha.core

/**
 * Chooses how to reach the office: the office Wi-Fi when the phone is there, otherwise the
 * relay (only if the office switched outside access on and gave this phone its certificate).
 * Both routes end at the same office certificate, which the phone pins.
 */
class Reach(private val lan: LocalApi, private val outside: LocalApi?) {
    /** Which route answered last: "office" or "outside". */
    @Volatile var route: String = "office"
        private set

    fun pick(): LocalApi {
        try {
            lan.health()
            route = "office"
            return lan
        } catch (e: VkError.Network) {
            val o = outside ?: throw e
            o.health()
            route = "outside"
            return o
        }
    }

    companion object {
        /** Build the outside route from what the office gave this phone, if anything. */
        fun outsideApi(lan: LocalApi, signer: DeviceSigner, cert: DeviceCertificate?, now: Long): LocalApi? {
            if (cert?.outsideUrl == null || cert.expiresAt <= now) return null
            val key = signer.tlsKey() ?: return null
            val pin = lan.endpoint.certSha256 ?: return null
            val id = ClientIdentity.fromPem(key, cert.certificatePem)
            return lan.via(Endpoint.relay(cert.outsideUrl, pin, id))
        }
    }
}
