package dev.splitgrid.remote.state

import android.app.Application
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.splitgrid.remote.auth.AccessTokenResult
import dev.splitgrid.remote.auth.AuthManager
import dev.splitgrid.remote.auth.KeystoreTokenStore
import dev.splitgrid.remote.auth.PrefsPkceStore
import dev.splitgrid.remote.net.DownloadOutcome
import dev.splitgrid.remote.net.FileTransferClient
import dev.splitgrid.remote.net.PushCallResult
import dev.splitgrid.remote.net.PushClient
import dev.splitgrid.remote.net.RelayClient
import dev.splitgrid.remote.push.AlertDeepLink
import dev.splitgrid.remote.push.NotificationHelper
import dev.splitgrid.remote.push.PushTokenBus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import uniffi.sg_remote_core.Answer
import uniffi.sg_remote_core.Attachment
import uniffi.sg_remote_core.AttachmentKind
import uniffi.sg_remote_core.AuthUser
import uniffi.sg_remote_core.BrowserAction
import uniffi.sg_remote_core.BrowserFrame
import uniffi.sg_remote_core.BrowserPane
import uniffi.sg_remote_core.CmdBody
import uniffi.sg_remote_core.CmdState
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.DeviceNode
import uniffi.sg_remote_core.EnvNode
import uniffi.sg_remote_core.FrameResult
import uniffi.sg_remote_core.ItemFile
import uniffi.sg_remote_core.MuteSet
import uniffi.sg_remote_core.NativePushInfo
import uniffi.sg_remote_core.Pending
import uniffi.sg_remote_core.ProducerState
import uniffi.sg_remote_core.PushPlatform
import uniffi.sg_remote_core.PushRoute
import uniffi.sg_remote_core.RecentSession
import uniffi.sg_remote_core.RecentWorkspace
import uniffi.sg_remote_core.RelayTarget
import uniffi.sg_remote_core.RelayUrlException
import uniffi.sg_remote_core.SaveDebounce
import uniffi.sg_remote_core.Selection
import uniffi.sg_remote_core.SentPrompt
import uniffi.sg_remote_core.Session
import uniffi.sg_remote_core.SessionAlert
import uniffi.sg_remote_core.SpawnStatus
import uniffi.sg_remote_core.SshPane
import uniffi.sg_remote_core.TermDataEvent
import uniffi.sg_remote_core.TrackedCmd
import uniffi.sg_remote_core.TrackedCmdPhase
import uniffi.sg_remote_core.ViewStore
import uniffi.sg_remote_core.ViewerMsg
import uniffi.sg_remote_core.agentLabel
import uniffi.sg_remote_core.attachmentPrompt
import uniffi.sg_remote_core.cleanAgentCommands
import uniffi.sg_remote_core.cmdBodyAction
import uniffi.sg_remote_core.itemKey
import uniffi.sg_remote_core.muteSetIsSessionMuted
import uniffi.sg_remote_core.muteSetSessionMuted
import uniffi.sg_remote_core.muteSetSetAll
import uniffi.sg_remote_core.muteSetSetSession
import uniffi.sg_remote_core.muteSetSetWorkspace
import uniffi.sg_remote_core.muteSetWorkspaceMuted
import uniffi.sg_remote_core.relayTarget
import uniffi.sg_remote_core.saveDebounceChanged
import uniffi.sg_remote_core.saveDebounceDeadline
import uniffi.sg_remote_core.saveDebounceNew
import uniffi.sg_remote_core.saveDebounceSaved
import uniffi.sg_remote_core.sentPromptNew
import uniffi.sg_remote_core.uploadExtForName
import uniffi.sg_remote_core.uploadOriginKey
import uniffi.sg_remote_core.viewerMsgCommand
import java.io.File
import java.io.FileOutputStream
import java.util.UUID
import java.util.concurrent.TimeUnit

sealed class AuthPhase {
    data object Loading : AuthPhase()
    data object SignedOut : AuthPhase()
    data class SignedIn(val user: AuthUser?) : AuthPhase()
    data object Dev : AuthPhase()
}

sealed class FileDownloadPhase {
    data class Loading(val progress: Double?) : FileDownloadPhase()
    data class Ready(val file: File, val itemFile: ItemFile) : FileDownloadPhase()
    data class Failed(val message: String) : FileDownloadPhase()
}

data class PushUiState(
    val nativeInfo: NativePushInfo? = null,
    val route: PushRoute? = null,
    val fcmToken: String? = null,
    val registeredToken: String? = null,
    val problem: String? = null,
)

data class AppUiState(
    val authPhase: AuthPhase = AuthPhase.Loading,
    val connStatus: ConnStatus = ConnStatus.CONNECTING,
    val connectionProblem: String? = null,
    val loginError: String? = null,
    val settingsError: String? = null,
    val signingIn: Boolean = false,
    val devices: List<DeviceNode> = emptyList(),
    val recentSessions: List<RecentSession> = emptyList(),
    val recentWorkspaces: List<RecentWorkspace> = emptyList(),
    val producers: Map<String, ProducerState> = emptyMap(),
    val outdatedProducers: List<ProducerState> = emptyList(),
    val outdatedBannerDismissed: Boolean = false,
    val totalWaiting: Int = 0,
    val settings: AppSettingsData = AppSettingsData(),
    val mutes: MuteSet = MuteSet(all = false, workspaces = emptyList(), sessions = emptyList()),
    val push: PushUiState = PushUiState(),
    val muteError: String? = null,
    val activeSelection: Selection? = null,
    val sentPrompts: Map<String, SentPrompt> = emptyMap(),
    val lastCmdBySession: Map<String, String> = emptyMap(),
    val spawnLaunchers: Map<String, String> = emptyMap(),
    val fileDownloads: Map<String, FileDownloadPhase> = emptyMap(),
    val previewFile: FileDownloadPhase.Ready? = null,
    val nowMs: Double = System.currentTimeMillis().toDouble(),
    val stateVersion: Long = 0L,
)

class AppViewModel(application: Application) : AndroidViewModel(application) {
    private val appContext: Context = application.applicationContext

    private val http: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(20, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .writeTimeout(30, TimeUnit.SECONDS)
        .build()

    val viewStore: ViewStore = ViewStore()
    val authManager: AuthManager = AuthManager(
        tokenStore = KeystoreTokenStore(appContext),
        pkceStore = PrefsPkceStore(appContext),
        http = http,
    )
    private val settingsStore: SettingsStore = PrefsSettingsStore(appContext)
    private val cacheStorage: ViewCachePersistence = CacheStorage(appContext.filesDir)

    private val tokenProviderForTarget: suspend (RelayTarget, Boolean) -> AccessTokenResult = { tgt, force ->
        when (tgt) {
            is RelayTarget.Dev -> AccessTokenResult.Ok("dev")
            is RelayTarget.Authenticated -> authManager.accessToken(forceRefresh = force)
        }
    }

    val fileTransferClient = FileTransferClient(http, tokenProviderForTarget)
    val pushClient = PushClient(http, tokenProviderForTarget)

    @Volatile
    private var currentTarget: RelayTarget? = null
    @Volatile
    private var cacheOrigin: String? = null
    private var cacheEpoch = 0
    private var saveDebounce: SaveDebounce = saveDebounceNew(5.0, 60.0)
    private var cacheSaveJob: Job? = null

    private var relayClient: RelayClient? = null
    private var connectionGen = 0
    private var cmdSeq = 0
    private var appForeground = true

    val uploadManager = UploadManager(
        scope = viewModelScope,
        transferClient = fileTransferClient,
        targetProvider = { currentTarget },
        originProvider = { cacheOrigin },
    )

    private val _uiState = MutableStateFlow(AppUiState())
    val uiState: StateFlow<AppUiState> = _uiState.asStateFlow()

    val attachmentsByKey: StateFlow<Map<String, List<Attachment>>> = uploadManager.attachmentsByKey

    private val _termDataEvents = MutableSharedFlow<TermDataEvent>(extraBufferCapacity = 256)
    val termDataEvents: SharedFlow<TermDataEvent> = _termDataEvents.asSharedFlow()

    private val _browserFrameEvents = MutableSharedFlow<BrowserFrame>(extraBufferCapacity = 8)
    val browserFrameEvents: SharedFlow<BrowserFrame> = _browserFrameEvents.asSharedFlow()

    private val _navigationEvents = MutableSharedFlow<Selection>(extraBufferCapacity = 16)
    val navigationEvents: SharedFlow<Selection> = _navigationEvents.asSharedFlow()

    private var pendingDeepLink: AlertDeepLink? = null
    private var pendingDeepLinkUntilMs: Long = 0L

    private val downloadJobs = mutableMapOf<String, Job>()

    init {
        NotificationHelper.ensureChannel(appContext)
        val initialSettings = settingsStore.loadSettings()
        val initialMutes = settingsStore.loadMutes()
        viewStore.setMutes(initialMutes)
        _uiState.update {
            it.copy(settings = initialSettings, mutes = initialMutes)
        }

        // Observe FCM tokens from FirebaseMessagingService / PushTokenBus.
        viewModelScope.launch {
            PushTokenBus.token.collect { tok ->
                _uiState.update { it.copy(push = it.push.copy(fcmToken = tok)) }
                if (!tok.isNullOrBlank()) {
                    syncPushDevice()
                }
            }
        }
        viewModelScope.launch {
            PushTokenBus.statusNote.collect { note ->
                if (!note.isNullOrBlank()) {
                    _uiState.update { it.copy(push = it.push.copy(problem = note)) }
                }
            }
        }

        // Periodic tick for relative timestamps, spawn timeouts, and command timeouts.
        viewModelScope.launch {
            while (isActive) {
                delay(5_000L)
                tick()
            }
        }

        viewModelScope.launch {
            reconfigure()
        }
    }

    // ── Lifecycle & Reconfiguration ──────────────────────────────────────────

    fun onForegroundChanged(foreground: Boolean) {
        appForeground = foreground
        relayClient?.setForeground(foreground)
        if (!foreground) {
            viewModelScope.launch { saveCacheNow() }
        } else {
            _uiState.update { it.copy(nowMs = System.currentTimeMillis().toDouble()) }
            relayClient?.resume()
            viewModelScope.launch { syncPushDevice() }
        }
    }

    fun reconfigure() {
        viewModelScope.launch {
            saveCacheNow()
            cacheOrigin = null
            relayClient?.stop()
            relayClient = null
            currentTarget = null
            connectionGen++
            val gen = connectionGen
            viewStore.clear()
            viewStore.setMutes(_uiState.value.mutes)
            _uiState.update {
                it.copy(
                    connectionProblem = null,
                    settingsError = null,
                    push = it.push.copy(nativeInfo = null, route = null, registeredToken = null),
                )
            }

            val settings = _uiState.value.settings
            val target = try {
                relayTarget(settings.relayUrl, settings.devMode)
            } catch (e: RelayUrlException) {
                val signedIn = authManager.isSignedIn()
                uploadManager.clearAll()
                val msg = when (e) {
                    is RelayUrlException.Invalid -> "Enter the relay's address, like https://stream.splitgrid.dev."
                    is RelayUrlException.Insecure -> "The relay must use https. Plain http is allowed only for localhost in dev mode."
                }
                _uiState.update {
                    it.copy(
                        settingsError = msg,
                        authPhase = if (signedIn) AuthPhase.SignedIn(authManager.currentUser()) else AuthPhase.SignedOut,
                    )
                }
                publishStoreSnapshot()
                return@launch
            }

            val authPhase = when (target) {
                is RelayTarget.Dev -> AuthPhase.Dev
                is RelayTarget.Authenticated -> {
                    if (!authManager.isSignedIn()) {
                        clearCache()
                        uploadManager.clearAll()
                        _uiState.update { it.copy(authPhase = AuthPhase.SignedOut) }
                        publishStoreSnapshot()
                        return@launch
                    }
                    AuthPhase.SignedIn(authManager.currentUser())
                }
            }

            currentTarget = target
            val userId = (authPhase as? AuthPhase.SignedIn)?.user?.id
            val origin = uploadOriginKey(target, userId)
            if (cacheOrigin != origin) {
                uploadManager.clearAll()
            }

            // Restore cached windows & recent transcripts for immediate offline/cold-start display.
            val cachedBytes = cacheStorage.loadBytes()
            if (gen != connectionGen) return@launch
            if (cachedBytes != null) {
                viewStore.restoreCache(cachedBytes, origin, System.currentTimeMillis().toDouble())
            }
            cacheOrigin = origin
            _uiState.update { it.copy(authPhase = authPhase, loginError = null) }
            publishStoreSnapshot()

            val client = RelayClient(
                scope = viewModelScope,
                baseHttp = http,
                viewStore = viewStore,
                target = target,
                tokenProvider = { force -> authManager.accessToken(forceRefresh = force) },
                onStatusChanged = { status, problem ->
                    if (gen != connectionGen) return@RelayClient
                    handleStatusChange(status, problem)
                },
                onFrameApplied = { frame ->
                    if (gen != connectionGen) return@RelayClient
                    handleFrameResult(frame)
                },
            )
            relayClient = client
            client.setForeground(appForeground)
            client.start()
        }
    }

    private fun handleStatusChange(status: ConnStatus, problem: String?) {
        if (status == ConnStatus.SIGNED_OUT) {
            authManager.signOut()
            PushTokenBus.deleteToken(appContext)
            uploadManager.clearAll()
            viewModelScope.launch { clearCache() }
            _uiState.update {
                it.copy(
                    authPhase = AuthPhase.SignedOut,
                    connStatus = status,
                    loginError = problem ?: "Your sign-in ended. Sign in again.",
                    connectionProblem = null,
                )
            }
            publishStoreSnapshot()
            return
        }
        _uiState.update {
            it.copy(
                connStatus = status,
                connectionProblem = if (status == ConnStatus.OPEN) null else problem ?: it.connectionProblem,
            )
        }
        publishStoreSnapshot()
        if (status == ConnStatus.OPEN) {
            requestBacklogIfNeeded(_uiState.value.activeSelection)
            viewModelScope.launch {
                loadPushStatus()
                PushTokenBus.refreshToken(appContext)
                syncPushDevice()
            }
        }
    }

    private fun handleFrameResult(result: FrameResult) {
        result.termData?.let { event ->
            _termDataEvents.tryEmit(event)
            return
        }
        result.browserFrame?.let { frame ->
            _browserFrameEvents.tryEmit(frame)
            return
        }
        result.mutesUpdated?.let { mutes ->
            settingsStore.saveMutes(mutes)
            _uiState.update { it.copy(mutes = mutes) }
            return
        }
        if (result.shouldNotify && result.alert != null) {
            val alertEvent = result.alert!!
            val curSel = _uiState.value.activeSelection
            val settings = _uiState.value.settings
            val isViewing = appForeground && curSel == alertEvent.selection
            if (!isViewing && settings.notifyEnabled && (appForeground || !settings.relayPushes)) {
                postLocalAlert(alertEvent.selection, alertEvent.session, alertEvent.alert)
            }
        }
        publishStoreSnapshot()
        afterStoreChanged()
        scheduleCacheSave()
    }

    private fun postLocalAlert(sel: Selection, session: Session, alert: SessionAlert) {
        val agent = agentLabel(session.agent)
        val lastAssistantText = viewStore.items(sel.producerId, sel.sessionId)
            .lastOrNull { it.kind == "assistant" && !it.text.isNullOrBlank() }
            ?.text
            ?: session.detail.orEmpty()
        val (title, detail) = when (alert) {
            is SessionAlert.Permission -> {
                val what = if (alert.summary.isBlank()) alert.tool else "${alert.tool}: ${alert.summary}"
                "$agent · Permission needed" to what
            }
            is SessionAlert.Question -> {
                val pending = session.pending
                val what = if (pending is Pending.Question && pending.questions.isNotEmpty()) {
                    pending.questions.joinToString("\n\n") { q ->
                        (listOf(q.question) + q.options.mapIndexed { i, o -> "${i + 1}. ${o.label}" }).joinToString("\n")
                    }
                } else {
                    alert.question
                }
                "$agent · Question" to what
            }
            is SessionAlert.Waiting -> "$agent · Waiting for you" to plainAlertText(lastAssistantText)
            is SessionAlert.Finished -> "$agent · Finished" to plainAlertText(lastAssistantText)
        }
        val head = session.title?.trim().orEmpty()
        val rawBody = detail.trim().ifBlank { head }.ifBlank { "$agent session" }
        val body = if (rawBody.length > 400) rawBody.take(399).trimEnd() + "…" else rawBody
        val producer = viewStore.producer(sel.producerId)
        val wsName = producer?.workspaces?.firstOrNull { it.id == session.workspaceId }?.name.orEmpty()
        val subtitle = listOf(producer?.envName.orEmpty(), wsName).filter { it.isNotBlank() }.joinToString(" › ")
        NotificationHelper.showAlert(
            context = appContext,
            title = title,
            subtitle = subtitle.takeIf { it.isNotBlank() },
            body = body,
            producerId = sel.producerId,
            workspaceId = session.workspaceId,
            sessionId = sel.sessionId,
        )
    }

    private fun plainAlertText(md: String): String {
        val trimmed = md.trim()
        if (trimmed.isEmpty()) return ""
        return trimmed.lines()
            .filterNot { it.trimStart().startsWith("```") }
            .joinToString("\n") { line ->
                line.replace(Regex("^#{1,6}\\s+"), "")
                    .replace(Regex("\\*\\*([^*\\n]+)\\*\\*"), "$1")
                    .replace(Regex("`([^`\\n]+)`"), "$1")
            }
            .replace(Regex("\\n{3,}"), "\n\n")
            .trim()
    }

    private fun publishStoreSnapshot() {
        val devices = viewStore.tree()
        val recent = viewStore.recent(60u)
        val recentWorkspaces = viewStore.recentWorkspaces(40u)
        val outdated = viewStore.outdatedProducers()
        val waiting = viewStore.waitingCount()
        val producersMap = viewStore.producers().associateBy { it.producerId }
        val status = viewStore.status()
        _uiState.update { cur ->
            cur.copy(
                connStatus = status,
                devices = devices,
                recentSessions = recent,
                recentWorkspaces = recentWorkspaces,
                producers = producersMap,
                outdatedProducers = outdated,
                totalWaiting = waiting,
                nowMs = System.currentTimeMillis().toDouble(),
                stateVersion = cur.stateVersion + 1,
            )
        }
    }

    private fun afterStoreChanged() {
        checkPendingDeepLink()
        val activeSel = _uiState.value.activeSelection
        if (activeSel != null) {
            val moved = viewStore.followPane(activeSel)
            if (moved != null && moved != activeSel) {
                _uiState.update { it.copy(activeSelection = moved) }
                _navigationEvents.tryEmit(moved)
                requestBacklogIfNeeded(moved)
            } else {
                requestBacklogIfNeeded(activeSel)
            }
        }
        val spawnTick = viewStore.tickSpawns(System.currentTimeMillis().toDouble())
        for (sel in spawnTick.open) {
            _navigationEvents.tryEmit(sel)
        }
    }

    private fun tick() {
        val now = System.currentTimeMillis().toDouble()
        _uiState.update { it.copy(nowMs = now) }
        val spawnTick = viewStore.tickSpawns(now)
        for (sel in spawnTick.open) {
            _navigationEvents.tryEmit(sel)
        }
    }

    // ── Auth & Deep Links ────────────────────────────────────────────────────

    fun startSignIn(activityContext: Context) {
        _uiState.update { it.copy(signingIn = true, loginError = null) }
        try {
            authManager.launchCustomTab(activityContext)
        } catch (e: Exception) {
            _uiState.update {
                it.copy(signingIn = false, loginError = "Couldn't open browser: ${e.localizedMessage ?: "error"}")
            }
        }
    }

    fun cancelSigningInIfIdle() {
        if (_uiState.value.signingIn) {
            _uiState.update { it.copy(signingIn = false) }
        }
    }

    fun handleOAuthCallback(uriString: String) {
        viewModelScope.launch {
            _uiState.update { it.copy(signingIn = true, loginError = null) }
            val result = authManager.completeCallback(uriString)
            result.fold(
                onSuccess = {
                    _uiState.update { it.copy(signingIn = false, loginError = null) }
                    reconfigure()
                },
                onFailure = { err ->
                    _uiState.update {
                        it.copy(signingIn = false, loginError = err.message ?: "Sign-in failed.")
                    }
                },
            )
        }
    }

    fun signOut() {
        viewModelScope.launch {
            releasePushDevice()
            clearCache()
            uploadManager.clearAll()
            authManager.signOut()
            _uiState.update {
                it.copy(
                    activeSelection = null,
                    sentPrompts = emptyMap(),
                    lastCmdBySession = emptyMap(),
                    spawnLaunchers = emptyMap(),
                    previewFile = null,
                )
            }
            reconfigure()
        }
    }

    fun handleNotificationDeepLink(link: AlertDeepLink) {
        pendingDeepLink = link
        pendingDeepLinkUntilMs = System.currentTimeMillis() + 30_000L
        checkPendingDeepLink()
    }

    private fun checkPendingDeepLink() {
        val link = pendingDeepLink ?: return
        if (System.currentTimeMillis() > pendingDeepLinkUntilMs) {
            pendingDeepLink = null
            return
        }
        val exists = viewStore.session(link.producerId, link.sessionId) != null
        if (!exists) return
        pendingDeepLink = null
        _navigationEvents.tryEmit(Selection(link.producerId, link.sessionId))
    }

    // ── Settings & Push ──────────────────────────────────────────────────────

    fun applyRelaySettings(relayUrl: String, devMode: Boolean) {
        viewModelScope.launch {
            releasePushDevice()
            val next = _uiState.value.settings.copy(
                relayUrl = relayUrl.trim(),
                devMode = devMode,
            )
            settingsStore.saveSettings(next)
            _uiState.update { it.copy(settings = next, settingsError = null) }
            reconfigure()
        }
    }

    fun updateAgentCommands(commands: Map<String, String>) {
        val cleaned = cleanAgentCommands(commands)
        val next = _uiState.value.settings.copy(agentCommands = cleaned)
        settingsStore.saveSettings(next)
        _uiState.update { it.copy(settings = next) }
    }

    fun setNotifyEnabled(enabled: Boolean) {
        val next = _uiState.value.settings.copy(notifyEnabled = enabled)
        settingsStore.saveSettings(next)
        _uiState.update { it.copy(settings = next) }
        viewModelScope.launch { syncPushDevice() }
    }

    fun setSshFontSize(sizeSp: Float) {
        val clamped = sizeSp.coerceIn(8f, 24f)
        val next = _uiState.value.settings.copy(sshFontSizeSp = clamped)
        settingsStore.saveSettings(next)
        _uiState.update { it.copy(settings = next) }
    }

    fun dismissOutdatedBanner() {
        _uiState.update { it.copy(outdatedBannerDismissed = true) }
    }

    fun clearMuteError() {
        _uiState.update { it.copy(muteError = null) }
    }

    suspend fun loadPushStatus(): String? {
        val tgt = currentTarget ?: return "Not connected to a relay."
        return when (val res = pushClient.getStatus(tgt)) {
            is PushCallResult.Ok -> {
                applyPushAnswer(res.answer, isTest = false)
                null
            }
            is PushCallResult.Error -> res.message
        }
    }

    suspend fun sendTestPush(): String? {
        val tgt = currentTarget ?: return "Not connected to a relay."
        return when (val res = pushClient.sendTestPush(tgt)) {
            is PushCallResult.Ok -> {
                applyPushAnswer(res.answer, isTest = true)
                null
            }
            is PushCallResult.Error -> res.message
        }
    }

    private fun applyPushAnswer(answer: uniffi.sg_remote_core.PushAnswer?, isTest: Boolean) {
        if (answer == null) return
        if (isTest && answer.native == null) return
        val nextSettings = _uiState.value.settings.copy(relayPushes = answer.relayPushes)
        settingsStore.saveSettings(nextSettings)
        val nextMutes = answer.mutes ?: _uiState.value.mutes
        if (answer.mutes != null) {
            settingsStore.saveMutes(nextMutes)
            viewStore.setMutes(nextMutes)
        }
        _uiState.update {
            it.copy(
                settings = nextSettings,
                mutes = nextMutes,
                push = it.push.copy(nativeInfo = answer.native, route = answer.route),
            )
        }
    }

    fun syncPushDevice() {
        viewModelScope.launch {
            val tgt = currentTarget ?: return@launch
            val pushState = _uiState.value.push
            if (pushState.nativeInfo?.available != true) return@launch
            if (!_uiState.value.settings.notifyEnabled) {
                releasePushDevice()
                return@launch
            }
            if (!NotificationHelper.hasPermission(appContext)) {
                _uiState.update {
                    it.copy(push = it.push.copy(problem = "Notifications are disabled in Android settings."))
                }
                releasePushDevice()
                return@launch
            }
            val tok = pushState.fcmToken
            if (tok.isNullOrBlank()) {
                PushTokenBus.refreshToken(appContext)
                return@launch
            }
            if (pushState.registeredToken == tok) return@launch
            val gen = connectionGen
            // Register via REST `/api/push/device` and also emit WebSocket `PushRegister(FCM)`.
            val res = pushClient.registerFcmDevice(tgt, tok)
            if (gen != connectionGen) return@launch
            when (res) {
                is PushCallResult.Ok -> {
                    applyPushAnswer(res.answer, isTest = false)
                    relayClient?.send(ViewerMsg.PushRegister(token = tok, platform = PushPlatform.FCM, env = null))
                    _uiState.update {
                        it.copy(push = it.push.copy(registeredToken = tok, problem = null))
                    }
                }
                is PushCallResult.Error -> {
                    _uiState.update {
                        it.copy(push = it.push.copy(problem = res.message))
                    }
                }
            }
        }
    }

    private suspend fun releasePushDevice() {
        val tok = _uiState.value.push.registeredToken ?: _uiState.value.push.fcmToken
        val tgt = currentTarget
        if (!tok.isNullOrBlank() && tgt != null) {
            pushClient.unregisterFcmDevice(tgt, tok)
        }
        _uiState.update { it.copy(push = it.push.copy(registeredToken = null)) }
    }

    // ── Mutes ────────────────────────────────────────────────────────────────

    fun isWorkspaceMuted(producerId: String, workspaceId: String): Boolean =
        muteSetWorkspaceMuted(_uiState.value.mutes, producerId, workspaceId)

    fun isSessionMutedDirectly(producerId: String, sessionId: String): Boolean =
        muteSetSessionMuted(_uiState.value.mutes, producerId, sessionId)

    fun isSessionEffectivelyMuted(producerId: String, session: Session): Boolean =
        muteSetIsSessionMuted(_uiState.value.mutes, producerId, session)

    fun setMutedAll(muted: Boolean) {
        val before = _uiState.value.mutes
        if (before.all == muted) return
        val after = muteSetSetAll(before, muted)
        settingsStore.saveMutes(after)
        viewStore.setMutes(after)
        _uiState.update { it.copy(mutes = after) }
        val tgt = currentTarget ?: return
        viewModelScope.launch {
            when (val res = pushClient.setMuteAll(tgt, muted)) {
                is PushCallResult.Ok -> applyPushAnswer(res.answer, isTest = false)
                is PushCallResult.Error -> {
                    settingsStore.saveMutes(before)
                    viewStore.setMutes(before)
                    _uiState.update { it.copy(mutes = before, muteError = res.message) }
                }
            }
        }
    }

    fun toggleWorkspaceMute(producerId: String, workspaceId: String) {
        val before = _uiState.value.mutes
        val muted = !muteSetWorkspaceMuted(before, producerId, workspaceId)
        val after = muteSetSetWorkspace(before, producerId, workspaceId, muted)
        applyMuteOptimistically(before, after, "workspace", producerId, workspaceId, muted)
    }

    fun toggleSessionMute(producerId: String, sessionId: String) {
        val before = _uiState.value.mutes
        val muted = !muteSetSessionMuted(before, producerId, sessionId)
        val after = muteSetSetSession(before, producerId, sessionId, muted)
        applyMuteOptimistically(before, after, "session", producerId, sessionId, muted)
    }

    private fun applyMuteOptimistically(
        before: MuteSet,
        after: MuteSet,
        kind: String,
        producerId: String,
        id: String,
        muted: Boolean,
    ) {
        settingsStore.saveMutes(after)
        viewStore.setMutes(after)
        _uiState.update { it.copy(mutes = after) }
        val tgt = currentTarget ?: return
        viewModelScope.launch {
            when (val res = pushClient.setMute(tgt, kind, producerId, id, muted)) {
                is PushCallResult.Ok -> applyPushAnswer(res.answer, isTest = false)
                is PushCallResult.Error -> {
                    settingsStore.saveMutes(before)
                    viewStore.setMutes(before)
                    _uiState.update { it.copy(mutes = before, muteError = res.message) }
                }
            }
        }
    }

    // ── Session & SSH Streams ────────────────────────────────────────────────

    fun onEnterSession(producerId: String, sessionId: String) {
        val sel = Selection(producerId, sessionId)
        _uiState.update { it.copy(activeSelection = sel) }
        viewStore.noteSessionOpened(producerId, sessionId, System.currentTimeMillis().toDouble())
        scheduleCacheSave()
        requestBacklogIfNeeded(sel)
    }

    fun onLeaveSession(producerId: String, sessionId: String) {
        val cur = _uiState.value.activeSelection
        if (cur?.producerId == producerId && cur.sessionId == sessionId) {
            _uiState.update { it.copy(activeSelection = null) }
        }
    }

    private fun requestBacklogIfNeeded(sel: Selection?) {
        if (sel == null) return
        if (viewStore.shouldOpenBacklog(sel.producerId, sel.sessionId)) {
            relayClient?.send(ViewerMsg.Open(sel.producerId, sel.sessionId))
        }
    }

    fun openSshStream(producerId: String, paneId: String, cols: Int?, rows: Int?) {
        viewStore.markSshOpen(producerId, paneId, cols, rows)
        relayClient?.send(ViewerMsg.TermOpen(producerId, paneId, cols, rows))
    }

    fun closeSshStream(producerId: String, paneId: String) {
        viewStore.markSshClosed(producerId, paneId)
        relayClient?.send(ViewerMsg.TermClose(producerId, paneId))
    }

    fun sendTermInput(producerId: String, paneId: String, data: ByteArray) {
        if (data.isEmpty()) return
        relayClient?.send(ViewerMsg.TermInput(producerId, paneId, data))
    }

    fun sendTermResize(producerId: String, paneId: String, cols: Int, rows: Int) {
        relayClient?.send(ViewerMsg.TermResize(producerId, paneId, cols, rows))
    }

    fun sshPane(producerId: String, paneId: String): SshPane? =
        viewStore.sshPanes(producerId).firstOrNull { it.id == paneId }

    fun browserPane(producerId: String, paneId: String): BrowserPane? =
        viewStore.browserPanes(producerId).firstOrNull { it.id == paneId }

    fun openBrowserMirror(producerId: String, paneId: String, maxWidth: Int? = null) {
        relayClient?.send(ViewerMsg.BrowserOpen(producerId, paneId, maxWidth))
    }

    fun closeBrowserMirror(producerId: String, paneId: String) {
        relayClient?.send(ViewerMsg.BrowserClose(producerId, paneId))
    }

    fun sendBrowserAction(producerId: String, paneId: String, action: BrowserAction) {
        relayClient?.send(ViewerMsg.BrowserAction(producerId, paneId, action))
    }

    fun envNode(producerId: String): EnvNode? =
        _uiState.value.devices.asSequence().flatMap { it.envs.asSequence() }.firstOrNull { it.producer.producerId == producerId }

    fun canControl(producerId: String): Boolean {
        val p = _uiState.value.producers[producerId] ?: return false
        return p.online && p.control
    }

    // ── Commands ─────────────────────────────────────────────────────────────

    private fun nextCmdId(): String {
        cmdSeq++
        val ts = System.currentTimeMillis().toString(36)
        return "a$ts${cmdSeq.toString(36)}"
    }

    fun sendCmd(body: CmdBody, producerId: String, sessionId: String? = null): String? {
        val id = nextCmdId()
        val msg = viewerMsgCommand(id, producerId, sessionId, body)
        val ok = relayClient?.send(msg) == true
        if (!ok) return null
        viewStore.recordCmdSent(id, cmdBodyAction(body), System.currentTimeMillis().toDouble())
        publishStoreSnapshot()
        return id
    }

    fun sendFromChat(body: CmdBody, producerId: String, sessionId: String): String? {
        val id = sendCmd(body, producerId, sessionId) ?: return null
        val key = itemKey(producerId, sessionId)
        _uiState.update { cur ->
            val nextLast = cur.lastCmdBySession + (key to id)
            val nextSent = if (body is CmdBody.Prompt) {
                val items = viewStore.items(producerId, sessionId)
                cur.sentPrompts + (key to sentPromptNew(body.text, id, items))
            } else {
                cur.sentPrompts
            }
            cur.copy(lastCmdBySession = nextLast, sentPrompts = nextSent)
        }
        return id
    }

    fun sendPromptWithAttachments(producerId: String, sessionId: String, draftText: String): Boolean {
        val key = itemKey(producerId, sessionId)
        val attachments = uploadManager.attachmentsFor(key)
        val paths = attachments.mapNotNull { (it.state as? uniffi.sg_remote_core.UploadState.Uploaded)?.path }
        val finalText = if (paths.isNotEmpty()) attachmentPrompt(draftText, paths) else draftText.trim()
        if (finalText.isBlank()) return false
        val id = sendFromChat(CmdBody.Prompt(finalText), producerId, sessionId) ?: return false
        if (attachments.isNotEmpty()) {
            uploadManager.clearSession(key)
        }
        return id.isNotEmpty()
    }

    fun sendPermission(producerId: String, sessionId: String, key: String, option: Int): String? =
        sendFromChat(CmdBody.Permission(key = key, option = option), producerId, sessionId)

    fun sendAnswer(producerId: String, sessionId: String, key: String, answers: List<Answer>): String? =
        sendFromChat(CmdBody.Answer(key = key, answers = answers), producerId, sessionId)

    fun sendInterrupt(producerId: String, sessionId: String): String? =
        sendFromChat(CmdBody.Interrupt, producerId, sessionId)

    fun closePane(producerId: String, paneId: String): String? =
        sendCmd(CmdBody.Close(paneId), producerId)

    fun trackCmd(body: CmdBody, producerId: String): TrackedCmd {
        val id = sendCmd(body, producerId)
        val opens = viewStore.snapshotState().opens
        return TrackedCmd(
            id = id,
            action = cmdBodyAction(body),
            at = System.currentTimeMillis().toDouble(),
            opens = opens,
        )
    }

    fun trackedPhase(cmd: TrackedCmd?): TrackedCmdPhase? {
        if (cmd == null) return null
        return viewStore.trackedCmdPhase(cmd, _uiState.value.nowMs)
    }

    fun lastCmdState(producerId: String, sessionId: String): Pair<String, CmdState>? {
        val id = _uiState.value.lastCmdBySession[itemKey(producerId, sessionId)] ?: return null
        val st = viewStore.cmdState(id) ?: return null
        return id to st
    }

    fun spawnAgent(producerId: String, workspaceId: String, launcher: String) {
        val id = sendCmd(CmdBody.Spawn(workspaceId, launcher), producerId)
        val key = "$producerId\n$workspaceId"
        viewStore.startSpawn(producerId, workspaceId, launcher, id, System.currentTimeMillis().toDouble())
        _uiState.update { it.copy(spawnLaunchers = it.spawnLaunchers + (key to launcher)) }
        publishStoreSnapshot()
    }

    fun spawnStatus(producerId: String, workspaceId: String): Pair<String, SpawnStatus>? {
        val status = viewStore.spawnStatus(producerId, workspaceId) ?: return null
        val launcher = _uiState.value.spawnLaunchers["$producerId\n$workspaceId"] ?: "agent"
        return launcher to status
    }

    fun dismissSpawn(producerId: String, workspaceId: String) {
        viewStore.dismissSpawn(producerId, workspaceId)
        _uiState.update { it.copy(spawnLaunchers = it.spawnLaunchers - "$producerId\n$workspaceId") }
        publishStoreSnapshot()
    }

    // ── Attachments & File Viewer ────────────────────────────────────────────

    fun attachUri(producerId: String, sessionId: String, uri: Uri, isImage: Boolean) {
        val key = itemKey(producerId, sessionId)
        viewModelScope.launch {
            val copied = withContext(Dispatchers.IO) {
                runCatching {
                    val cr = appContext.contentResolver
                    val displayName = queryDisplayName(uri) ?: if (isImage) "photo.jpg" else "file.bin"
                    val ext = uploadExtForName(displayName)
                    val dir = File(appContext.cacheDir, "attachments").apply { mkdirs() }
                    val dst = File(dir, "${UUID.randomUUID()}.$ext")
                    cr.openInputStream(uri)?.use { input ->
                        FileOutputStream(dst).use { output -> input.copyTo(output) }
                    } ?: return@runCatching null
                    Triple(displayName, ext, dst)
                }.getOrNull()
            }
            if (copied == null) {
                uploadManager.enqueue(key, producerId, sessionId, "Attachment", AttachmentKind.FILE, "bin", null)
            } else {
                val (name, ext, file) = copied
                val kind = if (isImage) AttachmentKind.IMAGE else AttachmentKind.FILE
                uploadManager.enqueue(key, producerId, sessionId, name, kind, ext, file)
            }
        }
    }

    fun attachTextBytes(producerId: String, sessionId: String, data: ByteArray) {
        val key = itemKey(producerId, sessionId)
        viewModelScope.launch {
            val file = withContext(Dispatchers.IO) {
                runCatching {
                    val dir = File(appContext.cacheDir, "attachments").apply { mkdirs() }
                    File(dir, "${UUID.randomUUID()}.txt").apply { writeBytes(data) }
                }.getOrNull()
            }
            uploadManager.enqueue(key, producerId, sessionId, "Pasted text.txt", AttachmentKind.TEXT, "txt", file)
        }
    }

    private fun queryDisplayName(uri: Uri): String? {
        return runCatching {
            appContext.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        }.getOrNull()
    }

    fun openItemFile(producerId: String, sessionId: String, itemFile: ItemFile) {
        val current = _uiState.value.fileDownloads[itemFile.path]
        if (current is FileDownloadPhase.Loading) {
            downloadJobs.remove(itemFile.path)?.cancel()
            _uiState.update { it.copy(fileDownloads = it.fileDownloads - itemFile.path) }
            return
        }
        if (current is FileDownloadPhase.Ready && current.file.exists()) {
            _uiState.update { it.copy(previewFile = current) }
            return
        }
        val tgt = currentTarget ?: return
        _uiState.update {
            it.copy(fileDownloads = it.fileDownloads + (itemFile.path to FileDownloadPhase.Loading(null)))
        }
        val job = viewModelScope.launch {
            val outcome = fileTransferClient.downloadFile(
                target = tgt,
                producerId = producerId,
                sessionId = sessionId,
                itemFile = itemFile,
                cacheRoot = appContext.cacheDir,
                onProgress = { pct ->
                    _uiState.update {
                        it.copy(fileDownloads = it.fileDownloads + (itemFile.path to FileDownloadPhase.Loading(pct)))
                    }
                },
            )
            downloadJobs.remove(itemFile.path)
            when (outcome) {
                is DownloadOutcome.Ok -> {
                    val ready = FileDownloadPhase.Ready(outcome.file, itemFile)
                    _uiState.update {
                        it.copy(
                            fileDownloads = it.fileDownloads + (itemFile.path to ready),
                            previewFile = ready,
                        )
                    }
                }
                is DownloadOutcome.Failed -> {
                    _uiState.update {
                        it.copy(fileDownloads = it.fileDownloads + (itemFile.path to FileDownloadPhase.Failed(outcome.message)))
                    }
                }
            }
        }
        downloadJobs[itemFile.path] = job
    }

    fun dismissFilePreview() {
        _uiState.update { it.copy(previewFile = null) }
    }

    // ── Cache Persistence ────────────────────────────────────────────────────

    private fun scheduleCacheSave() {
        if (cacheOrigin == null) return
        val nowSec = System.currentTimeMillis() / 1000.0
        saveDebounce = saveDebounceChanged(saveDebounce, nowSec)
        if (cacheSaveJob?.isActive == true) return
        cacheSaveJob = viewModelScope.launch {
            while (isActive) {
                val deadline = saveDebounceDeadline(saveDebounce) ?: return@launch
                val waitMs = ((deadline - System.currentTimeMillis() / 1000.0) * 1000.0).toLong()
                if (waitMs <= 0L) break
                delay(waitMs)
            }
            cacheSaveJob = null
            saveCacheNow()
        }
    }

    private suspend fun saveCacheNow() {
        cacheSaveJob?.cancel()
        cacheSaveJob = null
        saveDebounce = saveDebounceSaved(saveDebounce)
        val origin = cacheOrigin ?: return
        val epoch = cacheEpoch
        val bytes = viewStore.exportCache(origin, System.currentTimeMillis().toDouble())
        cacheStorage.saveBytes(bytes, epoch)
    }

    private suspend fun clearCache() {
        cacheSaveJob?.cancel()
        cacheSaveJob = null
        saveDebounce = saveDebounceSaved(saveDebounce)
        cacheOrigin = null
        cacheEpoch++
        cacheStorage.clear(cacheEpoch)
    }

    override fun onCleared() {
        super.onCleared()
        relayClient?.stop()
        uploadManager.clearAll()
    }
}
