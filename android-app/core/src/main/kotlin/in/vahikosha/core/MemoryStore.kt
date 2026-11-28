package `in`.vahikosha.core

/**
 * A [SyncStore] kept in memory. Used by tests, and as the reference the Room store must
 * behave like. Transactions roll back on an exception, like a database would.
 */
class MemoryStore : SyncStore {
    private data class State(
        val ops: LinkedHashMap<String, OutboxOp> = LinkedHashMap(),
        val records: HashMap<Pair<String, String>, LocalRecord> = HashMap(),
        val rejected: MutableList<Rejected> = mutableListOf(),
        val files: LinkedHashMap<String, PendingFile> = LinkedHashMap(),
        var cursor: Long = 0,
        var nextSeq: Long = 1,
    ) {
        fun copy() = State(LinkedHashMap(ops), HashMap(records), rejected.toMutableList(), LinkedHashMap(files), cursor, nextSeq)
    }

    private var s = State()
    private val lock = Any()
    private var depth = 0
    val fileBytes = HashMap<String, ByteArray>()

    override fun <T> tx(block: () -> T): T = synchronized(lock) {
        val saved = if (depth == 0) s.copy() else null
        depth++
        try {
            block()
        } catch (e: Throwable) {
            if (saved != null) s = saved
            throw e
        } finally {
            depth--
        }
    }

    override fun enqueue(op: OutboxOp): OutboxOp = tx {
        val o = op.copy(seq = s.nextSeq++)
        s.ops[o.opId] = o
        o
    }

    override fun outbox(limit: Int) = tx { s.ops.values.sortedBy { it.seq }.take(limit) }
    override fun outboxFor(entity: String, id: String) = tx { s.ops.values.filter { it.entity == entity && it.entityId == id }.sortedBy { it.seq } }
    override fun replaceOp(op: OutboxOp) = tx { check(s.ops[op.opId]?.sending == false) { "a sent change cannot be edited" }; s.ops[op.opId] = op }
    override fun markSending(opIds: Collection<String>) = tx { opIds.forEach { id -> s.ops[id]?.let { s.ops[id] = it.copy(sending = true) } } }
    override fun removeOps(opIds: Collection<String>) = tx { opIds.forEach { s.ops.remove(it) } }
    override fun pendingCount() = tx { s.ops.size }

    override fun record(entity: String, id: String) = tx { s.records[entity to id] }
    override fun putRecord(r: LocalRecord) = tx { s.records[r.entity to r.id] = r }
    override fun deleteRecord(entity: String, id: String) = tx { s.records.remove(entity to id); Unit }
    override fun records(entity: String) = tx { s.records.values.filter { it.entity == entity } }

    override fun cursor() = tx { s.cursor }
    override fun setCursor(c: Long) = tx { s.cursor = c }

    override fun addRejected(r: Rejected) = tx { s.rejected += r; Unit }
    override fun rejected() = tx { s.rejected.toList() }

    override fun addFile(f: PendingFile) = tx { s.files[f.id] = f }
    override fun files() = tx { s.files.values.toList() }
    override fun updateFile(f: PendingFile) = tx { s.files[f.id] = f }
    override fun readFile(id: String, offset: Long, length: Int): ByteArray =
        fileBytes[id]!!.copyOfRange(offset.toInt(), offset.toInt() + length)
}
