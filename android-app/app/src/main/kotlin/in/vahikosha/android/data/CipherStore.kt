package `in`.vahikosha.android.data

import android.content.ContentValues
import android.content.Context
import androidx.sqlite.db.SupportSQLiteDatabase
import androidx.sqlite.db.SupportSQLiteOpenHelper
import java.io.File
import java.io.RandomAccessFile
import `in`.vahikosha.core.LocalRecord
import `in`.vahikosha.core.OutboxOp
import `in`.vahikosha.core.PendingFile
import `in`.vahikosha.core.Rejected
import `in`.vahikosha.core.SyncStore
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import net.zetetic.database.sqlcipher.SupportOpenHelperFactory

/**
 * The phone's copy, in an SQLCipher-encrypted SQLite file (AES-256, passphrase sealed by the
 * Android Keystore). Behaves exactly like core's MemoryStore, which the sync tests use.
 * Photos waiting to be sent are kept in app-private storage until the office has them.
 */
class CipherStore(private val context: Context, passphrase: ByteArray) : SyncStore {
    private val json = Json { ignoreUnknownKeys = true }
    private val db: SupportSQLiteDatabase
    val photoDir = File(context.filesDir, "outbox-files").apply { mkdirs() }

    init {
        System.loadLibrary("sqlcipher")
        val cfg = SupportSQLiteOpenHelper.Configuration.builder(context)
            .name("vahikosha.db")
            .callback(object : SupportSQLiteOpenHelper.Callback(1) {
                override fun onConfigure(db: SupportSQLiteDatabase) {
                    db.query("PRAGMA journal_mode = WAL").close()
                }
                override fun onCreate(db: SupportSQLiteDatabase) {
                    db.execSQL("CREATE TABLE outbox (seq INTEGER PRIMARY KEY AUTOINCREMENT, op_id TEXT NOT NULL UNIQUE, entity TEXT NOT NULL, entity_id TEXT NOT NULL, kind TEXT NOT NULL, fields TEXT NOT NULL, base TEXT NOT NULL, base_version INTEGER, made_at INTEGER NOT NULL, sending INTEGER NOT NULL DEFAULT 0)")
                    db.execSQL("CREATE INDEX ix_outbox_entity ON outbox(entity, entity_id)")
                    db.execSQL("CREATE TABLE record (entity TEXT NOT NULL, id TEXT NOT NULL, server TEXT, local TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0, problem TEXT, PRIMARY KEY (entity, id))")
                    db.execSQL("CREATE TABLE rejected (op_id TEXT PRIMARY KEY, entity TEXT NOT NULL, entity_id TEXT NOT NULL, kind TEXT NOT NULL, fields TEXT NOT NULL, code TEXT NOT NULL, message TEXT NOT NULL, at INTEGER NOT NULL)")
                    db.execSQL("CREATE TABLE file (id TEXT PRIMARY KEY, sha256 TEXT NOT NULL, size INTEGER NOT NULL, mime TEXT NOT NULL, received INTEGER NOT NULL DEFAULT 0, announced INTEGER NOT NULL DEFAULT 0, complete INTEGER NOT NULL DEFAULT 0)")
                    db.execSQL("CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL)")
                }
                override fun onUpgrade(db: SupportSQLiteDatabase, oldVersion: Int, newVersion: Int) {}
            })
            .build()
        db = SupportOpenHelperFactory(passphrase).create(cfg).writableDatabase
    }

    private fun obj(text: String?): JsonObject? = text?.let { json.parseToJsonElement(it) as? JsonObject }

    override fun <T> tx(block: () -> T): T {
        if (db.inTransaction()) return block()
        db.beginTransactionNonExclusive()
        try {
            val out = block()
            db.setTransactionSuccessful()
            return out
        } finally {
            db.endTransaction()
        }
    }

    private fun opFrom(c: android.database.Cursor) = OutboxOp(
        c.getLong(0), c.getString(1), c.getString(2), c.getString(3), c.getString(4), obj(c.getString(5))!!, obj(c.getString(6))!!,
        if (c.isNull(7)) null else c.getLong(7), c.getLong(8), c.getInt(9) == 1,
    )
    private val opCols = "seq, op_id, entity, entity_id, kind, fields, base, base_version, made_at, sending"

    private fun ops(sql: String, vararg args: Any?): List<OutboxOp> =
        db.query("SELECT $opCols FROM outbox $sql", args).use { c -> buildList { while (c.moveToNext()) add(opFrom(c)) } }

    override fun enqueue(op: OutboxOp): OutboxOp = tx {
        val seq = db.insert("outbox", 0, ContentValues().apply {
            put("op_id", op.opId); put("entity", op.entity); put("entity_id", op.entityId); put("kind", op.kind)
            put("fields", op.fields.toString()); put("base", op.base.toString()); put("base_version", op.baseVersion); put("made_at", op.madeAt)
        })
        op.copy(seq = seq)
    }

    override fun outbox(limit: Int) = ops("ORDER BY seq LIMIT ?", limit)
    override fun outboxFor(entity: String, id: String) = ops("WHERE entity = ? AND entity_id = ? ORDER BY seq", entity, id)
    override fun replaceOp(op: OutboxOp) {
        db.execSQL("UPDATE outbox SET fields = ?, base = ? WHERE op_id = ? AND sending = 0", arrayOf(op.fields.toString(), op.base.toString(), op.opId))
    }
    override fun markSending(opIds: Collection<String>) = tx { opIds.forEach { db.execSQL("UPDATE outbox SET sending = 1 WHERE op_id = ?", arrayOf(it)) } }
    override fun removeOps(opIds: Collection<String>) = tx { opIds.forEach { db.execSQL("DELETE FROM outbox WHERE op_id = ?", arrayOf(it)) } }
    override fun pendingCount(): Int = db.query("SELECT COUNT(*) FROM outbox").use { it.moveToFirst(); it.getInt(0) }

    private fun recFrom(c: android.database.Cursor) =
        LocalRecord(c.getString(0), c.getString(1), obj(c.getString(2)), obj(c.getString(3))!!, c.getInt(4) == 1, c.getString(5))

    override fun record(entity: String, id: String): LocalRecord? =
        db.query("SELECT entity, id, server, local, deleted, problem FROM record WHERE entity = ? AND id = ?", arrayOf(entity, id))
            .use { if (it.moveToFirst()) recFrom(it) else null }

    override fun putRecord(r: LocalRecord) {
        db.execSQL(
            "INSERT OR REPLACE INTO record (entity, id, server, local, deleted, problem) VALUES (?, ?, ?, ?, ?, ?)",
            arrayOf(r.entity, r.id, r.server?.toString(), r.local.toString(), if (r.deleted) 1 else 0, r.problem),
        )
    }

    override fun deleteRecord(entity: String, id: String) = db.execSQL("DELETE FROM record WHERE entity = ? AND id = ?", arrayOf(entity, id))

    override fun records(entity: String): List<LocalRecord> =
        db.query("SELECT entity, id, server, local, deleted, problem FROM record WHERE entity = ?", arrayOf(entity))
            .use { c -> buildList { while (c.moveToNext()) add(recFrom(c)) } }

    override fun cursor(): Long = db.query("SELECT v FROM meta WHERE k = 'cursor'").use { if (it.moveToFirst()) it.getString(0).toLong() else 0L }
    override fun setCursor(c: Long) = db.execSQL("INSERT OR REPLACE INTO meta (k, v) VALUES ('cursor', ?)", arrayOf(c.toString()))

    fun meta(k: String): String? = db.query("SELECT v FROM meta WHERE k = ?", arrayOf(k)).use { if (it.moveToFirst()) it.getString(0) else null }
    fun setMeta(k: String, v: String) = db.execSQL("INSERT OR REPLACE INTO meta (k, v) VALUES (?, ?)", arrayOf(k, v))

    override fun addRejected(r: Rejected) {
        db.execSQL(
            "INSERT OR REPLACE INTO rejected (op_id, entity, entity_id, kind, fields, code, message, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            arrayOf(r.opId, r.entity, r.entityId, r.kind, r.fields.toString(), r.code, r.message, r.at),
        )
    }

    override fun rejected(): List<Rejected> =
        db.query("SELECT op_id, entity, entity_id, kind, fields, code, message, at FROM rejected ORDER BY at DESC").use { c ->
            buildList { while (c.moveToNext()) add(Rejected(c.getString(0), c.getString(1), c.getString(2), c.getString(3), obj(c.getString(4))!!, c.getString(5), c.getString(6), c.getLong(7))) }
        }

    fun dismissRejected(opId: String) = db.execSQL("DELETE FROM rejected WHERE op_id = ?", arrayOf(opId))

    override fun addFile(f: PendingFile) {
        db.execSQL("INSERT OR REPLACE INTO file (id, sha256, size, mime) VALUES (?, ?, ?, ?)", arrayOf(f.id, f.sha256, f.size, f.mime))
    }

    override fun files(): List<PendingFile> =
        db.query("SELECT id, sha256, size, mime, received, announced, complete FROM file").use { c ->
            buildList { while (c.moveToNext()) add(PendingFile(c.getString(0), c.getString(1), c.getLong(2), c.getString(3), c.getLong(4), c.getInt(5) == 1, c.getInt(6) == 1)) }
        }

    override fun updateFile(f: PendingFile) {
        db.execSQL(
            "UPDATE file SET received = ?, announced = ?, complete = ? WHERE id = ?",
            arrayOf(f.received, if (f.announced) 1 else 0, if (f.complete) 1 else 0, f.id),
        )
        // The office has it: the phone's copy of the photo is no longer needed.
        if (f.complete) File(photoDir, f.id).delete()
    }

    override fun readFile(id: String, offset: Long, length: Int): ByteArray =
        RandomAccessFile(File(photoDir, id), "r").use { r -> ByteArray(length).also { r.seek(offset); r.readFully(it) } }
}
