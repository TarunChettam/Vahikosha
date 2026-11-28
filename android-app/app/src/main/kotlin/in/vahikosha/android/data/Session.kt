package `in`.vahikosha.android.data

import android.content.Context
import `in`.vahikosha.core.DeviceCertificate
import `in`.vahikosha.core.DeviceSigner
import `in`.vahikosha.core.LocalApi
import `in`.vahikosha.core.Reach
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.put
import `in`.vahikosha.android.LinkStore

/**
 * The signed-in session, kept sealed so background sync can run after the app is closed.
 * The server decides how long a session lasts; when it ends, sync asks the person to sign in.
 */
class Session(context: Context) {
    private val box = SecretBox(context)
    private val links = LinkStore(context)

    fun save(token: String, workspaceId: String, expiresAt: Long) {
        box.put("token", token.toByteArray())
        box.put("workspace", workspaceId.toByteArray())
        box.put("expires", expiresAt.toString().toByteArray())
    }

    fun clear() {
        box.put("token", null); box.put("workspace", null); box.put("expires", null)
    }

    /** The device certificate for coming in from outside (kept until the device is unpaired). */
    fun saveCertificate(c: DeviceCertificate) {
        box.put("device_cert", buildJsonObject {
            put("certificate_pem", c.certificatePem); put("ca_pem", c.caPem)
            put("expires_at", c.expiresAt); put("renew_after", c.renewAfter); put("outside_url", c.outsideUrl)
        }.toString().toByteArray())
    }

    fun certificate(): DeviceCertificate? = runCatching {
        val o = Json.parseToJsonElement(box.get("device_cert")!!.decodeToString()).jsonObject
        DeviceCertificate(
            o["certificate_pem"]!!.jsonPrimitive.content, o["ca_pem"]!!.jsonPrimitive.content,
            o["expires_at"]!!.jsonPrimitive.content.toLong(), o["renew_after"]!!.jsonPrimitive.content.toLong(),
            o["outside_url"]?.jsonPrimitive?.contentOrNull,
        )
    }.getOrNull()

    fun forgetCertificate() = box.put("device_cert", null)

    /** Office Wi-Fi first, the relay when away (if the office gave this phone a certificate). */
    fun reach(signer: DeviceSigner): Reach? {
        val lan = api() ?: return null
        val outside = runCatching { Reach.outsideApi(lan, signer, certificate(), System.currentTimeMillis()) }.getOrNull()
        return Reach(lan, outside)
    }

    val workspaceId: String? get() = box.get("workspace")?.decodeToString()

    /** An API client signed in with the saved session, or null when sign-in is needed. */
    fun api(): LocalApi? {
        val link = links.load() ?: return null
        val token = box.get("token")?.decodeToString() ?: return null
        val expires = box.get("expires")?.decodeToString()?.toLongOrNull() ?: 0
        if (expires in 1 until System.currentTimeMillis()) return null
        return LocalApi(link.endpoint).also { it.token = token }
    }
}
