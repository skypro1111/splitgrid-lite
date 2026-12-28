package dev.splitgrid.remote.state

import dev.splitgrid.remote.net.FileTransferClient
import dev.splitgrid.remote.net.UploadOutcome
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.sg_remote_core.Attachment
import uniffi.sg_remote_core.AttachmentKind
import uniffi.sg_remote_core.RelayTarget
import uniffi.sg_remote_core.UploadState
import uniffi.sg_remote_core.UploadTarget
import uniffi.sg_remote_core.attachmentsReady
import uniffi.sg_remote_core.uploadFailure
import uniffi.sg_remote_core.uploadsToStart
import java.io.File
import java.util.UUID

/**
 * Manages per-session composer attachment uploads, enforcing the relay's 3-concurrent-uploads
 * limit via `sg-remote-core`'s `uploadsToStart` scheduler.
 */
class UploadManager(
    private val scope: CoroutineScope,
    private val transferClient: FileTransferClient,
    private val targetProvider: () -> RelayTarget?,
    private val originProvider: () -> String?,
) {
    private val _attachmentsByKey = MutableStateFlow<Map<String, List<Attachment>>>(emptyMap())
    val attachmentsByKey: StateFlow<Map<String, List<Attachment>>> = _attachmentsByKey.asStateFlow()

    private val runningJobs = mutableMapOf<String, Job>()
    private var seqCounter = 0

    fun attachmentsFor(sessionKey: String): List<Attachment> =
        _attachmentsByKey.value[sessionKey].orEmpty()

    fun isReady(sessionKey: String): Boolean =
        attachmentsReady(attachmentsFor(sessionKey))

    fun enqueue(
        sessionKey: String,
        producerId: String,
        sessionId: String,
        name: String,
        kind: AttachmentKind,
        ext: String,
        file: File?,
    ) {
        val origin = originProvider() ?: return
        val size = file?.length() ?: 0L
        val initialState = when {
            file == null || !file.exists() -> UploadState.Failed("Couldn't read the file.", retry = false)
            size > FileTransferClient.MAX_UPLOAD_BYTES -> UploadState.Failed(uploadFailure(413, null), retry = false)
            else -> UploadState.Queued
        }
        val attachment = Attachment(
            id = UUID.randomUUID().toString(),
            seq = ++seqCounter,
            name = name,
            kind = kind,
            ext = ext,
            size = size,
            localPath = file?.absolutePath,
            target = UploadTarget(producerId = producerId, sessionId = sessionId, origin = origin),
            state = initialState,
        )
        _attachmentsByKey.update { map ->
            val list = map[sessionKey].orEmpty() + attachment
            map + (sessionKey to list)
        }
        pumpQueue()
    }

    fun remove(sessionKey: String, attachmentId: String) {
        runningJobs.remove(attachmentId)?.cancel()
        var removedFile: String? = null
        _attachmentsByKey.update { map ->
            val current = map[sessionKey].orEmpty()
            removedFile = current.firstOrNull { it.id == attachmentId }?.localPath
            val next = current.filterNot { it.id == attachmentId }
            if (next.isEmpty()) map - sessionKey else map + (sessionKey to next)
        }
        removedFile?.let { runCatching { File(it).delete() } }
        pumpQueue()
    }

    fun retry(sessionKey: String, attachmentId: String) {
        updateItem(sessionKey, attachmentId) { it.copy(state = UploadState.Queued) }
        pumpQueue()
    }

    fun clearSession(sessionKey: String) {
        val list = _attachmentsByKey.value[sessionKey].orEmpty()
        list.forEach { a ->
            runningJobs.remove(a.id)?.cancel()
            a.localPath?.let { runCatching { File(it).delete() } }
        }
        _attachmentsByKey.update { it - sessionKey }
        pumpQueue()
    }

    fun clearAll() {
        runningJobs.values.forEach { it.cancel() }
        runningJobs.clear()
        _attachmentsByKey.value.values.flatten().forEach { a ->
            a.localPath?.let { runCatching { File(it).delete() } }
        }
        _attachmentsByKey.value = emptyMap()
    }

    private fun pumpQueue() {
        val currentMap = _attachmentsByKey.value
        val toStart = uploadsToStart(currentMap, MAX_CONCURRENT_UPLOADS)
        for (entry in toStart) {
            val item = currentMap[entry.key]?.firstOrNull { it.id == entry.id } ?: continue
            if (runningJobs.containsKey(item.id)) continue
            startUpload(entry.key, item)
        }
    }

    private fun startUpload(sessionKey: String, item: Attachment) {
        updateItem(sessionKey, item.id) { it.copy(state = UploadState.Uploading(progress = 0.0)) }
        val job = scope.launch {
            val target = targetProvider()
            val curOrigin = originProvider()
            val localFile = item.localPath?.let { File(it) }
            if (target == null || curOrigin == null || curOrigin != item.target.origin || localFile == null || !localFile.exists()) {
                updateItem(sessionKey, item.id) {
                    it.copy(state = UploadState.Failed("Not connected to the relay.", retry = true))
                }
                runningJobs.remove(item.id)
                pumpQueue()
                return@launch
            }
            val outcome = transferClient.uploadFile(
                target = target,
                producerId = item.target.producerId,
                sessionId = item.target.sessionId,
                ext = item.ext,
                file = localFile,
                onProgress = { pct ->
                    updateItem(sessionKey, item.id) {
                        if (it.state is UploadState.Uploading) it.copy(state = UploadState.Uploading(pct)) else it
                    }
                },
            )
            when (outcome) {
                is UploadOutcome.Ok -> {
                    updateItem(sessionKey, item.id) {
                        it.copy(state = UploadState.Uploaded(outcome.answer.path))
                    }
                    runCatching { localFile.delete() }
                }
                is UploadOutcome.Failed -> {
                    updateItem(sessionKey, item.id) {
                        it.copy(state = UploadState.Failed(outcome.message, outcome.retryable))
                    }
                }
            }
            runningJobs.remove(item.id)
            pumpQueue()
        }
        runningJobs[item.id] = job
    }

    private fun updateItem(sessionKey: String, attachmentId: String, transform: (Attachment) -> Attachment) {
        _attachmentsByKey.update { map ->
            val list = map[sessionKey] ?: return@update map
            val updated = list.map { if (it.id == attachmentId) transform(it) else it }
            map + (sessionKey to updated)
        }
    }

    companion object {
        private const val MAX_CONCURRENT_UPLOADS: UInt = 3u
    }
}
