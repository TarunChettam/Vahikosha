package `in`.vahikosha.core

import java.io.IOException
import javax.net.ssl.SSLException
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

sealed class VkError(message: String) : Exception(message) {
    class CertificateMismatch : VkError("The office server's security check number does not match. Do not sign in; ask your Owner.")
    class Network(cause: String) : VkError("Cannot reach the office server ($cause)")
    class Api(val status: Int, val code: String, message: String, val body: JsonObject? = null) : VkError(message)
}

@Serializable
data class Health(
    val status: String,
    val version: String,
    val schema_version: Int,
    val setup_complete: Boolean,
    val server_id: String? = null,
    val cert_fingerprint: String? = null,
)

@Serializable
data class PairOutcome(val device_id: String, val attachment_id: String, val status: String, val workspace_name: String)

@Serializable
data class LoginOutcome(
    val token: String,
    val expires_at: Long,
    val user_id: String,
    val app_code_setup_required: Boolean,
    val must_change_password: Boolean,
)

/** This device's certificate for coming in from outside, and the outside address (if switched on). */
data class DeviceCertificate(
    val certificatePem: String,
    val caPem: String,
    val expiresAt: Long,
    val renewAfter: Long,
    val outsideUrl: String?,
)

/** Blocking client for the Local API. Call it from a background thread or coroutine. */
class LocalApi(val endpoint: Endpoint) {
    private val json = Json { ignoreUnknownKeys = true }
    private val jsonType = "application/json".toMediaType()
    private val octetType = "application/octet-stream".toMediaType()
    private val pair = pinnedClient(endpoint)
    private val http = pair.first
    private val pin = pair.second

    @Volatile var token: String? = null

    fun call(method: String, path: String, body: JsonElement? = null): JsonElement =
        send(method, path, body?.let { it.toString().toRequestBody(jsonType) } ?: if (method == "GET") null else "{}".toRequestBody(jsonType))

    /** Send raw bytes (a file piece) and read the JSON answer. */
    fun callBytes(method: String, path: String, bytes: ByteArray): JsonElement =
        send(method, path, bytes.toRequestBody(octetType))

    private fun send(method: String, path: String, requestBody: okhttp3.RequestBody?): JsonElement {
        require(path.startsWith("/") && !path.contains("..")) { "bad API path" }
        val req = Request.Builder()
            .url(endpoint.baseUrl.trimEnd('/') + "/api/v1" + path)
            .method(method, requestBody)
            .header("User-Agent", "Vahikosha-Android/0.1.0")
            .apply { token?.let { header("Authorization", "Bearer $it") } }
            .build()
        val resp = try {
            http.newCall(req).execute()
        } catch (e: SSLException) {
            if (pin?.mismatchSeen?.getAndSet(false) == true) throw VkError.CertificateMismatch()
            throw VkError.Network(e.message ?: "TLS error")
        } catch (e: IOException) {
            if (pin?.mismatchSeen?.getAndSet(false) == true) throw VkError.CertificateMismatch()
            throw VkError.Network(e.message ?: "network error")
        }
        resp.use {
            val text = it.body.string()
            val v = if (text.isBlank()) JsonNull else json.parseToJsonElement(text)
            if (!it.isSuccessful) {
                val o = v as? JsonObject
                throw VkError.Api(
                    it.code,
                    o?.get("error")?.jsonPrimitive?.contentOrNull ?: "error",
                    o?.get("message")?.jsonPrimitive?.contentOrNull ?: "The server refused the request.",
                    o,
                )
            }
            return v
        }
    }

    fun health(): Health = json.decodeFromJsonElement(call("GET", "/health"))

    fun pair(signer: DeviceSigner, typedCode: String, deviceName: String, osVersion: String): PairOutcome {
        val code = Messages.displayCode(typedCode)
        val pk = signer.publicKeyB64()
        val body = buildJsonObject {
            put("code", code)
            putJsonObject("device") {
                put("name", deviceName)
                put("platform", "android")
                put("os_version", osVersion)
                put("app_version", "0.1.0")
                put("public_key", pk)
            }
            put("signature", signer.signB64(Messages.pair(code, pk)))
        }
        return json.decodeFromJsonElement(call("POST", "/pair", body))
    }

    fun login(signer: DeviceSigner, deviceId: String, loginId: String, password: String, appCode: String?): LoginOutcome {
        val nonce = call("GET", "/auth/challenge").jsonObject["nonce"]!!.jsonPrimitive.content
        val body = buildJsonObject {
            put("login_id", loginId.trim())
            put("password", password)
            put("device_id", deviceId)
            put("nonce", nonce)
            put("signature", signer.signB64(Messages.login(nonce)))
            appCode?.filter { it.isDigit() }?.takeIf { it.isNotEmpty() }?.let { put("app_code", it) }
        }
        val out: LoginOutcome = json.decodeFromJsonElement(call("POST", "/auth/login", body))
        token = out.token
        return out
    }

    /** Get (or renew) this device's certificate. Must be signed in; normally done on the office Wi-Fi. */
    fun deviceCertificate(): DeviceCertificate {
        val o = call("POST", "/devices/me/certificate").jsonObject
        return DeviceCertificate(
            certificatePem = o["certificate_pem"]!!.jsonPrimitive.content,
            caPem = o["ca_pem"]!!.jsonPrimitive.content,
            expiresAt = o["expires_at"]!!.jsonPrimitive.content.toLong(),
            renewAfter = o["renew_after"]!!.jsonPrimitive.content.toLong(),
            outsideUrl = (o["outside"] as? JsonObject)?.get("url")?.jsonPrimitive?.contentOrNull,
        )
    }

    /** The same signed-in session, over another route to the same office. */
    fun via(other: Endpoint): LocalApi {
        require(other.certSha256 == endpoint.certSha256) { "a different office" }
        return LocalApi(other).also { it.token = token }
    }

    fun logout() {
        try {
            call("POST", "/auth/logout")
        } finally {
            token = null
        }
    }
}
