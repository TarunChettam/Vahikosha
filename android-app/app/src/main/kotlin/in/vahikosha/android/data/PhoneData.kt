package `in`.vahikosha.android.data

import android.content.Context
import `in`.vahikosha.android.KeystoreSigner
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.io.File
import java.util.concurrent.TimeUnit
import `in`.vahikosha.core.HttpSyncApi
import `in`.vahikosha.core.PendingFile
import `in`.vahikosha.core.SyncEngine
import `in`.vahikosha.core.VisitNotes
import `in`.vahikosha.core.VkError
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

data class SyncStatus(
    val running: Boolean = false,
    val lastOkAt: Long? = null,
    val lastError: String? = null,
    val pending: Int = 0,
    val needsSignIn: Boolean = false,
    /** "office" (office Wi-Fi) or "outside" (through the relay), for the last sync that reached the office. */
    val route: String? = null,
    /** Bumped after each sync so screens re-read the local copy. */
    val version: Int = 0,
)

/** One per app: the encrypted local copy, the visit-note actions and the sync runner. */
object PhoneData {
    @Volatile private var store: CipherStore? = null
    private val lock = Mutex()
    private val _status = MutableStateFlow(SyncStatus())
    val status: StateFlow<SyncStatus> = _status

    fun store(context: Context): CipherStore = store ?: synchronized(this) {
        store ?: CipherStore(context.applicationContext, SecretBox(context).databasePassphrase()).also {
            store = it
            _status.value = _status.value.copy(pending = it.pendingCount(), lastOkAt = it.meta("last_ok")?.toLongOrNull())
        }
    }

    fun notes(context: Context) = VisitNotes(store(context))

    /** Save a photo privately and queue it; returns the file ID for the visit note. */
    fun queuePhoto(context: Context, jpeg: ByteArray): String {
        val s = store(context)
        val id = java.util.UUID.randomUUID().toString()
        File(s.photoDir, id).writeBytes(jpeg)
        val sha = java.security.MessageDigest.getInstance("SHA-256").digest(jpeg).joinToString("") { "%02x".format(it) }
        s.addFile(PendingFile(id, sha, jpeg.size.toLong(), "image/jpeg"))
        return id
    }

    fun changed(context: Context) {
        _status.value = _status.value.copy(pending = store(context).pendingCount(), version = _status.value.version + 1)
        SyncScheduler.now(context)
    }

    /** Run one sync round. Safe to call from the worker and from "Sync now" at the same time. */
    suspend fun syncOnce(context: Context): Result<Unit> = lock.withLock {
        val s = store(context)
        val session = Session(context)
        val reach = session.reach(KeystoreSigner(context))
        val ws = session.workspaceId
        if (reach == null || ws == null) {
            _status.value = _status.value.copy(needsSignIn = true, pending = s.pendingCount())
            return Result.failure(IllegalStateException("sign in needed"))
        }
        _status.value = _status.value.copy(running = true, lastError = null)
        val out = withContext(Dispatchers.IO) {
            runCatching {
                val api = reach.pick()
                // On the office Wi-Fi, fetch or renew the certificate for coming in from outside.
                if (reach.route == "office") {
                    val c = session.certificate()
                    if (c == null || System.currentTimeMillis() > c.renewAfter || c.outsideUrl == null) {
                        runCatching { api.deviceCertificate() }.onSuccess { session.saveCertificate(it) }
                    }
                }
                SyncEngine(s, HttpSyncApi(api, ws)).syncOnce()
            }
        }
        val now = System.currentTimeMillis()
        out.onSuccess { s.setMeta("last_ok", now.toString()) }
        val err = out.exceptionOrNull()
        _status.value = _status.value.copy(
            running = false,
            lastOkAt = if (out.isSuccess) now else _status.value.lastOkAt,
            lastError = when (err) {
                null -> null
                is VkError.Network -> "Office server not reachable. Your work is safe on this phone."
                is VkError.Api -> if (err.status == 401) "Sign in again to send your work." else err.message
                else -> err.message
            },
            needsSignIn = (err as? VkError.Api)?.status == 401,
            route = if (out.isSuccess) reach.route else _status.value.route,
            pending = s.pendingCount(),
            version = _status.value.version + 1,
        )
        return out.map { }
    }
}

class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val r = PhoneData.syncOnce(applicationContext)
        return when {
            r.isSuccess -> Result.success()
            PhoneData.status.value.needsSignIn -> Result.failure()
            else -> Result.retry()
        }
    }
}

object SyncScheduler {
    private val online = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()

    /** Every 15 minutes while signed in (the shortest Android allows), whenever there is a network. */
    fun periodic(context: Context) {
        val req = PeriodicWorkRequestBuilder<SyncWorker>(15, TimeUnit.MINUTES)
            .setConstraints(online)
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
            .build()
        WorkManager.getInstance(context).enqueueUniquePeriodicWork("vk-sync", ExistingPeriodicWorkPolicy.KEEP, req)
    }

    /** Soon after a change: as soon as there is a network. */
    fun now(context: Context) {
        val req = OneTimeWorkRequestBuilder<SyncWorker>()
            .setConstraints(online)
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork("vk-sync-now", ExistingWorkPolicy.REPLACE, req)
    }

    fun stop(context: Context) {
        WorkManager.getInstance(context).cancelUniqueWork("vk-sync")
        WorkManager.getInstance(context).cancelUniqueWork("vk-sync-now")
    }
}
