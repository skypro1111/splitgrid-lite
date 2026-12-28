package dev.splitgrid.remote.net

import dev.splitgrid.remote.auth.AccessTokenResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okio.BufferedSink
import org.json.JSONObject
import uniffi.sg_remote_core.ItemFile
import uniffi.sg_remote_core.RelayTarget
import uniffi.sg_remote_core.UploadAnswer
import uniffi.sg_remote_core.decodeUploadAnswer
import uniffi.sg_remote_core.fileFailure
import uniffi.sg_remote_core.fileUrl
import uniffi.sg_remote_core.localFileName
import uniffi.sg_remote_core.uploadFailure
import uniffi.sg_remote_core.uploadRetryable
import uniffi.sg_remote_core.uploadUrl
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.util.UUID
import java.util.concurrent.TimeUnit

sealed class UploadOutcome {
    data class Ok(val answer: UploadAnswer) : UploadOutcome()
    data class Failed(val message: String, val retryable: Boolean) : UploadOutcome()
}

sealed class DownloadOutcome {
    data class Ok(val file: File) : DownloadOutcome()
    data class Failed(val message: String) : DownloadOutcome()
}

/**
 * Authenticated streaming `/api/upload` and `/api/file` client backed by OkHttp and `sg-remote-core`.
 */
class FileTransferClient(
    baseHttp: OkHttpClient,
    private val tokenProvider: suspend (RelayTarget, Boolean) -> AccessTokenResult,
) {
    private val transferHttp: OkHttpClient = baseHttp.newBuilder()
        .readTimeout(120, TimeUnit.SECONDS)
        .writeTimeout(120, TimeUnit.SECONDS)
        .callTimeout(300, TimeUnit.SECONDS)
        .build()

    suspend fun uploadFile(
        target: RelayTarget,
        producerId: String,
        sessionId: String,
        ext: String,
        file: File,
        onProgress: (Double) -> Unit,
    ): UploadOutcome = withContext(Dispatchers.IO) {
        val url = uploadUrl(target, producerId, sessionId, ext)
            ?: return@withContext UploadOutcome.Failed("Invalid relay address.", retryable = false)
        val totalBytes = file.length()
        if (totalBytes > MAX_UPLOAD_BYTES) {
            return@withContext UploadOutcome.Failed(uploadFailure(413, null), retryable = false)
        }

        for (attempt in 0..1) {
            val token = when (val t = tokenProvider(target, attempt > 0)) {
                is AccessTokenResult.Ok -> t.token
                is AccessTokenResult.Terminal -> return@withContext UploadOutcome.Failed("Sign in again to attach files.", retryable = false)
                is AccessTokenResult.Transient -> return@withContext UploadOutcome.Failed("Couldn't refresh sign-in (${t.reason}).", retryable = true)
            }

            val body = object : RequestBody() {
                override fun contentType() = OCTET_STREAM
                override fun contentLength() = totalBytes
                override fun writeTo(sink: BufferedSink) {
                    val buf = ByteArray(32 * 1024)
                    var sent = 0L
                    FileInputStream(file).use { input ->
                        while (true) {
                            val read = input.read(buf)
                            if (read <= 0) break
                            sink.write(buf, 0, read)
                            sent += read
                            if (totalBytes > 0) {
                                onProgress((sent.toDouble() / totalBytes.toDouble()).coerceIn(0.0, 1.0))
                            }
                        }
                    }
                    if (totalBytes == 0L) onProgress(1.0)
                }
            }

            val req = Request.Builder()
                .url(url)
                .post(body)
                .header("Authorization", "Bearer $token")
                .build()

            val resp = try {
                transferHttp.newCall(req).execute()
            } catch (e: Exception) {
                return@withContext UploadOutcome.Failed(
                    "Upload interrupted: ${e.localizedMessage ?: "network error"}",
                    retryable = true,
                )
            }

            resp.use { r ->
                val respBytes = r.body?.bytes() ?: ByteArray(0)
                if (r.code == 401 && attempt == 0 && target is RelayTarget.Authenticated) {
                    return@use
                }
                if (r.code !in 200..299) {
                    val errCode = extractErrorField(respBytes)
                    return@withContext UploadOutcome.Failed(
                        message = uploadFailure(r.code, errCode),
                        retryable = uploadRetryable(r.code, errCode),
                    )
                }
                val answer = decodeUploadAnswer(respBytes)
                    ?: return@withContext UploadOutcome.Failed("Unexpected answer from the relay.", retryable = true)
                return@withContext UploadOutcome.Ok(answer)
            }
        }
        UploadOutcome.Failed(uploadFailure(401, null), retryable = true)
    }

    suspend fun downloadFile(
        target: RelayTarget,
        producerId: String,
        sessionId: String,
        itemFile: ItemFile,
        cacheRoot: File,
        onProgress: (Double?) -> Unit,
    ): DownloadOutcome = withContext(Dispatchers.IO) {
        if (itemFile.size > MAX_FILE_BYTES) {
            return@withContext DownloadOutcome.Failed(fileFailure(413, null))
        }
        val url = fileUrl(target, producerId, sessionId, itemFile.path)
            ?: return@withContext DownloadOutcome.Failed("Invalid relay address.")

        for (attempt in 0..1) {
            val token = when (val t = tokenProvider(target, attempt > 0)) {
                is AccessTokenResult.Ok -> t.token
                is AccessTokenResult.Terminal -> return@withContext DownloadOutcome.Failed("Sign in again to open files.")
                is AccessTokenResult.Transient -> return@withContext DownloadOutcome.Failed("Couldn't refresh sign-in (${t.reason}).")
            }

            val req = Request.Builder()
                .url(url)
                .get()
                .header("Authorization", "Bearer $token")
                .build()

            val resp = try {
                transferHttp.newCall(req).execute()
            } catch (e: Exception) {
                return@withContext DownloadOutcome.Failed("Download failed: ${e.localizedMessage ?: "network error"}")
            }

            resp.use { r ->
                if (r.code == 401 && attempt == 0 && target is RelayTarget.Authenticated) {
                    return@use
                }
                val body = r.body
                if (r.code != 200 || body == null) {
                    val errBytes = body?.bytes() ?: ByteArray(0)
                    return@withContext DownloadOutcome.Failed(fileFailure(r.code, extractErrorField(errBytes)))
                }
                val expectedLen = body.contentLength()
                val dir = File(cacheRoot, "sg-files/${UUID.randomUUID()}").apply { mkdirs() }
                val dest = File(dir, localFileName(itemFile.name))
                var received = 0L
                try {
                    body.byteStream().use { input ->
                        FileOutputStream(dest).use { output ->
                            val buf = ByteArray(32 * 1024)
                            while (true) {
                                val read = input.read(buf)
                                if (read <= 0) break
                                output.write(buf, 0, read)
                                received += read
                                if (expectedLen > 0) {
                                    onProgress((received.toDouble() / expectedLen.toDouble()).coerceIn(0.0, 1.0))
                                } else {
                                    onProgress(null)
                                }
                            }
                        }
                    }
                    if (expectedLen >= 0 && received != expectedLen) {
                        dest.delete()
                        return@withContext DownloadOutcome.Failed("The download broke off; try again.")
                    }
                    return@withContext DownloadOutcome.Ok(dest)
                } catch (e: Exception) {
                    dest.delete()
                    return@withContext DownloadOutcome.Failed("Couldn't save the file: ${e.localizedMessage ?: "IO error"}")
                }
            }
        }
        DownloadOutcome.Failed(fileFailure(401, null))
    }

    private fun extractErrorField(bytes: ByteArray): String? = runCatching {
        JSONObject(String(bytes, Charsets.UTF_8)).optString("error").takeIf { it.isNotEmpty() }
    }.getOrNull()

    companion object {
        const val MAX_UPLOAD_BYTES = 25L * 1024L * 1024L
        const val MAX_FILE_BYTES = 100.0 * 1024.0 * 1024.0
        private val OCTET_STREAM = "application/octet-stream".toMediaType()
    }
}
