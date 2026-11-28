package `in`.vahikosha.android.ui

import android.graphics.Bitmap
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.composables.icons.lucide.Camera
import com.composables.icons.lucide.CircleAlert
import com.composables.icons.lucide.Lucide
import com.composables.icons.lucide.RefreshCw
import com.composables.icons.lucide.Search
import com.vahikosha.design.VkRadius
import com.vahikosha.design.VkSize
import com.vahikosha.design.VkSpace
import java.io.ByteArrayOutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import `in`.vahikosha.android.data.PhoneData
import `in`.vahikosha.core.Entity
import `in`.vahikosha.core.LocalRecord
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull

private fun LocalRecord.text(k: String) = local[k]?.let { (it as? JsonPrimitive)?.contentOrNull }
private fun LocalRecord.long(k: String) = local[k]?.let { (it as? JsonPrimitive)?.longOrNull }

/** Rupees with Indian grouping, from paise. Tally's sign: negative is Dr. */
fun rupees(paise: Long, drCr: Boolean = false): String {
    val abs = kotlin.math.abs(paise)
    val r = (abs / 100).toString()
    val grouped = if (r.length <= 3) r else r.dropLast(3).reversed().chunked(2).joinToString(",").reversed() + "," + r.takeLast(3)
    val s = "₹$grouped.${(abs % 100).toString().padStart(2, '0')}"
    return if (!drCr || paise == 0L) s else if (paise < 0) "$s Dr" else "$s Cr"
}

private fun whenText(ms: Long?): String = ms?.let { SimpleDateFormat("d MMM, h:mm a", Locale("en", "IN")).format(Date(it)) } ?: "never"

@Composable
private fun RowCard(title: String, sub: String?, trailing: String?, problem: String? = null, onClick: (() -> Unit)? = null) {
    val vk = LocalVk.current
    Card(
        Modifier.fillMaxWidth().heightIn(min = VkSize.controlMobile).let { if (onClick != null) it.clickable(onClick = onClick) else it },
        shape = RoundedCornerShape(VkRadius.md), colors = CardDefaults.cardColors(containerColor = vk.surface), border = BorderStroke(Dp.Hairline, vk.border),
    ) {
        Row(Modifier.padding(VkSpace.s_3), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(VkSpace.s_3)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.titleSmall, color = vk.text)
                if (!sub.isNullOrBlank()) Text(sub, style = MaterialTheme.typography.bodySmall, color = vk.textMuted)
                if (problem != null) Text("Not saved in the office: $problem", style = MaterialTheme.typography.bodySmall, color = vk.danger)
            }
            if (trailing != null) Text(trailing, style = MaterialTheme.typography.bodyMedium, color = vk.text)
        }
    }
}

@Composable
private fun SearchField(value: String, onChange: (String) -> Unit, label: String) {
    OutlinedTextField(
        value = value, onValueChange = onChange, label = { Text(label) }, singleLine = true,
        leadingIcon = { Icon(Lucide.Search, contentDescription = null) }, modifier = Modifier.fillMaxWidth(),
    )
}

/** Parties from Tally (debtors and creditors), read only, from the phone's copy. */
@Composable
fun PartiesTab() {
    val ctx = LocalContext.current
    val status by PhoneData.status.collectAsStateWithLifecycle()
    var q by rememberSaveable { mutableStateOf("") }
    val all = remember(status.version) { PhoneData.store(ctx).records(Entity.PARTY).sortedBy { it.text("name") } }
    val list = all.filter { q.isBlank() || (it.text("name") ?: "").contains(q, true) || (it.text("gstin") ?: "").contains(q, true) }
    Column(verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
        SearchField(q, { q = it }, "Search party or GSTIN")
        if (all.isEmpty()) Notice("No parties on this phone yet. They arrive from Tally at the next sync.")
        LazyColumn(verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
            items(list, key = { it.id }) { p ->
                RowCard(
                    p.text("name") ?: "", listOfNotNull(p.text("group"), p.text("mobile") ?: p.text("phone")).joinToString(" · "),
                    p.long("closing_paise")?.let { rupees(it, drCr = true) },
                )
            }
        }
    }
}

/** Stock items from Tally, read only. */
@Composable
fun StockTab() {
    val ctx = LocalContext.current
    val status by PhoneData.status.collectAsStateWithLifecycle()
    var q by rememberSaveable { mutableStateOf("") }
    val all = remember(status.version) { PhoneData.store(ctx).records(Entity.STOCK_ITEM).sortedBy { it.text("name") } }
    val list = all.filter { q.isBlank() || (it.text("name") ?: "").contains(q, true) || (it.text("hsn") ?: "").contains(q, true) }
    Column(verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
        SearchField(q, { q = it }, "Search item or HSN")
        if (all.isEmpty()) Notice("No stock items on this phone yet. They arrive from Tally at the next sync.")
        LazyColumn(verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
            items(list, key = { it.id }) { i ->
                val qty = (i.long("closing_qty") ?: 0) / 1000.0
                RowCard(i.text("name") ?: "", listOfNotNull(i.text("group"), i.text("hsn")?.let { "HSN $it" }).joinToString(" · "), "${"%,.2f".format(qty)} ${i.text("unit") ?: ""}".trim())
            }
        }
    }
}

/** Visit notes: this person's notes, written offline and sent when there is signal. */
@Composable
fun VisitsTab() {
    val ctx = LocalContext.current
    val status by PhoneData.status.collectAsStateWithLifecycle()
    var adding by rememberSaveable { mutableStateOf(false) }
    val notes = remember(status.version) { PhoneData.notes(ctx).list() }
    val unsent = remember(status.version) { PhoneData.store(ctx).outbox(1000).map { it.entityId }.toSet() }
    Column(verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
        PrimaryButton("New visit note", busy = false) { adding = true }
        if (notes.isEmpty()) Notice("No visit notes yet. Notes you write are kept on this phone and sent to the office when there is signal.")
        LazyColumn(verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
            items(notes, key = { it.id }) { n ->
                RowCard(
                    n.text("party_name") ?: "",
                    listOfNotNull(n.text("note"), n.text("outcome")?.let { "Outcome: $it" }).joinToString("\n"),
                    if (n.id in unsent) "Waiting to send" else whenText(n.long("visited_at")),
                    problem = n.problem,
                )
            }
        }
    }
    if (adding) NewVisitDialog { adding = false }
}

@Composable
private fun NewVisitDialog(onDone: () -> Unit) {
    val ctx = LocalContext.current
    val vk = LocalVk.current
    var party by rememberSaveable { mutableStateOf("") }
    var partyGuid by rememberSaveable { mutableStateOf<String?>(null) }
    var note by rememberSaveable { mutableStateOf("") }
    var outcome by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    val photos = remember { mutableStateListOf<String>() }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicturePreview()) { bmp: Bitmap? ->
        if (bmp != null && photos.size < 10) {
            val out = ByteArrayOutputStream()
            bmp.compress(Bitmap.CompressFormat.JPEG, 85, out)
            photos += PhoneData.queuePhoto(ctx, out.toByteArray())
        }
    }
    val matches = remember(party) {
        if (party.length < 2 || partyGuid != null) emptyList()
        else PhoneData.store(ctx).records(Entity.PARTY).filter { (it.text("name") ?: "").contains(party, true) }.take(5)
    }
    AlertDialog(
        onDismissRequest = onDone,
        title = { Text("New visit note") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
                if (error != null) Notice(error!!, Tone.Danger)
                OutlinedTextField(party, { party = it; partyGuid = null }, label = { Text("Party") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                matches.forEach { m ->
                    TextButton(onClick = { party = m.text("name") ?: ""; partyGuid = m.id }) { Text(m.text("name") ?: "") }
                }
                OutlinedTextField(note, { note = it }, label = { Text("What happened") }, minLines = 3, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(outcome, { outcome = it }, label = { Text("Outcome (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedButton(onClick = { camera.launch(null) }, enabled = photos.size < 10) {
                    Icon(Lucide.Camera, contentDescription = null)
                    Spacer(Modifier.padding(start = VkSpace.s_1))
                    Text(if (photos.isEmpty()) "Add a photo" else "${photos.size} photo${if (photos.size > 1) "s" else ""} · add another")
                }
                Text("Saved on this phone at once, and sent to the office when there is signal.", style = MaterialTheme.typography.bodySmall, color = vk.textMuted)
            }
        },
        confirmButton = {
            TextButton(onClick = {
                when {
                    party.isBlank() -> error = "Enter the party's name."
                    note.isBlank() -> error = "Write what happened."
                    else -> {
                        PhoneData.notes(ctx).create(partyGuid, party, note, outcome, null, null, photos.toList())
                        PhoneData.changed(ctx)
                        onDone()
                    }
                }
            }) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDone) { Text("Cancel") } },
    )
}

/** Sync state, "Sync now" and anything the office refused. */
@Composable
fun SyncCard() {
    val ctx = LocalContext.current
    val vk = LocalVk.current
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    val status by PhoneData.status.collectAsStateWithLifecycle()
    val rejected = remember(status.version) { PhoneData.store(ctx).rejected() }
    Card(Modifier.fillMaxWidth(), shape = RoundedCornerShape(VkRadius.lg), colors = CardDefaults.cardColors(containerColor = vk.surface), border = BorderStroke(Dp.Hairline, vk.border)) {
        Column(Modifier.padding(VkSpace.s_4), verticalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
            Text("Sync", style = MaterialTheme.typography.labelLarge, color = vk.textMuted)
            Text(
                when {
                    status.running -> "Sending and receiving…"
                    status.pending > 0 -> "${status.pending} change${if (status.pending > 1) "s" else ""} waiting to send"
                    else -> "Everything sent"
                },
                style = MaterialTheme.typography.titleMedium, color = if (status.pending > 0) vk.warning else vk.success,
            )
            Text(
                "Last sync: ${whenText(status.lastOkAt)}" + when (status.route) {
                    "outside" -> ", from outside the office"
                    "office" -> ", on the office Wi-Fi"
                    else -> ""
                },
                style = MaterialTheme.typography.bodySmall, color = vk.textMuted,
            )
            status.lastError?.let { Notice(it, Tone.Warning) }
            OutlinedButton(onClick = { scope.launch { PhoneData.syncOnce(ctx) } }, enabled = !status.running) {
                Icon(Lucide.RefreshCw, contentDescription = null)
                Spacer(Modifier.padding(start = VkSpace.s_1))
                Text("Sync now")
            }
            rejected.forEach { r ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
                    Icon(Lucide.CircleAlert, contentDescription = null, tint = vk.danger)
                    Column(Modifier.weight(1f)) {
                        Text("Not saved: ${r.fields["party_name"]?.jsonPrimitive?.contentOrNull ?: r.entity.replace('_', ' ')}", style = MaterialTheme.typography.bodyMedium, color = vk.text)
                        Text(r.message, style = MaterialTheme.typography.bodySmall, color = vk.textMuted)
                    }
                    TextButton(onClick = { PhoneData.store(ctx).dismissRejected(r.opId); PhoneData.changed(ctx) }) { Text("Dismiss") }
                }
            }
        }
    }
}
