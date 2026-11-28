package `in`.vahikosha.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import com.composables.icons.lucide.ClipboardList
import com.composables.icons.lucide.Ellipsis
import com.composables.icons.lucide.House
import com.composables.icons.lucide.LogOut
import com.composables.icons.lucide.Lucide
import com.composables.icons.lucide.Package
import com.composables.icons.lucide.Users
import com.composables.icons.lucide.WifiOff
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import com.vahikosha.design.VkRadius
import com.vahikosha.design.VkSpace
import `in`.vahikosha.android.Screen
import `in`.vahikosha.android.UiState
import `in`.vahikosha.core.PairingQr

@Composable
fun PairScreen(s: UiState, onPair: (qr: String?, host: String, fp: String, code: String, name: String) -> Unit) {
    val ctx = LocalContext.current
    var qrText by rememberSaveable { mutableStateOf<String?>(null) }
    var host by rememberSaveable { mutableStateOf("") }
    var fp by rememberSaveable { mutableStateOf("") }
    var code by rememberSaveable { mutableStateOf("") }
    var name by rememberSaveable { mutableStateOf(android.os.Build.MODEL ?: "My phone") }
    var manual by rememberSaveable { mutableStateOf(false) }
    var scanError by remember { mutableStateOf<String?>(null) }

    fun scan() {
        val opts = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
        GmsBarcodeScanning.getClient(ctx, opts).startScan()
            .addOnSuccessListener { b ->
                val raw = b.rawValue
                val qr = raw?.let { PairingQr.parse(it) }
                if (qr == null) scanError = "That QR code is not a Vahikosha pairing code."
                else { qrText = raw; code = qr.code; fp = qr.cert_sha256; scanError = null; onPair(raw, "", "", "", name) }
            }
            .addOnFailureListener { scanError = "The scanner could not start. Enter the details by hand instead." }
    }

    Page {
        Heading("Connect this phone", "Your Owner or Administrator opens Administration › Devices › Pair a device on the office PC.")
        s.error?.let { Notice(it, Tone.Danger) }
        scanError?.let { Notice(it, Tone.Warning) }
        Field("Name for this phone", name, { name = it })
        if (!manual) {
            PrimaryButton("Scan the pairing QR code", s.busy) { scan() }
            TextButton(onClick = { manual = true }) { Text("Enter the details by hand") }
        } else {
            Field("Office PC address", host, { host = it }, hint = "For example 192.168.1.20")
            Field("Security check number", fp, { fp = it }, hint = "64 letters and digits shown on the Owner's screen")
            Field("Pairing code", code, { code = it.uppercase() }, hint = "10 letters and digits. Works once, for 10 minutes.")
            PrimaryButton("Connect", s.busy) { onPair(qrText, host, fp, code, name) }
            TextButton(onClick = { manual = false }) { Text("Scan a QR code instead") }
        }
        Text("This phone's device number is ${s.deviceShortId}. Your Owner checks it before approving.", color = LocalVk.current.textMuted)
    }
}

@Composable
fun WaitingScreen(s: UiState, onCheck: () -> Unit, onForget: () -> Unit) {
    Page {
        Heading("Waiting for approval", "Your Owner must approve this phone before you can sign in.")
        Notice("Ask your Owner to open Administration › Devices on the office PC and approve “${s.deviceShortId}”.", Tone.Info)
        s.link?.let { Text("Business: ${it.workspaceName}", color = LocalVk.current.textMuted) }
        PrimaryButton("I have been approved, sign in", s.busy, onCheck)
        TextButton(onClick = onForget) { Text("Start again") }
    }
}

@Composable
fun SignInScreen(s: UiState, onSignIn: (String, String, String?) -> Unit, onForget: () -> Unit) {
    var loginId by rememberSaveable { mutableStateOf(s.link?.lastLoginId ?: "") }
    var password by remember { mutableStateOf("") }
    var appCode by remember { mutableStateOf("") }
    Page {
        Heading("Sign in", s.link?.workspaceName?.let { "to $it" })
        if (!s.online) Notice("The office server cannot be reached right now.", Tone.Warning)
        s.error?.let { Notice(it, Tone.Danger) }
        Field("User ID", loginId, { loginId = it })
        Field("Password", password, { password = it }, password = true)
        if (s.needAppCode) Field("App code", appCode, { appCode = it.filter(Char::isDigit).take(6) }, hint = "6 digits from your authenticator app", numeric = true)
        PrimaryButton("Sign in", s.busy) { onSignIn(loginId, password, appCode.ifBlank { null }) }
        TextButton(onClick = onForget) { Text("Use a different office server") }
    }
}

private data class Tab(val label: String, val icon: ImageVector, val phase: Int)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(s: UiState, home: Screen.Home, onSignOut: () -> Unit) {
    val vk = LocalVk.current
    val tabs = listOf(
        Tab("Home", Lucide.House, 1), Tab("Parties", Lucide.Users, 2), Tab("Visits", Lucide.ClipboardList, 2),
        Tab("Stock", Lucide.Package, 2), Tab("More", Lucide.Ellipsis, 1),
    )
    var current by rememberSaveable { mutableStateOf(0) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Column { Text(home.workspace, style = MaterialTheme.typography.titleMedium); Text(home.userName, style = MaterialTheme.typography.bodySmall) } },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = vk.sidebar, titleContentColor = vk.onSidebar, actionIconContentColor = vk.onSidebar),
                actions = { IconButton(onClick = onSignOut) { Icon(Lucide.LogOut, contentDescription = "Sign out") } },
            )
        },
        bottomBar = {
            NavigationBar(containerColor = vk.surface) {
                tabs.forEachIndexed { i, t ->
                    NavigationBarItem(selected = i == current, onClick = { current = i }, icon = { Icon(t.icon, contentDescription = null) }, label = { Text(t.label) })
                }
            }
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().background(vk.background).padding(pad)) {
            if (!s.online) {
                Row(
                    Modifier.fillMaxWidth().background(vk.warningSurface).padding(horizontal = VkSpace.s_4, vertical = VkSpace.s_2),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(VkSpace.s_2),
                ) {
                    Icon(Lucide.WifiOff, contentDescription = null, tint = vk.warning)
                    Text("Offline. Your work is kept on this phone and sent when the office server is back.", style = MaterialTheme.typography.bodyMedium, color = vk.text)
                }
            }
            val t = tabs[current]
            Column(Modifier.padding(VkSpace.s_4), verticalArrangement = Arrangement.spacedBy(VkSpace.s_3)) {
                Text(t.label, style = MaterialTheme.typography.headlineMedium, color = vk.text, modifier = Modifier.semantics { heading() })
                when {
                    current == 0 -> {
                        StatusCard("Office server", if (s.online) "Connected" else "Not reachable", if (s.online) Tone.Success else Tone.Warning)
                        SyncCard()
                    }
                    current == 1 -> PartiesTab()
                    current == 2 -> VisitsTab()
                    current == 3 -> StockTab()
                    current == 4 -> {
                        StatusCard("Signed in as", home.userName, Tone.Info)
                        StatusCard("This phone", s.deviceShortId, Tone.Info, mono = true)
                    }
                }
            }
        }
    }
}

@Composable
private fun StatusCard(title: String, value: String, tone: Tone, mono: Boolean = false) {
    val vk = LocalVk.current
    val color = when (tone) { Tone.Success -> vk.success; Tone.Warning -> vk.warning; Tone.Danger -> vk.danger; Tone.Info -> vk.text }
    Card(
        Modifier.fillMaxWidth(), shape = RoundedCornerShape(VkRadius.lg),
        colors = CardDefaults.cardColors(containerColor = vk.surface),
        border = androidx.compose.foundation.BorderStroke(androidx.compose.ui.unit.Dp.Hairline, vk.border),
    ) {
        Box(Modifier.padding(VkSpace.s_4)) {
            Column(verticalArrangement = Arrangement.spacedBy(VkSpace.s_1)) {
                Text(title, style = MaterialTheme.typography.labelLarge, color = vk.textMuted)
                Text(value, style = MaterialTheme.typography.titleMedium, color = color, fontFamily = if (mono) FontFamily.Monospace else null)
            }
        }
    }
}
