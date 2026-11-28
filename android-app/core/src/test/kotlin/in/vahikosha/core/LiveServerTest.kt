package `in`.vahikosha.core

import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/**
 * Runs the phone's code against a real, freshly started Vahikosha Server (ports 8470/8471):
 *   vk-server run --dev --data-dir <empty folder>   then   VK_TEST_SERVER=1 gradle :core:test
 * Proves the JVM/Android signatures, pinned TLS and pairing work with the Rust server.
 */
class LiveServerTest {
    private fun totp(base32: String, stepOffset: Long): String {
        val alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
        var bits = ""
        base32.uppercase().filter { it != '=' && !it.isWhitespace() }.forEach { bits += alphabet.indexOf(it).toString(2).padStart(5, '0') }
        val key = bits.chunked(8).filter { it.length == 8 }.map { it.toInt(2).toByte() }.toByteArray()
        val counter = System.currentTimeMillis() / 30000 + stepOffset
        val msg = java.nio.ByteBuffer.allocate(8).putLong(counter).array()
        val h = Mac.getInstance("HmacSHA1").apply { init(SecretKeySpec(key, "HmacSHA1")) }.doFinal(msg)
        val o = h[19].toInt() and 15
        val bin = ((h[o].toInt() and 0x7f) shl 24) or ((h[o + 1].toInt() and 0xff) shl 16) or ((h[o + 2].toInt() and 0xff) shl 8) or (h[o + 3].toInt() and 0xff)
        return (bin % 1_000_000).toString().padStart(6, '0')
    }

    @Test fun phonePairsOverPinnedTlsAndSignsIn() {
        if (System.getenv("VK_TEST_SERVER").isNullOrBlank()) {
            println("LiveServerTest skipped: set VK_TEST_SERVER=1 with a fresh server running")
            return
        }
        val office = LocalApi(Endpoint("http://127.0.0.1:8470", null))
        val health = office.health()
        assertTrue(!health.setup_complete, "start the server with an empty data folder")
        val ownerKey = SoftwareSigner()
        val pk = ownerKey.publicKeyB64()
        val setup = office.call("POST", "/setup", buildJsonObject {
            put("organisation_name", "Demo")
            putJsonObject("workspace") { put("name", "Demo Traders") }
            putJsonObject("owner") { put("login_id", "owner"); put("display_name", "Asha"); put("password", "owner password 1") }
            putJsonObject("device") { put("name", "Office PC"); put("platform", "windows"); put("public_key", pk) }
            put("signature", ownerKey.signB64(Messages.pair(Messages.SETUP_CODE, pk)))
        }).jsonObject
        val ws = setup["workspace_id"]!!.jsonPrimitive.content
        val ownerDevice = setup["device_id"]!!.jsonPrimitive.content
        office.login(ownerKey, ownerDevice, "owner", "owner password 1", null)
        val secret = office.call("POST", "/auth/app-code/setup").jsonObject["secret_base32"]!!.jsonPrimitive.content
        office.call("POST", "/auth/app-code/confirm", buildJsonObject { put("app_code", totp(secret, 0)) })
        val users = office.call("GET", "/w/$ws/members").jsonObject["members"]!!.jsonArray
        val owner = users[0].jsonObject["user_id"]!!.jsonPrimitive.content
        val pc = office.call("POST", "/w/$ws/devices/pairing-codes", buildJsonObject { put("user_id", owner) }).jsonObject
        val qr = PairingQr.parse(pc["qr_payload"].toString())!!

        // Wrong certificate pin: refused before anything is sent.
        val fake = LocalApi(Endpoint.lan("127.0.0.1", 8471, "cd".repeat(32)))
        assertFailsWith<VkError.CertificateMismatch> { fake.health() }

        val phoneKey = SoftwareSigner()
        val phone = LocalApi(Endpoint.lan("127.0.0.1", qr.port, qr.cert_sha256))
        assertTrue(phone.health().setup_complete)
        val p = phone.pair(phoneKey, qr.code.lowercase(), "Asha's phone", "Android 15")
        assertEquals("pending", p.status)
        val pending = assertFailsWith<VkError.Api> { phone.login(phoneKey, p.device_id, "owner", "owner password 1", totp(secret, 1)) }
        assertEquals("device_pending", pending.code)

        val atts = office.call("GET", "/w/$ws/devices").jsonObject["attachments"]!!.jsonArray
        val att = atts.first { it.jsonObject["attachment_id"]!!.jsonPrimitive.content == p.attachment_id }.jsonObject
        office.call("POST", "/w/$ws/devices/attachments/${p.attachment_id}/approve", buildJsonObject { put("version", att["version"]!!.jsonPrimitive.content.toInt()) })

        val ok = phone.login(phoneKey, p.device_id, "owner", "owner password 1", totp(secret, 1))
        assertTrue(!ok.app_code_setup_required)
        val me = phone.call("GET", "/me").jsonObject
        assertEquals(p.device_id, me["device_id"]!!.jsonPrimitive.content)
        phone.logout()
        val after = assertFailsWith<VkError.Api> { phone.call("GET", "/me") }
        assertEquals(401, after.status)
    }
}
