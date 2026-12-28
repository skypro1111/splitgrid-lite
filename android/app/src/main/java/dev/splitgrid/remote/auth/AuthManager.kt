package dev.splitgrid.remote.auth

import android.content.Context
import android.net.Uri
import androidx.browser.customtabs.CustomTabsIntent
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import uniffi.sg_remote_core.AuthUser
import uniffi.sg_remote_core.LoginException
import uniffi.sg_remote_core.Pkce
import uniffi.sg_remote_core.StoredAuth
import uniffi.sg_remote_core.TokenException
import uniffi.sg_remote_core.buildAuthorizeUrl
import uniffi.sg_remote_core.buildTokenExchangeBody
import uniffi.sg_remote_core.buildTokenRefreshBody
import uniffi.sg_remote_core.classifyTokenResponse
import uniffi.sg_remote_core.codeFromCallback
import uniffi.sg_remote_core.generatePkce
import uniffi.sg_remote_core.needsRefresh
import uniffi.sg_remote_core.parseTokensResponse
import uniffi.sg_remote_core.pkceFrom
import uniffi.sg_remote_core.workosTokenUrl

sealed class AccessTokenResult {
    data class Ok(val token: String) : AccessTokenResult()
    data class Terminal(val reason: String) : AccessTokenResult()
    data class Transient(val reason: String) : AccessTokenResult()
}

interface PkceStore {
    fun save(pkce: Pkce)
    fun load(): Pkce?
    fun clear()
}

class InMemoryPkceStore : PkceStore {
    @Volatile
    private var current: Pkce? = null
    override fun save(pkce: Pkce) { current = pkce }
    override fun load(): Pkce? = current
    override fun clear() { current = null }
}

class PrefsPkceStore(context: Context) : PkceStore {
    private val prefs = context.applicationContext.getSharedPreferences("sg_auth_pkce", Context.MODE_PRIVATE)
    override fun save(pkce: Pkce) {
        prefs.edit()
            .putString("verifier", pkce.verifier)
            .putString("state", pkce.state)
            .apply()
    }
    override fun load(): Pkce? {
        val v = prefs.getString("verifier", null) ?: return null
        val s = prefs.getString("state", null) ?: return null
        return pkceFrom(v, s)
    }
    override fun clear() {
        prefs.edit().clear().apply()
    }
}

/**
 * WorkOS OAuth2 PKCE authentication manager backed by `sg-remote-core` and Android Custom Tabs.
 */
class AuthManager(
    private val tokenStore: TokenStore,
    private val pkceStore: PkceStore,
    private val http: OkHttpClient,
    private val redirectUri: String = REDIRECT_URI,
    private val nowSecsProvider: () -> Double = { System.currentTimeMillis() / 1000.0 },
) {
    private val refreshMutex = Mutex()
    @Volatile
    private var cachedAuth: StoredAuth? = null

    fun currentAuth(): StoredAuth? {
        return cachedAuth ?: tokenStore.load().also { cachedAuth = it }
    }

    fun isSignedIn(): Boolean = currentAuth() != null

    fun currentUser(): AuthUser? = currentAuth()?.user

    /**
     * Generates fresh PKCE parameters, persists them in [pkceStore] across activity recreation,
     * and returns the WorkOS authorize URL.
     */
    fun beginLoginUrl(): String {
        val pkce = generatePkce()
        pkceStore.save(pkce)
        return buildAuthorizeUrl(clientId = null, redirectUri = redirectUri, pkce = pkce)
    }

    /** Launches WorkOS AuthKit inside a Chrome Custom Tab. */
    fun launchCustomTab(context: Context): String {
        val url = beginLoginUrl()
        val intent = CustomTabsIntent.Builder()
            .setShowTitle(true)
            .build()
        intent.launchUrl(context, Uri.parse(url))
        return url
    }

    /**
     * Handles the `splitgrid://callback?...` deep link, validates PKCE state, exchanges the code
     * for WorkOS access + refresh tokens, and persists them in [tokenStore].
     */
    suspend fun completeCallback(callbackUrl: String): Result<StoredAuth> {
        val pkce = pkceStore.load()
            ?: return Result.failure(IllegalStateException("No active login session. Try signing in again."))
        val code = try {
            codeFromCallback(callbackUrl, pkce, redirectUri)
        } catch (e: LoginException.UnknownState) {
            return Result.failure(IllegalStateException("The sign-in response didn't match this login. Try again."))
        } catch (e: LoginException.Denied) {
            val msg = if (e.reason == "access_denied") "Sign-in was cancelled." else "Sign-in failed: ${e.reason}."
            return Result.failure(IllegalStateException(msg))
        }
        pkceStore.clear()

        val body = buildTokenExchangeBody(clientId = null, code = code, verifier = pkce.verifier)
        return when (val res = postTokenRequest(body, previousUser = null)) {
            is TokenPostOutcome.Success -> {
                cachedAuth = res.auth
                tokenStore.save(res.auth)
                Result.success(res.auth)
            }
            is TokenPostOutcome.Terminal -> {
                Result.failure(IllegalStateException("WorkOS refused the sign-in (${res.reason}). Try again."))
            }
            is TokenPostOutcome.Transient -> {
                Result.failure(IllegalStateException("Couldn't reach WorkOS (${res.reason}). Check your connection and try again."))
            }
        }
    }

    /**
     * Returns a valid access token, refreshing through WorkOS (serialized via [refreshMutex])
     * when expired or when [forceRefresh] is true.
     */
    suspend fun accessToken(forceRefresh: Boolean = false): AccessTokenResult {
        val current = currentAuth() ?: return AccessTokenResult.Terminal("Not signed in")
        if (!forceRefresh && !needsRefresh(current.accessToken, nowSecsProvider())) {
            return AccessTokenResult.Ok(current.accessToken)
        }
        return refreshMutex.withLock {
            val latest = currentAuth() ?: return@withLock AccessTokenResult.Terminal("Not signed in")
            if (!forceRefresh && !needsRefresh(latest.accessToken, nowSecsProvider())) {
                return@withLock AccessTokenResult.Ok(latest.accessToken)
            }
            val body = buildTokenRefreshBody(clientId = null, refreshToken = latest.refreshToken)
            when (val res = postTokenRequest(body, previousUser = latest.user)) {
                is TokenPostOutcome.Success -> {
                    cachedAuth = res.auth
                    tokenStore.save(res.auth)
                    AccessTokenResult.Ok(res.auth.accessToken)
                }
                is TokenPostOutcome.Terminal -> {
                    signOut()
                    AccessTokenResult.Terminal(res.reason)
                }
                is TokenPostOutcome.Transient -> {
                    AccessTokenResult.Transient(res.reason)
                }
            }
        }
    }

    fun signOut() {
        cachedAuth = null
        tokenStore.clear()
        pkceStore.clear()
    }

    private sealed class TokenPostOutcome {
        data class Success(val auth: StoredAuth) : TokenPostOutcome()
        data class Terminal(val reason: String) : TokenPostOutcome()
        data class Transient(val reason: String) : TokenPostOutcome()
    }

    private suspend fun postTokenRequest(jsonBody: String, previousUser: AuthUser?): TokenPostOutcome =
        withContext(Dispatchers.IO) {
            val req = Request.Builder()
                .url(workosTokenUrl())
                .post(jsonBody.toRequestBody(JSON_MEDIA_TYPE))
                .header("Accept", "application/json")
                .build()
            val response = try {
                http.newCall(req).execute()
            } catch (e: Exception) {
                return@withContext TokenPostOutcome.Transient(e.localizedMessage ?: "network error")
            }
            response.use { resp ->
                val bytes = resp.body?.bytes() ?: ByteArray(0)
                val classified = classifyTokenResponse(resp.code, bytes)
                if (classified != null) {
                    return@withContext when (classified) {
                        is TokenException.Terminal -> TokenPostOutcome.Terminal(classified.reason)
                        is TokenException.Transient -> TokenPostOutcome.Transient(classified.reason)
                    }
                }
                try {
                    val auth = parseTokensResponse(bytes, previousUser)
                    TokenPostOutcome.Success(auth)
                } catch (e: TokenException.Terminal) {
                    TokenPostOutcome.Terminal(e.reason)
                } catch (e: TokenException.Transient) {
                    TokenPostOutcome.Transient(e.reason)
                }
            }
        }

    companion object {
        const val REDIRECT_URI = "splitgrid://callback"
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
    }
}
