package `in`.vahikosha.android.data

import android.content.Context
import `in`.vahikosha.core.LocalApi
import `in`.vahikosha.android.LinkStore

/**
 * The signed-in session, kept sealed so background sync can run after the app is closed.
 * The server decides how long a session lasts; when it ends, sync asks the person to sign in.
 */
class Session(context: Context) {
    private val box = SecretBox(context)
    private val links = LinkStore(context)

    fun save(token: String, workspaceId: String, expiresAt: Long) {
        box.put("token", token.toByteArray())
        box.put("workspace", workspaceId.toByteArray())
        box.put("expires", expiresAt.toString().toByteArray())
    }

    fun clear() {
        box.put("token", null); box.put("workspace", null); box.put("expires", null)
    }

    val workspaceId: String? get() = box.get("workspace")?.decodeToString()

    /** An API client signed in with the saved session, or null when sign-in is needed. */
    fun api(): LocalApi? {
        val link = links.load() ?: return null
        val token = box.get("token")?.decodeToString() ?: return null
        val expires = box.get("expires")?.decodeToString()?.toLongOrNull() ?: 0
        if (expires in 1 until System.currentTimeMillis()) return null
        return LocalApi(link.endpoint).also { it.token = token }
    }
}
