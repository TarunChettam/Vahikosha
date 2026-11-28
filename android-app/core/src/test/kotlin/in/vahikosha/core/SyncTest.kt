package `in`.vahikosha.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonPrimitive

/** The phone's local rules, without a server. */
class SyncTest {
    private var clock = 1_732_000_000_000L
    private fun store() = MemoryStore()

    @Test fun aNoteAndItsQueuedChangeAreSavedTogether() {
        val s = store()
        val notes = VisitNotes(s) { clock }
        val id = notes.create("g1", " Ganesh Agencies ", "Asked for fans", null, 12.9, 77.5)
        assertEquals(1, s.pendingCount())
        assertEquals("Ganesh Agencies", notes.list().single().local["party_name"]!!.jsonPrimitive.content)
        // Edits before sending fold into the waiting create: still one change to send.
        notes.update(id, mapOf("outcome" to JsonPrimitive("Order Monday")))
        assertEquals(1, s.pendingCount())
        assertEquals("Order Monday", s.outbox(10).single().fields["outcome"]!!.jsonPrimitive.content)
        // Deleting a note that never left the phone forgets it entirely.
        notes.delete(id)
        assertEquals(0, s.pendingCount())
        assertTrue(notes.list().isEmpty())
    }

    @Test fun aChangeAlreadySentIsNeverEdited() {
        val s = store()
        val notes = VisitNotes(s) { clock }
        val id = notes.create(null, "Lakshmi Stores", "Closed", null, null, null)
        s.markSending(s.outbox(10).map { it.opId })
        notes.update(id, mapOf("note" to JsonPrimitive("Closed, come Monday")))
        val ops = s.outbox(10)
        assertEquals(listOf("create", "update"), ops.map { it.kind })
        assertEquals("Closed", ops[0].fields["note"]!!.jsonPrimitive.content)
        // The update says what the phone saw before, for the server's merge.
        assertEquals("Closed", ops[1].base["note"]!!.jsonPrimitive.content)
    }

    @Test fun aFailedTransactionLeavesNothingHalfDone() {
        val s = store()
        runCatching {
            s.tx {
                s.enqueue(OutboxOp(0, "x", Entity.VISIT_NOTE, "n", "create", kotlinx.serialization.json.JsonObject(emptyMap()), kotlinx.serialization.json.JsonObject(emptyMap()), null, 0))
                error("power cut")
            }
        }
        assertEquals(0, s.pendingCount())
        assertNull(s.record(Entity.VISIT_NOTE, "n"))
    }
}
