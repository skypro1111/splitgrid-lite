package dev.splitgrid.remote.state

import android.content.Context
import org.json.JSONObject
import uniffi.sg_remote_core.MuteSet
import uniffi.sg_remote_core.defaultRelayUrl
import uniffi.sg_remote_core.muteSetDecode
import uniffi.sg_remote_core.muteSetEncode

data class AppSettingsData(
    val relayUrl: String = defaultRelayUrl(),
    val devMode: Boolean = false,
    val notifyEnabled: Boolean = true,
    val relayPushes: Boolean = false,
    val sshFontSizeSp: Float = 13f,
    val agentCommands: Map<String, String> = emptyMap(),
)

interface SettingsStore {
    fun loadSettings(): AppSettingsData
    fun saveSettings(settings: AppSettingsData)
    fun loadMutes(): MuteSet
    fun saveMutes(mutes: MuteSet)
}

class InMemorySettingsStore(
    private var settings: AppSettingsData = AppSettingsData(),
    private var mutes: MuteSet = MuteSet(all = false, workspaces = emptyList(), sessions = emptyList()),
) : SettingsStore {
    override fun loadSettings(): AppSettingsData = settings
    override fun saveSettings(settings: AppSettingsData) { this.settings = settings }
    override fun loadMutes(): MuteSet = mutes
    override fun saveMutes(mutes: MuteSet) { this.mutes = mutes }
}

class PrefsSettingsStore(context: Context) : SettingsStore {
    private val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun loadSettings(): AppSettingsData {
        val relayUrl = prefs.getString(KEY_RELAY_URL, null)?.takeIf { it.isNotBlank() } ?: defaultRelayUrl()
        val devMode = prefs.getBoolean(KEY_DEV_MODE, false)
        val notify = prefs.getBoolean(KEY_NOTIFY, true)
        val relayPushes = prefs.getBoolean(KEY_RELAY_PUSHES, false)
        val sshFont = prefs.getFloat(KEY_SSH_FONT, 13f).coerceIn(8f, 24f)
        val cmdsJson = prefs.getString(KEY_AGENT_CMDS, null)
        val cmds = mutableMapOf<String, String>()
        if (!cmdsJson.isNullOrBlank()) {
            runCatching {
                val obj = JSONObject(cmdsJson)
                obj.keys().forEach { k ->
                    val v = obj.optString(k)
                    if (v.isNotBlank()) cmds[k] = v
                }
            }
        }
        return AppSettingsData(
            relayUrl = relayUrl,
            devMode = devMode,
            notifyEnabled = notify,
            relayPushes = relayPushes,
            sshFontSizeSp = sshFont,
            agentCommands = cmds,
        )
    }

    override fun saveSettings(settings: AppSettingsData) {
        val cmdsObj = JSONObject()
        settings.agentCommands.forEach { (k, v) -> cmdsObj.put(k, v) }
        prefs.edit()
            .putString(KEY_RELAY_URL, settings.relayUrl)
            .putBoolean(KEY_DEV_MODE, settings.devMode)
            .putBoolean(KEY_NOTIFY, settings.notifyEnabled)
            .putBoolean(KEY_RELAY_PUSHES, settings.relayPushes)
            .putFloat(KEY_SSH_FONT, settings.sshFontSizeSp)
            .putString(KEY_AGENT_CMDS, cmdsObj.toString())
            .apply()
    }

    override fun loadMutes(): MuteSet {
        val raw = prefs.getString(KEY_MUTES, null) ?: return MuteSet(all = false, workspaces = emptyList(), sessions = emptyList())
        return muteSetDecode(raw) ?: MuteSet(all = false, workspaces = emptyList(), sessions = emptyList())
    }

    override fun saveMutes(mutes: MuteSet) {
        prefs.edit().putString(KEY_MUTES, muteSetEncode(mutes)).apply()
    }

    companion object {
        private const val PREFS_NAME = "sg_settings_v1"
        private const val KEY_RELAY_URL = "relay_url"
        private const val KEY_DEV_MODE = "dev_mode"
        private const val KEY_NOTIFY = "notify_enabled"
        private const val KEY_RELAY_PUSHES = "relay_pushes"
        private const val KEY_SSH_FONT = "ssh_font_size"
        private const val KEY_AGENT_CMDS = "agent_commands"
        private const val KEY_MUTES = "mutes_json"
    }
}
