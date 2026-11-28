package `in`.vahikosha.core

import java.security.MessageDigest
import java.util.UUID
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

/*
 * Offline-first sync for the phone.
 *
 * Every change made on the phone is written to the local copy and to the outbox in ONE
 * transaction, so a change is never on screen without also being queued. Each queued change
 * (an operation) has an ID made on the phone; the server applies each ID exactly once, so the
 * phone can resend after any failure without making doubles. Once an operation has been
 * handed to the network it is frozen: later edits become new operations instead of changing
 * one the server may already hold.
 *
 * What the phone shows for a record = the server's last copy with the phone's still-unsent
 * changes laid on top. Pulls replace the server copy and re-apply pending changes, so office
 * edits to other fields show up without losing anything typed on the phone.
 */

object Entity {
    const val PARTY = "party"
    const val STOCK_ITEM = "stock_item"
    const val VISIT_NOTE = "visit_note"
}

data class OutboxOp(
    val seq: Long,
    val opId: String,
    val entity: String,
    val entityId: String,
    /** create | update | delete */
    val kind: String,
    val fields: JsonObject,
    val base: JsonObject,
    val baseVersion: Long?,
    val madeAt: Long,
    /** Handed to the network at least once: never changed again. */
    val sending: Boolean = false,
)

data class LocalRecord(
    val entity: String,
    val id: String,
    /** The server's last copy, or null if the server has never had it. */
    val server: JsonObject?,
    /** What the phone shows: server copy plus unsent changes. */
    val local: JsonObject,
    val deleted: Boolean = false,
    /** Why the server refused this phone's change, if it did. */
    val problem: String? = null,
)

data class PendingFile(
    val id: String,
    val sha256: String,
    val size: Long,
    val mime: String,
    val received: Long = 0,
    val announced: Boolean = false,
    val complete: Boolean = false,
)

data class Rejected(val opId: String, val entity: String, val entityId: String, val kind: String, val fields: JsonObject, val code: String, val message: String, val at: Long)

data class Change(val seq: Long, val entity: String, val id: String, val op: String, val body: JsonObject?)

data class PullPage(val changes: List<Change>, val cursor: Long, val more: Boolean)

data class FileState(val received: Long, val complete: Boolean)

/** The phone's database. Room + SQLCipher on Android; in memory for tests. */
interface SyncStore {
    fun <T> tx(block: () -> T): T

    fun enqueue(op: OutboxOp): OutboxOp
    fun outbox(limit: Int): List<OutboxOp>
    fun outboxFor(entity: String, id: String): List<OutboxOp>
    fun replaceOp(op: OutboxOp)
    fun markSending(opIds: Collection<String>)
    fun removeOps(opIds: Collection<String>)
    fun pendingCount(): Int

    fun record(entity: String, id: String): LocalRecord?
    fun putRecord(r: LocalRecord)
    fun deleteRecord(entity: String, id: String)
    fun records(entity: String): List<LocalRecord>

    fun cursor(): Long
    fun setCursor(c: Long)

    fun addRejected(r: Rejected)
    fun rejected(): List<Rejected>

    fun addFile(f: PendingFile)
    fun files(): List<PendingFile>
    fun updateFile(f: PendingFile)
    /** Bytes of a file the phone is sending (from its private storage). */
    fun readFile(id: String, offset: Long, length: Int): ByteArray
}

/** The server calls sync needs. [HttpSyncApi] talks to the office server. */
interface SyncApi {
    fun push(ops: List<OutboxOp>): List<JsonObject>
    fun pull(cursor: Long, limit: Int): PullPage
    fun announceFile(f: PendingFile): FileState
    /** Returns the server's state; a wrong offset returns the server's position (not an error). */
    fun putPiece(id: String, offset: Long, bytes: ByteArray): FileState
}

class HttpSyncApi(private val api: LocalApi, private val workspaceId: String) : SyncApi {
    override fun push(ops: List<OutboxOp>): List<JsonObject> {
        val body = buildJsonObject {
            put("ops", buildJsonArray {
                ops.forEach { o ->
                    add(buildJsonObject {
                        put("op_id", o.opId); put("entity", o.entity); put("entity_id", o.entityId); put("kind", o.kind)
                        put("fields", o.fields); put("base", o.base); o.baseVersion?.let { put("base_version", it) }; put("made_at", o.madeAt)
                    })
                }
            })
        }
        return api.call("POST", "/w/$workspaceId/sync/push", body).jsonObject["results"]!!.jsonArray.map { it.jsonObject }
    }

    override fun pull(cursor: Long, limit: Int): PullPage {
        val o = api.call("GET", "/w/$workspaceId/sync/pull?cursor=$cursor&limit=$limit").jsonObject
        val changes = o["changes"]!!.jsonArray.map {
            val c = it.jsonObject
            Change(
                c["seq"]!!.jsonPrimitive.longOrNull ?: 0, c["entity"]!!.jsonPrimitive.content, c["id"]!!.jsonPrimitive.content,
                c["op"]!!.jsonPrimitive.content, (c["body"] as? JsonObject),
            )
        }
        return PullPage(changes, o["cursor"]!!.jsonPrimitive.longOrNull ?: cursor, o["more"]!!.jsonPrimitive.booleanOrNull ?: false)
    }

    override fun announceFile(f: PendingFile): FileState {
        val o = api.call("POST", "/w/$workspaceId/sync/files", buildJsonObject {
            put("id", f.id); put("sha256", f.sha256); put("size", f.size); put("mime", f.mime)
        }).jsonObject
        return FileState(o["received"]!!.jsonPrimitive.longOrNull ?: 0, o["status"]?.jsonPrimitive?.contentOrNull == "complete")
    }

    override fun putPiece(id: String, offset: Long, bytes: ByteArray): FileState = try {
        val o = api.callBytes("PUT", "/w/$workspaceId/sync/files/$id?offset=$offset", bytes).jsonObject
        FileState(o["received"]!!.jsonPrimitive.longOrNull ?: 0, o["status"]?.jsonPrimitive?.contentOrNull == "complete")
    } catch (e: VkError.Api) {
        val received = e.body?.get("received")?.jsonPrimitive?.longOrNull
        if (e.status == 409 && received != null) FileState(received, false) else throw e
    }
}

data class SyncReport(
    val sent: Int = 0,
    val rejected: Int = 0,
    val conflicts: Int = 0,
    val received: Int = 0,
    val filesDone: Int = 0,
    val pending: Int = 0,
)

class SyncEngine(
    private val store: SyncStore,
    private val api: SyncApi,
    private val now: () -> Long = System::currentTimeMillis,
    private val batch: Int = 100,
    private val pageSize: Int = 500,
    private val pieceSize: Int = 256 * 1024,
) {
    /**
     * One full round: announce files, send changes, send file pieces, pull. Any network error
     * stops the round and is thrown; everything done so far is kept, and the next round
     * carries on from there (WorkManager retries with backoff).
     */
    fun syncOnce(): SyncReport {
        var r = SyncReport()
        // 1. Announce files so notes that point at them are accepted before the bytes arrive.
        for (f in store.files().filter { !it.announced }) {
            val s = api.announceFile(f)
            store.updateFile(f.copy(announced = true, received = s.received, complete = s.complete))
        }
        // 2. Changes, oldest first.
        while (true) {
            val ops = store.outbox(batch)
            if (ops.isEmpty()) break
            store.markSending(ops.map { it.opId })
            val results = api.push(ops)
            val byId = results.associateBy { it["op_id"]?.jsonPrimitive?.contentOrNull }
            store.tx {
                val done = mutableListOf<String>()
                val touched = mutableSetOf<Pair<String, String>>()
                for (op in ops) {
                    val res = byId[op.opId] ?: continue // not answered: resend next round
                    done += op.opId
                    touched += op.entity to op.entityId
                    when (res["status"]?.jsonPrimitive?.contentOrNull) {
                        "rejected" -> {
                            val code = res["error"]?.jsonPrimitive?.contentOrNull ?: "rejected"
                            val msg = res["message"]?.jsonPrimitive?.contentOrNull ?: "The office server refused this change."
                            store.addRejected(Rejected(op.opId, op.entity, op.entityId, op.kind, op.fields, code, msg, now()))
                            store.record(op.entity, op.entityId)?.let { store.putRecord(it.copy(problem = msg)) }
                            r = r.copy(rejected = r.rejected + 1)
                        }
                        else -> {
                            r = r.copy(sent = r.sent + 1, conflicts = r.conflicts + ((res["conflicts"] as? JsonArray)?.size ?: 0))
                            // The server now holds this change: fold it into the server copy.
                            store.record(op.entity, op.entityId)?.let { rec ->
                                val server = if (op.kind == "delete") null else merge(rec.server ?: JsonObject(emptyMap()), op.fields)
                                store.putRecord(rec.copy(server = server))
                            }
                        }
                    }
                }
                store.removeOps(done)
                touched.forEach { (e, id) -> recompute(e, id) }
            }
            if (byId.isEmpty()) break
        }
        // 3. File pieces.
        for (f in store.files().filter { it.announced && !it.complete }) {
            var cur = f
            while (!cur.complete && cur.received < cur.size) {
                val len = minOf(pieceSize.toLong(), cur.size - cur.received).toInt()
                val s = api.putPiece(cur.id, cur.received, store.readFile(cur.id, cur.received, len))
                cur = cur.copy(received = s.received, complete = s.complete)
                store.updateFile(cur)
            }
            if (cur.complete) r = r.copy(filesDone = r.filesDone + 1)
        }
        // 4. Pull what changed in the office.
        while (true) {
            val page = api.pull(store.cursor(), pageSize)
            store.tx {
                page.changes.forEach { applyChange(it) }
                store.setCursor(page.cursor)
            }
            r = r.copy(received = r.received + page.changes.size)
            if (!page.more) break
        }
        return r.copy(pending = store.pendingCount())
    }

    private fun applyChange(c: Change) {
        val rec = store.record(c.entity, c.id)
        if (c.op == "delete") {
            if (store.outboxFor(c.entity, c.id).isEmpty()) store.deleteRecord(c.entity, c.id)
            else store.putRecord((rec ?: LocalRecord(c.entity, c.id, null, JsonObject(emptyMap()))).copy(server = null, deleted = true))
            return
        }
        val body = c.body ?: return
        store.putRecord((rec ?: LocalRecord(c.entity, c.id, null, body)).copy(server = body, deleted = false))
        recompute(c.entity, c.id)
    }

    /** local = server copy + pending changes, in order. */
    private fun recompute(entity: String, id: String) {
        val rec = store.record(entity, id) ?: return
        var local = rec.server ?: JsonObject(emptyMap())
        var deleted = rec.server == null && rec.deleted
        val pending = store.outboxFor(entity, id)
        for (op in pending) {
            if (op.kind == "delete") deleted = true else local = merge(local, op.fields)
        }
        if (rec.server == null && pending.isEmpty() && rec.problem == null) {
            store.deleteRecord(entity, id)
            return
        }
        store.putRecord(rec.copy(local = local, deleted = deleted || (rec.deleted && rec.server == null)))
    }

    companion object {
        fun merge(a: JsonObject, b: JsonObject): JsonObject = JsonObject(a + b)
    }
}

/** Visit notes: what the phone's screens call. Each call is one local transaction. */
class VisitNotes(private val store: SyncStore, private val now: () -> Long = System::currentTimeMillis) {
    private fun newId() = UUID.randomUUID().toString()

    fun create(partyGuid: String?, partyName: String, note: String, outcome: String?, lat: Double?, lng: Double?, photoIds: List<String> = emptyList()): String {
        val id = newId()
        val fields = buildJsonObject {
            put("party_guid", partyGuid); put("party_name", partyName.trim()); put("note", note.trim())
            put("outcome", outcome?.trim()?.takeIf { it.isNotEmpty() }); put("visited_at", now())
            put("lat", lat); put("lng", lng)
            put("photo_ids", buildJsonArray { photoIds.forEach { add(JsonPrimitive(it)) } })
        }
        store.tx {
            store.enqueue(OutboxOp(0, newId(), Entity.VISIT_NOTE, id, "create", fields, JsonObject(emptyMap()), null, now()))
            store.putRecord(LocalRecord(Entity.VISIT_NOTE, id, null, fields))
        }
        return id
    }

    /** Change some fields. Only fields whose value differs are sent. */
    fun update(id: String, changes: Map<String, JsonElement>) {
        store.tx {
            val rec = store.record(Entity.VISIT_NOTE, id) ?: error("no such visit note")
            val changed = changes.filter { (k, v) -> rec.local[k] ?: JsonNull != v }
            if (changed.isEmpty()) return@tx
            val pending = store.outboxFor(Entity.VISIT_NOTE, id)
            val openCreate = pending.lastOrNull()?.takeIf { it.kind == "create" && !it.sending }
            val openUpdate = pending.lastOrNull()?.takeIf { it.kind == "update" && !it.sending }
            when {
                // Not sent yet: fold into the waiting operation.
                openCreate != null -> store.replaceOp(openCreate.copy(fields = JsonObject(openCreate.fields + changed)))
                openUpdate != null -> store.replaceOp(
                    openUpdate.copy(
                        fields = JsonObject(openUpdate.fields + changed),
                        base = JsonObject(changed.keys.filter { it !in openUpdate.base }.associateWith { rec.local[it] ?: JsonNull } + openUpdate.base),
                    ),
                )
                // The server never accepted it (refused earlier): offer it again as a new record.
                rec.server == null && pending.isEmpty() ->
                    store.enqueue(OutboxOp(0, newId(), Entity.VISIT_NOTE, id, "create", JsonObject(rec.local + changed), JsonObject(emptyMap()), null, now()))
                else -> store.enqueue(
                    OutboxOp(0, newId(), Entity.VISIT_NOTE, id, "update", JsonObject(changed), JsonObject(changed.keys.associateWith { rec.local[it] ?: JsonNull }), null, now()),
                )
            }
            store.putRecord(rec.copy(local = JsonObject(rec.local + changed), problem = null))
        }
    }

    fun delete(id: String) {
        store.tx {
            val rec = store.record(Entity.VISIT_NOTE, id) ?: return@tx
            val pending = store.outboxFor(Entity.VISIT_NOTE, id)
            if (rec.server == null && pending.isNotEmpty() && pending.none { it.sending }) {
                // Never left the phone: just forget it.
                store.removeOps(pending.map { it.opId })
                store.deleteRecord(Entity.VISIT_NOTE, id)
                return@tx
            }
            val version = rec.server?.get("version")?.jsonPrimitive?.longOrNull
            store.enqueue(OutboxOp(0, newId(), Entity.VISIT_NOTE, id, "delete", JsonObject(emptyMap()), JsonObject(emptyMap()), version, now()))
            store.putRecord(rec.copy(deleted = true))
        }
    }

    fun list(): List<LocalRecord> = store.records(Entity.VISIT_NOTE).filter { !it.deleted }
        .sortedByDescending { it.local["visited_at"]?.jsonPrimitive?.longOrNull ?: 0 }
}

/** Queue a photo the phone has saved privately. Returns its file ID for a visit note. */
fun queuePhoto(store: SyncStore, bytes: ByteArray, mime: String): String {
    val id = UUID.randomUUID().toString()
    val sha = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
    store.addFile(PendingFile(id, sha, bytes.size.toLong(), mime))
    return id
}
