package `in`.vahikosha.android

import android.content.Context
import `in`.vahikosha.core.Endpoint

/** Where this phone's office server is and its device ID there. No secrets are kept here. */
data class SavedLink(val endpoint: Endpoint, val deviceId: String, val workspaceName: String, val status: String, val lastLoginId: String?)

class LinkStore(context: Context) {
    private val prefs = context.getSharedPreferences("vk-link", Context.MODE_PRIVATE)

    fun load(): SavedLink? {
        val url = prefs.getString("base_url", null) ?: return null
        return SavedLink(
            Endpoint(url, prefs.getString("cert_sha256", null)),
            prefs.getString("device_id", null) ?: return null,
            prefs.getString("workspace_name", "") ?: "",
            prefs.getString("status", "pending") ?: "pending",
            prefs.getString("last_login_id", null),
        )
    }

    fun save(l: SavedLink) {
        prefs.edit()
            .putString("base_url", l.endpoint.baseUrl)
            .putString("cert_sha256", l.endpoint.certSha256)
            .putString("device_id", l.deviceId)
            .putString("workspace_name", l.workspaceName)
            .putString("status", l.status)
            .putString("last_login_id", l.lastLoginId)
            .apply()
    }

    fun forget() = prefs.edit().clear().apply()
}
