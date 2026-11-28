package `in`.vahikosha.android

import android.app.Application
import android.os.Build
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import `in`.vahikosha.core.Endpoint
import `in`.vahikosha.core.Fingerprint
import `in`.vahikosha.android.data.PhoneData
import `in`.vahikosha.android.data.Session
import `in`.vahikosha.android.data.SyncScheduler
import `in`.vahikosha.core.LocalApi
import `in`.vahikosha.core.LoginOutcome
import `in`.vahikosha.core.PairingQr
import `in`.vahikosha.core.VkError
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

sealed interface Screen {
    data object Pair : Screen
    data object Waiting : Screen
    data object SignIn : Screen
    data class Home(val userName: String, val workspace: String) : Screen
}

data class UiState(
    val screen: Screen,
    val deviceShortId: String,
    val link: SavedLink?,
    val busy: Boolean = false,
    val error: String? = null,
    val needAppCode: Boolean = false,
    val online: Boolean = true,
)

class AppViewModel(app: Application) : AndroidViewModel(app) {
    private val signer = KeystoreSigner(app)
    private val links = LinkStore(app)
    private var api: LocalApi? = null

    private val _state = MutableStateFlow(
        links.load().let { l ->
            UiState(
                screen = when {
                    l == null -> Screen.Pair
                    l.status == "pending" -> Screen.Waiting
                    else -> Screen.SignIn
                },
                deviceShortId = signer.shortId(),
                link = l,
            )
        },
    )
    val state: StateFlow<UiState> = _state

    init {
        // Offline banner: check the office server every 20 seconds while a link exists.
        viewModelScope.launch {
            while (isActive) {
                val l = _state.value.link
                if (l != null) {
                    val ok = withContext(Dispatchers.IO) { runCatching { LocalApi(l.endpoint).health() }.isSuccess }
                    _state.value = _state.value.copy(online = ok)
                }
                delay(20_000)
            }
        }
    }

    private fun message(e: Throwable): String = when (e) {
        is VkError.CertificateMismatch -> e.message!!
        is VkError.Network -> "Cannot reach the office server. Check you are on the office Wi-Fi or connected to the internet."
        is VkError.Api -> when (e.code) {
            "invalid_credentials" -> "The user ID or password is wrong."
            "locked" -> "Too many wrong attempts. Wait 15 minutes, or ask your Owner."
            "invalid_pairing_code" -> "That pairing code is wrong, used or expired. Ask for a new one."
            "device_revoked" -> "Access from this phone has been removed by your Owner."
            "device_not_recognised" -> "The office server does not recognise this phone. Pair it again."
            "app_code_invalid" -> "That app code is wrong or already used. Wait for the next code."
            else -> e.message ?: "The server refused the request."
        }
        else -> e.message ?: "Something went wrong."
    }

    private fun run(block: suspend () -> Unit) {
        _state.value = _state.value.copy(busy = true, error = null)
        viewModelScope.launch {
            try {
                block()
            } catch (e: Throwable) {
                _state.value = _state.value.copy(error = message(e))
            } finally {
                _state.value = _state.value.copy(busy = false)
            }
        }
    }

    /** Pair using the QR text, or details typed by hand. Tries each address in the QR in turn. */
    fun pair(qrText: String?, host: String, fingerprint: String, code: String, phoneName: String) = run {
        val qr = qrText?.takeIf { it.isNotBlank() }?.let {
            PairingQr.parse(it) ?: throw IllegalArgumentException("That is not a Vahikosha pairing code.")
        }
        val typedHost = host.trim()
        val hostPart = typedHost.substringBefore(':')
        val port = typedHost.substringAfter(':', "").toIntOrNull() ?: qr?.port ?: 8471
        val hosts = (listOf(hostPart).filter { it.isNotEmpty() } + (qr?.hosts ?: emptyList())).distinct()
        if (hosts.isEmpty()) throw IllegalArgumentException("Enter the office PC's address.")
        val pin = Fingerprint.normalise(fingerprint) ?: qr?.cert_sha256
            ?: throw IllegalArgumentException("Enter the security check number from the Owner's screen.")
        val pairingCode = code.ifBlank { qr?.code ?: "" }
        if (pairingCode.count { it.isLetterOrDigit() } != 10) throw IllegalArgumentException("The pairing code has 10 letters and digits.")
        var lastError: Throwable? = null
        for (h in hosts) {
            val ep = Endpoint.lan(h, port, pin)
            try {
                val out = withContext(Dispatchers.IO) {
                    val a = LocalApi(ep)
                    a.health()
                    a.pair(signer, pairingCode, phoneName, "Android ${Build.VERSION.RELEASE}")
                }
                val l = SavedLink(ep, out.device_id, out.workspace_name, out.status, null)
                links.save(l)
                _state.value = _state.value.copy(link = l, screen = Screen.Waiting)
                return@run
            } catch (e: VkError.Network) {
                lastError = e
            }
        }
        throw lastError ?: IllegalStateException("No address worked.")
    }

    fun signIn(loginId: String, password: String, appCode: String?) = run {
        val l = _state.value.link ?: return@run
        val a = LocalApi(l.endpoint)
        val outcome: LoginOutcome
        try {
            outcome = withContext(Dispatchers.IO) { a.login(signer, l.deviceId, loginId, password, appCode) }
        } catch (e: VkError.Api) {
            when (e.code) {
                "device_pending" -> { _state.value = _state.value.copy(screen = Screen.Waiting); return@run }
                "app_code_required" -> { _state.value = _state.value.copy(needAppCode = true); return@run }
                else -> throw e
            }
        }
        api = a
        val me = withContext(Dispatchers.IO) { a.call("GET", "/me") }
        val name = me.jsonObject["user"]?.jsonObject?.get("display_name")?.jsonPrimitive?.content ?: loginId
        // Keep the session sealed on the phone so sync can run in the background.
        val wsId = me.jsonObject["workspaces"]?.jsonArray?.firstOrNull()?.jsonObject?.get("id")?.jsonPrimitive?.content
        if (wsId != null && a.token != null) {
            Session(getApplication()).save(a.token!!, wsId, outcome.expires_at)
            // The certificate for coming in from outside; sync retries this if it fails now.
            withContext(Dispatchers.IO) { runCatching { a.deviceCertificate() } }
                .onSuccess { Session(getApplication()).saveCertificate(it) }
            PhoneData.store(getApplication())
            SyncScheduler.periodic(getApplication())
            SyncScheduler.now(getApplication())
        }
        val linkNow = l.copy(status = "active", lastLoginId = loginId.trim().lowercase())
        links.save(linkNow)
        _state.value = _state.value.copy(link = linkNow, needAppCode = false, screen = Screen.Home(name, l.workspaceName))
    }

    fun approvedTrySignIn() { _state.value = _state.value.copy(screen = Screen.SignIn, error = null) }

    fun signOut() = run {
        withContext(Dispatchers.IO) { runCatching { api?.logout() } }
        // Unsent work stays on the phone and goes at the next sign-in.
        Session(getApplication()).clear()
        SyncScheduler.stop(getApplication())
        api = null
        _state.value = _state.value.copy(screen = Screen.SignIn)
    }

    fun forget() {
        Session(getApplication()).clear()
        Session(getApplication()).forgetCertificate()
        SyncScheduler.stop(getApplication())
        links.forget()
        api = null
        _state.value = _state.value.copy(link = null, screen = Screen.Pair, error = null)
    }

    fun clearError() { _state.value = _state.value.copy(error = null) }
}
