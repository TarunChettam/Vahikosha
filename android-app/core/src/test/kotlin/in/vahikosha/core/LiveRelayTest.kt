package `in`.vahikosha.core

import java.io.File
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/**
 * The phone's code coming in from outside, through a real relay, to a real, fresh server:
 *   vahikosha-relay make-certs --host relay.test --out <dir>
 *   vahikosha-relay run --cert <dir>/relay.crt.pem --key <dir>/relay.key.pem --domain r.test --phones 127.0.0.1:9443 --offices 127.0.0.1:9444
 *   vk-server run --dev --data-dir <empty folder>
 *   VK_TEST_RELAY=<dir> gradle :core:test
 */
class LiveRelayTest {
    private fun totp(base32: String): String {
        val alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
        var bits = ""
        base32.uppercase().filter { it != '=' }.forEach { bits += alphabet.indexOf(it).toString(2).padStart(5, '0') }
        val key = bits.chunked(8).filter { it.length == 8 }.map { it.toInt(2).toByte() }.toByteArray()
        val msg = java.nio.ByteBuffer.allocate(8).putLong(System.currentTimeMillis() / 30000).array()
        val h = Mac.getInstance("HmacSHA1").apply { init(SecretKeySpec(key, "HmacSHA1")) }.doFinal(msg)
        val o = h[19].toInt() and 15
        val bin = ((h[o].toInt() and 0x7f) shl 24) or ((h[o + 1].toInt() and 0xff) shl 16) or ((h[o + 2].toInt() and 0xff) shl 8) or (h[o + 3].toInt() and 0xff)
        return (bin % 1_000_000).toString().padStart(6, '0')
    }

    @Test fun aPhoneOutsideTheOfficeSyncsThroughTheRelay() {
        val dir = System.getenv("VK_TEST_RELAY")
        if (dir.isNullOrBlank()) {
            println("LiveRelayTest skipped: set VK_TEST_RELAY=<relay cert folder> with a relay and a fresh server running")
            return
        }
        val office = LocalApi(Endpoint("http://127.0.0.1:8470", null))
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
        office.login(ownerKey, setup["device_id"]!!.jsonPrimitive.content, "owner", "owner password 1", null)
        val secret = office.call("POST", "/auth/app-code/setup").jsonObject["secret_base32"]!!.jsonPrimitive.content
        office.call("POST", "/auth/app-code/confirm", buildJsonObject { put("app_code", totp(secret)) })
        office.call("PUT", "/w/$ws/relay", buildJsonObject {
            put("enabled", true); put("office_address", "127.0.0.1:9444"); put("server_name", "relay.test")
            put("phone_host", "r.test"); put("phone_port", 9443); put("ca_pem", File(dir, "ca.crt.pem").readText())
        })

        // Ravi pairs on the office Wi-Fi and receives his device certificate there.
        val m = office.call("POST", "/w/$ws/members", buildJsonObject {
            put("login_id", "ravi"); put("display_name", "Ravi Sales"); put("temporary_password", "temporary pass 1"); put("role_code", "salesperson")
        }).jsonObject
        val pc = office.call("POST", "/w/$ws/devices/pairing-codes", buildJsonObject { put("user_id", m["user_id"]!!.jsonPrimitive.content) }).jsonObject
        val qr = PairingQr.parse(pc["qr_payload"].toString())!!
        val phoneKey = SoftwareSigner()
        val wifi = LocalApi(Endpoint.lan("127.0.0.1", qr.port, qr.cert_sha256))
        val p = wifi.pair(phoneKey, qr.code, "Ravi's phone", "Android 15")
        office.call("POST", "/w/$ws/devices/attachments/${p.attachment_id}/approve", buildJsonObject { put("version", 1) })
        wifi.login(phoneKey, p.device_id, "ravi", "temporary pass 1", null)
        wifi.call("POST", "/auth/password", buildJsonObject { put("current_password", "temporary pass 1"); put("new_password", "phone password 1") })
        wifi.login(phoneKey, p.device_id, "ravi", "phone password 1", null)
        var cert = wifi.deviceCertificate()
        for (i in 0 until 50) {
            if (cert.outsideUrl != null) break
            Thread.sleep(100); cert = wifi.deviceCertificate()
        }
        assertNotNull(cert.outsideUrl, "outside access is on")

        // Now Ravi is on the road: the office Wi-Fi address does not answer.
        val away = LocalApi(Endpoint.lan("127.0.0.1", 1, qr.cert_sha256)).also { it.token = wifi.token }
        val outside = Reach.outsideApi(away, phoneKey, cert, System.currentTimeMillis())!!
            .let { LocalApi(it.endpoint.copy(connectTo = "127.0.0.1")).also { a -> a.token = wifi.token } }
        // The relay needs a moment after the office connects; retry the first health check.
        var reach = Reach(away, outside)
        var api: LocalApi? = null
        for (i in 0 until 50) {
            api = runCatching { reach.pick() }.onFailure { if (i == 49) println("pick failed: $it") }.getOrNull()
            if (api != null) break
            Thread.sleep(100)
        }
        assertNotNull(api)
        assertEquals("outside", reach.route)

        val store = MemoryStore()
        val notes = VisitNotes(store) { System.currentTimeMillis() }
        repeat(25) { notes.create(null, "Party $it", "From the road $it", null, null, null) }
        SyncEngine(store, HttpSyncApi(api, ws), { System.currentTimeMillis() }).syncOnce()
        assertEquals(0, store.pendingCount())
        val list = office.call("GET", "/w/$ws/visit-notes?limit=100").jsonObject["visit_notes"]!!.jsonArray
        assertEquals(25, list.size)

        // Without the device certificate, the relay route refuses the phone.
        val noCert = LocalApi(Endpoint(cert.outsideUrl!!, qr.cert_sha256, null, "127.0.0.1")).also { it.token = wifi.token }
        assertFailsWith<VkError> { noCert.call("GET", "/me") }
        // A token copied to another phone (another device key) is useless from outside.
        val thiefKey = SoftwareSigner()
        val thief = LocalApi(Endpoint(cert.outsideUrl!!, qr.cert_sha256, ClientIdentity.fromPem(thiefKey.tlsKey(), cert.certificatePem), "127.0.0.1"))
            .also { it.token = wifi.token }
        assertFailsWith<VkError> { thief.call("GET", "/me") }
        assertTrue(true)
        println("LiveRelayTest: 25 notes synced from outside through the relay; no-certificate and copied-key phones refused")
    }
}
