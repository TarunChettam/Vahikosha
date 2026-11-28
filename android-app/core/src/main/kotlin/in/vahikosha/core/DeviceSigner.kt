package `in`.vahikosha.core

import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.util.Base64

/**
 * The device's own P-256 key. On a phone this is backed by the Android Keystore (the private key
 * never leaves secure hardware); [SoftwareSigner] exists for tests and tools.
 */
interface DeviceSigner {
    /** Uncompressed SEC1 public key (65 bytes), Base64, as the server expects. */
    fun publicKeyB64(): String

    /** ECDSA P-256 with SHA-256, DER encoded. */
    fun sign(message: ByteArray): ByteArray

    /**
     * The same private key, for proving the device in a TLS handshake when coming in from
     * outside the office (with the device certificate the office issued). Null if unsupported.
     */
    fun tlsKey(): java.security.PrivateKey? = null

    fun signB64(message: String): String = Base64.getEncoder().encodeToString(sign(message.toByteArray(Charsets.UTF_8)))

    /** Short number people read aloud when the Owner approves the device, e.g. "E96D-3D30". */
    fun shortId(): String {
        val raw = Base64.getDecoder().decode(publicKeyB64())
        val h = MessageDigest.getInstance("SHA-256").digest(raw).take(4).joinToString("") { "%02X".format(it) }
        return "${h.substring(0, 4)}-${h.substring(4)}"
    }
}

/** Uncompressed SEC1 encoding of an EC public key: 0x04 || X(32) || Y(32). */
fun ECPublicKey.toSec1(): ByteArray {
    fun fixed(b: java.math.BigInteger): ByteArray {
        val raw = b.toByteArray().dropWhile { it == 0.toByte() }.toByteArray()
        require(raw.size <= 32) { "not a P-256 coordinate" }
        return ByteArray(32 - raw.size) + raw
    }
    return byteArrayOf(4) + fixed(w.affineX) + fixed(w.affineY)
}

class SoftwareSigner(private val pair: KeyPair = generate()) : DeviceSigner {
    override fun tlsKey(): java.security.PrivateKey = pair.private

    override fun publicKeyB64(): String = Base64.getEncoder().encodeToString((pair.public as ECPublicKey).toSec1())

    override fun sign(message: ByteArray): ByteArray =
        Signature.getInstance("SHA256withECDSA").run {
            initSign(pair.private)
            update(message)
            sign()
        }

    companion object {
        fun generate(): KeyPair = KeyPairGenerator.getInstance("EC").run {
            initialize(ECGenParameterSpec("secp256r1"))
            generateKeyPair()
        }
    }
}
