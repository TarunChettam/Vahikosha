package `in`.vahikosha.core

import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/**
 * The phone's sync code against a real, freshly started Vahikosha Server, with a bad network:
 *   vk-server run --dev --data-dir <empty folder>   then   VK_TEST_SYNC=1 gradle :core:test
 * A salesperson's phone works a day offline, then syncs through a connection that drops a
 * third of the answers. The office must end with every note exactly once.
 */
class LiveSyncTest {
    private fun totp(base32: String, step: Long): String {
        val alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
        var bits = ""
        base32.uppercase().filter { it != '=' }.forEach { bits += alphabet.indexOf(it).toString(2).padStart(5, '0') }
        val key = bits.chunked(8).filter { it.length == 8 }.map { it.toInt(2).toByte() }.toByteArray()
        val msg = java.nio.ByteBuffer.allocate(8).putLong(System.currentTimeMillis() / 30000 + step).array()
        val h = Mac.getInstance("HmacSHA1").apply { init(SecretKeySpec(key, "HmacSHA1")) }.doFinal(msg)
        val o = h[19].toInt() and 15
        val bin = ((h[o].toInt() and 0x7f) shl 24) or ((h[o + 1].toInt() and 0xff) shl 16) or ((h[o + 2].toInt() and 0xff) shl 8) or (h[o + 3].toInt() and 0xff)
        return (bin % 1_000_000).toString().padStart(6, '0')
    }

    /** Lets each call reach the server, then sometimes loses the answer. */
    class FlakyApi(private val real: SyncApi, private val rnd: Random) : SyncApi {
        var lost = 0
        private fun <T> maybeLose(v: T): T {
            if (rnd.nextInt(3) == 0) { lost++; throw VkError.Network("connection dropped (test)") }
            return v
        }
        override fun push(ops: List<OutboxOp>) = maybeLose(real.push(ops))
        override fun pull(cursor: Long, limit: Int) = maybeLose(real.pull(cursor, limit))
        override fun announceFile(f: PendingFile) = maybeLose(real.announceFile(f))
        override fun putPiece(id: String, offset: Long, bytes: ByteArray) = maybeLose(real.putPiece(id, offset, bytes))
    }

    @Test fun aDayOfflineThenABadConnectionLosesAndDoublesNothing() {
        if (System.getenv("VK_TEST_SYNC").isNullOrBlank()) {
            println("LiveSyncTest skipped: set VK_TEST_SYNC=1 with a fresh server running")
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
        office.call("POST", "/auth/app-code/confirm", buildJsonObject { put("app_code", totp(secret, 0)) })

        // A salesperson with a paired, approved phone (over pinned TLS).
        val m = office.call("POST", "/w/$ws/members", buildJsonObject {
            put("login_id", "ravi"); put("display_name", "Ravi Sales"); put("temporary_password", "temporary pass 1"); put("role_code", "salesperson")
        }).jsonObject
        val pc = office.call("POST", "/w/$ws/devices/pairing-codes", buildJsonObject { put("user_id", m["user_id"]!!.jsonPrimitive.content) }).jsonObject
        val qr = PairingQr.parse(pc["qr_payload"].toString())!!
        val phoneKey = SoftwareSigner()
        val phone = LocalApi(Endpoint.lan("127.0.0.1", qr.port, qr.cert_sha256))
        val p = phone.pair(phoneKey, qr.code, "Ravi's phone", "Android 15")
        office.call("POST", "/w/$ws/devices/attachments/${p.attachment_id}/approve", buildJsonObject { put("version", 1) })
        phone.login(phoneKey, p.device_id, "ravi", "temporary pass 1", null)
        phone.call("POST", "/auth/password", buildJsonObject { put("current_password", "temporary pass 1"); put("new_password", "phone password 1") })
        phone.login(phoneKey, p.device_id, "ravi", "phone password 1", null)

        // A day offline: 200 notes, 30 with photos, 40 edited after being written, 5 deleted.
        var clock = System.currentTimeMillis() - 8 * 3600_000
        val store = MemoryStore()
        val notes = VisitNotes(store) { clock }
        val ids = (0 until 200).map { i ->
            clock += 60_000
            val photos = if (i % 6 == 0 && i / 6 < 30) {
                val bytes = Random(i).nextBytes(150_000 + i * 997)
                val fid = queuePhoto(store, bytes, "image/jpeg")
                store.fileBytes[fid] = bytes
                listOf(fid)
            } else emptyList()
            notes.create(null, "Party ${i % 17}", "Visit $i", null, 12.97, 77.59, photos)
        }
        val rnd = Random(42)
        val flaky = FlakyApi(HttpSyncApi(phone, ws), rnd)
        val engine = SyncEngine(store, flaky, { clock }, batch = 25, pageSize = 40, pieceSize = 64 * 1024)
        // Signal comes and goes: sync a little, edit some notes while syncing, sync again.
        var rounds = 0
        var edited = 0
        while (rounds < 400) {
            rounds++
            runCatching { engine.syncOnce() }
            if (edited < 40) {
                notes.update(ids[edited * 5], mapOf("outcome" to JsonPrimitive("Outcome ${edited * 5}")))
                edited++
            } else if (edited < 45) {
                notes.delete(ids[(edited - 40) * 10 + 3]) // notes 3, 13, 23, 33, 43: none edited (multiples of 5) or with a photo (multiples of 6)
                edited++
            } else if (store.pendingCount() == 0 && store.files().all { it.complete }) {
                // One last clean pull.
                if (runCatching { engine.syncOnce() }.isSuccess) break
            }
        }
        assertTrue(flaky.lost > 10, "the test really dropped answers (${flaky.lost})")
        assertEquals(0, store.pendingCount(), "everything sent")
        assertTrue(store.rejected().isEmpty(), "nothing refused: ${store.rejected()}")
        assertTrue(store.files().all { it.complete })

        // The office: exactly 195 notes, 40 outcomes, 30 photos, all files intact.
        val list = office.call("GET", "/w/$ws/visit-notes?limit=500").jsonObject["visit_notes"]!!.jsonArray.map { it.jsonObject }
        assertEquals(195, list.size)
        assertEquals(195, list.map { it["id"]!!.jsonPrimitive.content }.toSet().size)
        assertEquals(40, list.count { it["outcome"] is JsonPrimitive && it["outcome"]!!.jsonPrimitive.isString })
        assertEquals(30, list.count { it["photo_ids"]!!.jsonArray.size == 1 })
        val one = store.files().first()
        val f = office.call("GET", "/w/$ws/sync/files/${one.id}").jsonObject
        assertEquals("complete", f["status"]!!.jsonPrimitive.content)

        // The office edits a note's text while the phone has an unsent outcome change:
        // after the next sync the phone shows both.
        val target = ids[150]
        val serverNote = list.first { it["id"]!!.jsonPrimitive.content == target }
        office.call("POST", "/w/$ws/sync/push", buildJsonObject {
            put("ops", buildJsonArray {
                add(buildJsonObject {
                    put("op_id", "office-1"); put("entity", "visit_note"); put("entity_id", target); put("kind", "update")
                    putJsonObject("fields") { put("note", "Visit 150 (checked by office)") }
                    putJsonObject("base") { put("note", serverNote["note"]!!.jsonPrimitive.content) }
                })
            })
        })
        notes.update(target, mapOf("outcome" to JsonPrimitive("Follow up Friday")))
        val clean = SyncEngine(store, HttpSyncApi(phone, ws), { clock })
        clean.syncOnce()
        val local = store.record(Entity.VISIT_NOTE, target)!!.local
        assertEquals("Visit 150 (checked by office)", local["note"]!!.jsonPrimitive.content)
        assertEquals("Follow up Friday", local["outcome"]!!.jsonPrimitive.content)
        assertEquals(195, notes.list().size)
        println("LiveSyncTest: $rounds rounds, ${flaky.lost} answers dropped, 195 notes and 30 photos arrived once each")
    }
}
