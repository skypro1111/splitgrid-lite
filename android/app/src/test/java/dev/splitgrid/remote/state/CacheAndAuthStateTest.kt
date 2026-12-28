package dev.splitgrid.remote.state

import dev.splitgrid.remote.auth.AuthManager
import dev.splitgrid.remote.auth.InMemoryPkceStore
import dev.splitgrid.remote.auth.InMemoryTokenStore
import dev.splitgrid.remote.auth.KeystoreTokenStore
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.sg_remote_core.AuthUser
import uniffi.sg_remote_core.StoredAuth

class CacheAndAuthStateTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    @Test
    fun cacheStoragePersistsAndRespectsClearEpoch() = runTest {
        val storage = CacheStorage(tempFolder.root)
        assertNull(storage.loadBytes())

        val payload = """{"v":1}""".toByteArray()
        storage.saveBytes(payload, epoch = 1)
        assertArrayEquals(payload, storage.loadBytes())

        // Clearing at epoch 2 removes file and rejects stale epoch-1 saves.
        storage.clear(epoch = 2)
        assertNull(storage.loadBytes())
        storage.saveBytes(payload, epoch = 1)
        assertNull(storage.loadBytes())

        // Epoch 2 write succeeds again.
        storage.saveBytes(payload, epoch = 2)
        assertArrayEquals(payload, storage.loadBytes())
    }

    @Test
    fun storedAuthJsonSerializationRoundTrip() {
        val auth = StoredAuth(
            accessToken = "acc_123",
            refreshToken = "ref_456",
            user = AuthUser(
                id = "user_01",
                email = "dev@splitgrid.dev",
                firstName = "Split",
                lastName = "Grid",
            ),
        )
        val encoded = KeystoreTokenStore.encodeStoredAuth(auth)
        val decoded = KeystoreTokenStore.decodeStoredAuth(encoded)
        assertEquals(auth, decoded)
    }

    @Test
    fun authManagerRejectsMismatchedStateAndClearsOnSignOut() = runTest {
        val tokenStore = InMemoryTokenStore()
        val pkceStore = InMemoryPkceStore()
        val manager = AuthManager(tokenStore, pkceStore, OkHttpClient())

        val url = manager.beginLoginUrl()
        assertTrue(url.startsWith("https://api.workos.com/user_management/authorize?"))

        val bad = manager.completeCallback("splitgrid://callback?code=abc&state=wrong_state")
        assertTrue(bad.isFailure)

        val dummy = StoredAuth("a", "r", AuthUser("u", "e@x.com", null, null))
        tokenStore.save(dummy)
        assertTrue(manager.isSignedIn())
        manager.signOut()
        assertFalse(manager.isSignedIn())
        assertNull(tokenStore.load())
    }
}
