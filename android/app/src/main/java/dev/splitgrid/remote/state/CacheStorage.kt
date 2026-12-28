package dev.splitgrid.remote.state

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File

interface ViewCachePersistence {
    suspend fun loadBytes(): ByteArray?
    suspend fun saveBytes(bytes: ByteArray?, epoch: Int)
    suspend fun clear(epoch: Int)
}

/**
 * Persists the serialized `ViewCache` blob in app-private storage with atomic rename and
 * epoch-gating so an in-flight write can never resurrect a signed-out account's cache.
 */
class CacheStorage(private val cacheDir: File) : ViewCachePersistence {
    private val mutex = Mutex()
    private var minEpoch = 0

    private val file: File
        get() = File(File(cacheDir, "view-cache"), "view-cache.json")

    override suspend fun loadBytes(): ByteArray? = withContext(Dispatchers.IO) {
        mutex.withLock {
            runCatching { if (file.exists()) file.readBytes() else null }.getOrNull()
        }
    }

    override suspend fun saveBytes(bytes: ByteArray?, epoch: Int) {
        withContext(Dispatchers.IO) {
            mutex.withLock {
                if (epoch < minEpoch) return@withLock
                if (bytes == null) {
                    runCatching { file.delete() }
                    return@withLock
                }
                runCatching {
                    val parent = file.parentFile ?: return@runCatching
                    if (!parent.exists()) parent.mkdirs()
                    val tmp = File(parent, "view-cache.json.tmp")
                    tmp.writeBytes(bytes)
                    if (!tmp.renameTo(file)) {
                        file.writeBytes(bytes)
                        tmp.delete()
                    }
                }
            }
        }
    }

    override suspend fun clear(epoch: Int) {
        withContext(Dispatchers.IO) {
            mutex.withLock {
                if (epoch > minEpoch) minEpoch = epoch
                runCatching { file.delete() }
            }
        }
    }
}

class InMemoryCacheStorage : ViewCachePersistence {
    private var minEpoch = 0
    private var data: ByteArray? = null

    override suspend fun loadBytes(): ByteArray? = data?.copyOf()
    override suspend fun saveBytes(bytes: ByteArray?, epoch: Int) {
        if (epoch < minEpoch) return
        data = bytes?.copyOf()
    }
    override suspend fun clear(epoch: Int) {
        if (epoch > minEpoch) minEpoch = epoch
        data = null
    }
}
