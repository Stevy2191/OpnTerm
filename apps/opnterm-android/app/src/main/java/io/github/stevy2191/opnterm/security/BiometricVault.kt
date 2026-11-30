// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.security

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import androidx.fragment.app.FragmentActivity
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Fingerprint / face unlock of the vault.
 *
 * The master password is encrypted with an AES key that lives in the
 * Android Keystore (in secure hardware where the phone has it) and can only
 * be used right after a strong biometric check. The key is destroyed when
 * the phone's fingerprints change, which turns this off until the password
 * is typed again. Nothing usable is stored without the biometric check.
 */
class BiometricVault(private val context: Context) {
    private val prefs = context.getSharedPreferences("biometric", Context.MODE_PRIVATE)

    /** The phone has a strong biometric enrolled. */
    fun available(): Boolean =
        BiometricManager.from(context).canAuthenticate(BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS

    val enabled: Boolean get() = prefs.contains(KEY_DATA) && keyExists()

    /** Asks for the biometric, then stores `password` encrypted. */
    fun enable(activity: FragmentActivity, password: String, done: (Result<Unit>) -> Unit) {
        val cipher = try {
            Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.ENCRYPT_MODE, newKey()) }
        } catch (e: Exception) {
            done(Result.failure(e))
            return
        }
        prompt(activity, "Turn on fingerprint unlock", cipher) { result ->
            done(
                result.mapCatching { c ->
                    val data = c.doFinal(password.toByteArray(Charsets.UTF_8))
                    prefs.edit {
                        putString(KEY_IV, Base64.encodeToString(c.iv, Base64.NO_WRAP))
                        putString(KEY_DATA, Base64.encodeToString(data, Base64.NO_WRAP))
                    }
                },
            )
        }
    }

    /** Asks for the biometric and hands back the master password. */
    fun unlock(activity: FragmentActivity, done: (Result<String>) -> Unit) {
        val iv = prefs.getString(KEY_IV, null)
        val data = prefs.getString(KEY_DATA, null)
        if (iv == null || data == null) {
            done(Result.failure(IllegalStateException("Fingerprint unlock is off")))
            return
        }
        val cipher = try {
            Cipher.getInstance(TRANSFORMATION).apply {
                init(Cipher.DECRYPT_MODE, existingKey(), GCMParameterSpec(128, Base64.decode(iv, Base64.NO_WRAP)))
            }
        } catch (e: KeyPermanentlyInvalidatedException) {
            disable()
            done(Result.failure(IllegalStateException("Fingerprints changed: unlock with your password to turn it on again")))
            return
        } catch (e: Exception) {
            done(Result.failure(e))
            return
        }
        prompt(activity, "Unlock OpnTerm", cipher) { result ->
            done(result.mapCatching { c -> String(c.doFinal(Base64.decode(data, Base64.NO_WRAP)), Charsets.UTF_8) })
        }
    }

    fun disable() {
        prefs.edit { clear() }
        runCatching { keyStore().deleteEntry(ALIAS) }
    }

    private fun prompt(activity: FragmentActivity, title: String, cipher: Cipher, done: (Result<Cipher>) -> Unit) {
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setNegativeButtonText("Use password")
            .setAllowedAuthenticators(BIOMETRIC_STRONG)
            .build()
        val callback = object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val c = result.cryptoObject?.cipher
                done(if (c != null) Result.success(c) else Result.failure(IllegalStateException("No cipher")))
            }

            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                done(Result.failure(Cancelled(errString.toString())))
            }
        }
        BiometricPrompt(activity, ContextCompat.getMainExecutor(activity), callback)
            .authenticate(info, BiometricPrompt.CryptoObject(cipher))
    }

    private fun keyStore() = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }

    private fun keyExists() = runCatching { keyStore().containsAlias(ALIAS) }.getOrDefault(false)

    private fun existingKey(): SecretKey = keyStore().getKey(ALIAS, null) as SecretKey

    private fun newKey(): SecretKey {
        runCatching { keyStore().deleteEntry(ALIAS) }
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
            .apply {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    // Every use needs a fresh strong biometric check.
                    setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
                } else {
                    @Suppress("DEPRECATION")
                    setUserAuthenticationValidityDurationSeconds(-1)
                }
            }
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
            .apply { init(spec) }
            .generateKey()
    }

    /** The user closed the prompt or chose "Use password". */
    class Cancelled(message: String) : Exception(message)

    private companion object {
        const val ANDROID_KEYSTORE = "AndroidKeyStore"
        const val ALIAS = "opnterm_vault_unlock"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val KEY_IV = "iv"
        const val KEY_DATA = "data"
    }
}
