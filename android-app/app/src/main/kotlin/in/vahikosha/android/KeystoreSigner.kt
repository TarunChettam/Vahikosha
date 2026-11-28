package `in`.vahikosha.android

import android.content.pm.PackageManager
import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import `in`.vahikosha.core.DeviceSigner
import `in`.vahikosha.core.toSec1
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.util.Base64

/**
 * The phone's device key, made inside the Android Keystore (StrongBox secure chip when the phone
 * has one). The private key can sign but can never be read out, copied or backed up.
 */
class KeystoreSigner(context: Context) : DeviceSigner {
    private val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    init {
        if (!ks.containsAlias(ALIAS)) {
            val strongBox = context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
            try {
                generate(strongBox)
            } catch (_: StrongBoxUnavailableException) {
                generate(false)
            }
        }
    }

    private fun generate(strongBox: Boolean) {
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            // NONE as well: TLS client authentication (coming in from outside through the relay)
            // signs a digest the TLS library has already computed.
            .setDigests(KeyProperties.DIGEST_SHA256, KeyProperties.DIGEST_NONE)
            .setIsStrongBoxBacked(strongBox)
            .build()
        KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").run {
            initialize(spec)
            generateKeyPair()
        }
    }

    override fun publicKeyB64(): String =
        Base64.getEncoder().encodeToString((ks.getCertificate(ALIAS).publicKey as ECPublicKey).toSec1())

    override fun tlsKey(): PrivateKey = ks.getKey(ALIAS, null) as PrivateKey

    override fun sign(message: ByteArray): ByteArray =
        Signature.getInstance("SHA256withECDSA").run {
            initSign(ks.getKey(ALIAS, null) as PrivateKey)
            update(message)
            sign()
        }

    companion object {
        private const val ALIAS = "vahikosha-device-key-v1"
    }
}
