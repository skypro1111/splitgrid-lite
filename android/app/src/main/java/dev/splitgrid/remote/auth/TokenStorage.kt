package dev.splitgrid.remote.auth

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONObject
import uniffi.sg_remote_core.AuthUser
import uniffi.sg_remote_core.StoredAuth
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

interface TokenStore {
    fun load(): StoredAuth?
    fun save(auth: StoredAuth)
    fun clear()
}

/**
 * In-memory [TokenStore] useful for unit tests.
 */
class InMemoryTokenStore(initial: StoredAuth? = null) : TokenStore {
    @Volatile
    private var current: StoredAuth? = initial

    override fun load(): StoredAuth? = current
    override fun save(auth: StoredAuth) {
        current = auth
    }
    override fun clear() {
        current = null
    }
}

/**
 * Encrypts [StoredAuth] using an Android Keystore AES-256-GCM secret key and stores
 * the base64(iv + ciphertext) blob in private SharedPreferences.
 */
class KeystoreTokenStore(context: Context) : TokenStore {
    private val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun load(): StoredAuth? {
        val blob = prefs.getString(KEY_BLOB, null) ?: return null
        return runCatching {
            val raw = Base64.decode(blob, Base64.NO_WRAP)
            if (raw.size <= GCM_IV_LEN) return null
            val iv = raw.copyOfRange(0, GCM_IV_LEN)
            val cipherBytes = raw.copyOfRange(GCM_IV_LEN, raw.size)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(GCM_TAG_BITS, iv))
            val json = String(cipher.doFinal(cipherBytes), Charsets.UTF_8)
            decodeStoredAuth(json)
        }.getOrNull()
    }

    override fun save(auth: StoredAuth) {
        val json = encodeStoredAuth(auth).toByteArray(Charsets.UTF_8)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
        val iv = cipher.iv
        val encrypted = cipher.doFinal(json)
        val combined = ByteArray(iv.size + encrypted.size)
        System.arraycopy(iv, 0, combined, 0, iv.size)
        System.arraycopy(encrypted, 0, combined, iv.size, encrypted.size)
        val encoded = Base64.encodeToString(combined, Base64.NO_WRAP)
        prefs.edit().putString(KEY_BLOB, encoded).apply()
    }

    override fun clear() {
        prefs.edit().remove(KEY_BLOB).apply()
    }

    private fun getOrCreateKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        (ks.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        gen.init(spec)
        return gen.generateKey()
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "dev.splitgrid.remote.auth.aesgcm"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_IV_LEN = 12
        private const val GCM_TAG_BITS = 128
        private const val PREFS_NAME = "sg_secure_auth"
        private const val KEY_BLOB = "stored_auth_v1"

        internal fun encodeStoredAuth(auth: StoredAuth): String {
            val userObj = JSONObject().apply {
                put("id", auth.user.id)
                put("email", auth.user.email)
                if (auth.user.firstName != null) put("firstName", auth.user.firstName)
                if (auth.user.lastName != null) put("lastName", auth.user.lastName)
            }
            return JSONObject().apply {
                put("accessToken", auth.accessToken)
                put("refreshToken", auth.refreshToken)
                put("user", userObj)
            }.toString()
        }

        internal fun decodeStoredAuth(json: String): StoredAuth? {
            val obj = JSONObject(json)
            val access = obj.optString("accessToken").takeIf { it.isNotEmpty() } ?: return null
            val refresh = obj.optString("refreshToken").takeIf { it.isNotEmpty() } ?: return null
            val u = obj.optJSONObject("user") ?: return null
            return StoredAuth(
                accessToken = access,
                refreshToken = refresh,
                user = AuthUser(
                    id = u.optString("id"),
                    email = u.optString("email"),
                    firstName = if (u.has("firstName") && !u.isNull("firstName")) u.optString("firstName") else null,
                    lastName = if (u.has("lastName") && !u.isNull("lastName")) u.optString("lastName") else null,
                ),
            )
        }
    }
}
