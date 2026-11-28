package `in`.vahikosha.android.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Small secrets (the database passphrase, the sign-in token) sealed with an AES key that never
 * leaves the Android Keystore. Stored sealed in private preferences.
 */
class SecretBox(context: Context) {
    private val prefs = context.getSharedPreferences("vk-secrets", Context.MODE_PRIVATE)
    private val alias = "vk-secret-box-v1"

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(alias, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    fun put(name: String, value: ByteArray?) {
        if (value == null) { prefs.edit().remove(name).apply(); return }
        val c = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key()) }
        val sealed = c.iv + c.doFinal(value)
        prefs.edit().putString(name, Base64.encodeToString(sealed, Base64.NO_WRAP)).apply()
    }

    fun get(name: String): ByteArray? {
        val text = prefs.getString(name, null) ?: return null
        val sealed = Base64.decode(text, Base64.NO_WRAP)
        return runCatching {
            val c = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, sealed, 0, 12)) }
            c.doFinal(sealed, 12, sealed.size - 12)
        }.getOrNull()
    }

    /** The database passphrase: made once, kept sealed. */
    fun databasePassphrase(): ByteArray = get("db") ?: ByteArray(32).also { SecureRandom().nextBytes(it); put("db", it) }

    fun clear() = prefs.edit().clear().apply()
}
