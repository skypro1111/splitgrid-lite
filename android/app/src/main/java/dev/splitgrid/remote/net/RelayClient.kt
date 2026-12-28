package dev.splitgrid.remote.net

import dev.splitgrid.remote.auth.AccessTokenResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.FrameResult
import uniffi.sg_remote_core.RelayTarget
import uniffi.sg_remote_core.ViewStore
import uniffi.sg_remote_core.ViewerMsg
import uniffi.sg_remote_core.backoffDelay
import uniffi.sg_remote_core.encodeViewerMsg
import uniffi.sg_remote_core.relayRefusalText
import uniffi.sg_remote_core.relaySocketUrl
import java.util.concurrent.TimeUnit
import kotlin.random.Random

/**
 * OkHttp WebSocket client connecting to SplitGrid Remote's `/ws/viewer` endpoint.
 * Feeds every text frame directly into [ViewStore.applyFrame], handles exponential backoff
 * via `backoffDelay(...)`, retries once with a forced token refresh on HTTP 401, and emits
 * foreground/background `Focus` heartbeats.
 */
class RelayClient(
    private val scope: CoroutineScope,
    private val baseHttp: OkHttpClient,
    private val viewStore: ViewStore,
    private val target: RelayTarget,
    private val tokenProvider: suspend (forceRefresh: Boolean) -> AccessTokenResult,
    private val onStatusChanged: (ConnStatus, String?) -> Unit,
    private val onFrameApplied: (FrameResult) -> Unit,
) {
    private val wsHttp: OkHttpClient = baseHttp.newBuilder()
        .pingInterval(25, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .build()

    @Volatile
    private var socket: WebSocket? = null
    @Volatile
    private var stopped = false
    @Volatile
    private var foreground = true
    @Volatile
    private var attempt = 0
    @Volatile
    private var refreshedFor401 = false
    @Volatile
    private var connectGen = 0

    private var reconnectJob: Job? = null
    private var focusJob: Job? = null

    fun start() {
        stopped = false
        attempt = 0
        refreshedFor401 = false
        connect(forceRefresh = false)
    }

    fun stop() {
        stopped = true
        connectGen++
        reconnectJob?.cancel()
        reconnectJob = null
        focusJob?.cancel()
        focusJob = null
        val old = socket
        socket = null
        old?.close(1000, "client stop")
    }

    fun resume() {
        if (stopped) return
        if (socket == null && reconnectJob?.isActive != true) {
            attempt = 0
            connect(forceRefresh = false)
        } else if (socket != null) {
            sendFocus(foreground)
        }
    }

    fun setForeground(active: Boolean) {
        foreground = active
        sendFocus(active)
        if (active) {
            startFocusHeartbeat()
        } else {
            focusJob?.cancel()
            focusJob = null
        }
    }

    fun send(msg: ViewerMsg): Boolean {
        val ws = socket ?: return false
        return ws.send(encodeViewerMsg(msg))
    }

    fun sendFocus(active: Boolean): Boolean = send(ViewerMsg.Focus(active = active))

    private fun startFocusHeartbeat() {
        focusJob?.cancel()
        if (!foreground || stopped) return
        focusJob = scope.launch {
            while (isActive && !stopped && foreground) {
                delay(25_000L)
                if (socket != null && foreground) {
                    sendFocus(true)
                }
            }
        }
    }

    private fun connect(forceRefresh: Boolean) {
        if (stopped) return
        reconnectJob?.cancel()
        val gen = ++connectGen
        val status = if (attempt == 0) ConnStatus.CONNECTING else ConnStatus.RECONNECTING
        viewStore.setStatus(status)
        onStatusChanged(status, null)

        scope.launch {
            val token = when (target) {
                is RelayTarget.Dev -> "dev"
                is RelayTarget.Authenticated -> {
                    when (val res = tokenProvider(forceRefresh)) {
                        is AccessTokenResult.Ok -> res.token
                        is AccessTokenResult.Terminal -> {
                            if (gen != connectGen || stopped) return@launch
                            viewStore.setStatus(ConnStatus.SIGNED_OUT)
                            onStatusChanged(ConnStatus.SIGNED_OUT, "Your sign-in ended. Sign in again.")
                            return@launch
                        }
                        is AccessTokenResult.Transient -> {
                            if (gen != connectGen || stopped) return@launch
                            scheduleReconnect(gen, "Couldn't refresh sign-in: ${res.reason}")
                            return@launch
                        }
                    }
                }
            }
            if (gen != connectGen || stopped) return@launch

            val url = relaySocketUrl(target)
            val request = Request.Builder()
                .url(url)
                .header("Authorization", "Bearer $token")
                .build()

            val listener = object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    if (gen != connectGen || stopped) {
                        webSocket.close(1000, "stale")
                        return
                    }
                    socket = webSocket
                    attempt = 0
                    refreshedFor401 = false
                    viewStore.setStatus(ConnStatus.OPEN)
                    onStatusChanged(ConnStatus.OPEN, null)
                    sendFocus(foreground)
                    if (foreground) startFocusHeartbeat()
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    if (gen != connectGen || stopped) return
                    val result = viewStore.applyFrame(text)
                    if (result.decoded) {
                        onFrameApplied(result)
                    }
                }

                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                    webSocket.close(1000, null)
                }

                override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                    if (gen != connectGen || stopped) return
                    if (socket === webSocket) socket = null
                    focusJob?.cancel()
                    scheduleReconnect(gen, if (reason.isNotBlank()) reason else null)
                }

                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    if (gen != connectGen || stopped) return
                    if (socket === webSocket) socket = null
                    focusJob?.cancel()
                    val code = response?.code
                    if (code == 401 && target is RelayTarget.Authenticated && !refreshedFor401) {
                        refreshedFor401 = true
                        connect(forceRefresh = true)
                        return
                    }
                    val problem = when {
                        code != null -> relayRefusalText(code)
                        else -> t.localizedMessage ?: "Connection lost."
                    }
                    scheduleReconnect(gen, problem)
                }
            }

            socket = wsHttp.newWebSocket(request, listener)
        }
    }

    private fun scheduleReconnect(gen: Int, problem: String?) {
        if (gen != connectGen || stopped) return
        attempt += 1
        viewStore.setStatus(ConnStatus.RECONNECTING)
        onStatusChanged(ConnStatus.RECONNECTING, problem)
        val delaySecs = backoffDelay(attempt, Random.nextDouble())
        reconnectJob?.cancel()
        reconnectJob = scope.launch {
            delay((delaySecs * 1000.0).toLong().coerceAtLeast(200L))
            if (gen == connectGen && !stopped) {
                connect(forceRefresh = false)
            }
        }
    }
}
