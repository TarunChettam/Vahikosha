package `in`.vahikosha.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** What the pairing QR code on the Owner's screen contains. Must match the server. */
@Serializable
data class PairingQr(
    val v: Int,
    val code: String,
    val cert_sha256: String,
    val hosts: List<String> = emptyList(),
    val port: Int = 8471,
) {
    companion object {
        private val json = Json { ignoreUnknownKeys = true }

        /** Returns null when the text is not a Vahikosha pairing code. */
        fun parse(text: String): PairingQr? = runCatching { json.decodeFromString<PairingQr>(text.trim()) }
            .getOrNull()
            ?.takeIf { it.v == 1 && Fingerprint.normalise(it.cert_sha256) != null && it.code.isNotBlank() }
    }
}

object Fingerprint {
    /** Accepts spaces, colons and either case; returns 64 lower-case hex characters or null. */
    fun normalise(input: String): String? =
        input.filter { it.isDigit() || it.lowercaseChar() in 'a'..'f' }.lowercase().takeIf { it.length == 64 }

    /** 16 groups of 4, upper case, the way people compare it on screen. */
    fun format(hex: String): String = hex.uppercase().chunked(4).joinToString(" ")
}

/** The exact messages a device signs. They must match the server byte for byte. */
object Messages {
    const val SETUP_CODE = "SETUP"

    fun login(nonce: String) = "vahikosha-login-v1:$nonce"

    fun pair(code: String, publicKeyB64: String) = "vahikosha-pair-v1:$code:$publicKeyB64"

    /** Codes are signed as shown on screen: two groups of five, upper case. */
    fun displayCode(typed: String): String {
        val c = typed.filter { it.isLetterOrDigit() }.uppercase()
        return if (c.length == 10) "${c.substring(0, 5)}-${c.substring(5)}" else c
    }
}
