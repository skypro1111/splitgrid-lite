package dev.splitgrid.remote.net

import dev.splitgrid.remote.auth.AccessTokenResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import uniffi.sg_remote_core.PushAnswer
import uniffi.sg_remote_core.PushPlatform
import uniffi.sg_remote_core.RelayTarget
import uniffi.sg_remote_core.decodePushAnswer
import uniffi.sg_remote_core.encodePushDeviceRegister
import uniffi.sg_remote_core.encodePushDeviceUnregister
import uniffi.sg_remote_core.encodePushMute
import uniffi.sg_remote_core.encodePushMuteAll
import uniffi.sg_remote_core.pushUrl

sealed class PushCallResult {
    data class Ok(val answer: PushAnswer?) : PushCallResult()
    data class Error(val message: String) : PushCallResult()
}

/**
 * REST client for `/api/push`, `/api/push/device`, `/api/push/mute`, and `/api/push/test`.
 */
class PushClient(
    private val http: OkHttpClient,
    private val tokenProvider: suspend (RelayTarget, Boolean) -> AccessTokenResult,
) {
    suspend fun getStatus(target: RelayTarget): PushCallResult =
        call(target, method = "GET", test = false, device = false, mute = false, jsonBody = null)

    suspend fun registerFcmDevice(target: RelayTarget, fcmToken: String): PushCallResult =
        call(
            target = target,
            method = "PUT",
            test = false,
            device = true,
            mute = false,
            jsonBody = encodePushDeviceRegister(fcmToken, PushPlatform.FCM, null),
        )

    suspend fun unregisterFcmDevice(target: RelayTarget, fcmToken: String): PushCallResult =
        call(
            target = target,
            method = "DELETE",
            test = false,
            device = true,
            mute = false,
            jsonBody = encodePushDeviceUnregister(fcmToken, PushPlatform.FCM),
        )

    suspend fun setMute(
        target: RelayTarget,
        kind: String,
        producerId: String,
        id: String,
        muted: Boolean,
    ): PushCallResult = call(
        target = target,
        method = "PUT",
        test = false,
        device = false,
        mute = true,
        jsonBody = encodePushMute(kind, producerId, id, muted),
    )

    suspend fun setMuteAll(
        target: RelayTarget,
        muted: Boolean,
    ): PushCallResult = call(
        target = target,
        method = "PUT",
        test = false,
        device = false,
        mute = true,
        jsonBody = encodePushMuteAll(muted),
    )

    suspend fun sendTestPush(target: RelayTarget): PushCallResult =
        call(target, method = "POST", test = true, device = false, mute = false, jsonBody = "{}")

    private suspend fun call(
        target: RelayTarget,
        method: String,
        test: Boolean,
        device: Boolean,
        mute: Boolean,
        jsonBody: String?,
    ): PushCallResult = withContext(Dispatchers.IO) {
        val url = pushUrl(target, test = test, device = device, mute = mute)
            ?: return@withContext PushCallResult.Error("Not connected to a relay.")

        for (attempt in 0..1) {
            val token = when (val t = tokenProvider(target, attempt > 0)) {
                is AccessTokenResult.Ok -> t.token
                is AccessTokenResult.Terminal -> return@withContext PushCallResult.Error("Sign in again.")
                is AccessTokenResult.Transient -> return@withContext PushCallResult.Error("Couldn't refresh sign-in (${t.reason}).")
            }

            val reqBuilder = Request.Builder()
                .url(url)
                .header("Authorization", "Bearer $token")
                .header("Accept", "application/json")

            val reqBody = jsonBody?.toRequestBody(JSON_MEDIA_TYPE)
            when (method) {
                "GET" -> reqBuilder.get()
                "POST" -> reqBuilder.post(reqBody ?: "{}".toRequestBody(JSON_MEDIA_TYPE))
                "PUT" -> reqBuilder.put(reqBody ?: "{}".toRequestBody(JSON_MEDIA_TYPE))
                "DELETE" -> if (reqBody != null) reqBuilder.delete(reqBody) else reqBuilder.delete()
            }

            val resp = try {
                http.newCall(reqBuilder.build()).execute()
            } catch (e: Exception) {
                return@withContext PushCallResult.Error("Couldn't reach the relay: ${e.localizedMessage ?: "network error"}")
            }

            resp.use { r ->
                val text = r.body?.string().orEmpty()
                if (r.code == 401 && attempt == 0 && target is RelayTarget.Authenticated) {
                    return@use
                }
                val answer = decodePushAnswer(text)
                if (r.code !in 200..299) {
                    val msg = when {
                        r.code == 404 -> "This relay doesn't send pushes yet."
                        !answer?.error.isNullOrBlank() -> answer!!.error!!
                        else -> "The relay answered HTTP ${r.code}."
                    }
                    return@withContext PushCallResult.Error(msg)
                }
                return@withContext PushCallResult.Ok(answer)
            }
        }
        PushCallResult.Error("Sign in again.")
    }

    companion object {
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
    }
}
