package android.security.keystore

import java.io.InputStream
import java.io.OutputStream
import java.security.Key
import java.security.KeyStoreSpi
import java.security.Provider
import java.security.ProviderException
import java.security.SecureRandom
import java.security.UnrecoverableKeyException
import java.security.cert.Certificate
import java.security.spec.AlgorithmParameterSpec
import java.util.Collections
import java.util.Date
import javax.crypto.KeyGeneratorSpi
import javax.crypto.SecretKey
import javax.crypto.spec.SecretKeySpec

class StrongBoxUnavailableException : ProviderException()

object KeyProperties {
    const val KEY_ALGORITHM_AES = "AES"
    const val BLOCK_MODE_GCM = "GCM"
    const val ENCRYPTION_PADDING_NONE = "NoPadding"
    const val PURPOSE_ENCRYPT = 1
    const val PURPOSE_DECRYPT = 2
}

class KeyGenParameterSpec private constructor(val alias: String, val bits: Int, val strongBox: Boolean) : AlgorithmParameterSpec {
    class Builder(private val alias: String, private val purposes: Int) {
        private var bits = 0
        private var strongBox = false

        fun setKeySize(bits: Int) = apply { this.bits = bits }
        fun setBlockModes(vararg modes: String) = apply { check(modes.single() == KeyProperties.BLOCK_MODE_GCM) }
        fun setEncryptionPaddings(vararg paddings: String) =
            apply { check(paddings.single() == KeyProperties.ENCRYPTION_PADDING_NONE) }
        fun setRandomizedEncryptionRequired(required: Boolean) = apply { check(required) }
        // The app starts with the phone, when nobody has unlocked it.
        fun setUserAuthenticationRequired(required: Boolean) = apply { check(!required) }
        fun setUnlockedDeviceRequired(required: Boolean) = apply { check(!required) }
        fun setIsStrongBoxBacked(strongBox: Boolean) = apply { this.strongBox = strongBox }

        fun build(): KeyGenParameterSpec {
            check(purposes == KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            return KeyGenParameterSpec(alias, bits, strongBox)
        }
    }
}

/** The key store of a phone. Its keys really encrypt; that they never leave a real phone only a phone can show. */
class Phone : Provider("AndroidKeyStore", 1.0, "the key store of a phone") {
    init {
        put("KeyStore.AndroidKeyStore", Store::class.java.name)
        put("KeyGenerator.AES", Generator::class.java.name)
    }

    companion object {
        val keys = mutableMapOf<String, Key>()

        /** These cannot be used any more, although the key store works. */
        val broken = mutableSetOf<Key>()

        /** Like Android 11, the key store says that there is no key when it ends during a question. So often. */
        var falselyMissing = 0

        /** So many of the next calls fail, whatever they ask for. */
        var failures = 0

        fun mayFail() {
            if (failures > 0) {
                failures -= 1
                throw ProviderException("the key store does not answer")
            }
        }

        /** Why the separate security chip makes no key, if it makes none. */
        var strongBoxError: ProviderException? = null
        var lastWasStrongBox = false
    }

    class Generator : KeyGeneratorSpi() {
        private lateinit var spec: KeyGenParameterSpec

        override fun engineInit(random: SecureRandom?) = error("a key of a phone needs a description")
        override fun engineInit(bits: Int, random: SecureRandom?) = error("a key of a phone needs a description")
        override fun engineInit(spec: AlgorithmParameterSpec, random: SecureRandom?) {
            this.spec = spec as KeyGenParameterSpec
        }

        override fun engineGenerateKey(): SecretKey {
            mayFail()
            strongBoxError?.let { if (spec.strongBox) throw it }
            lastWasStrongBox = spec.strongBox
            val key = SecretKeySpec(ByteArray(spec.bits / 8).also { SecureRandom().nextBytes(it) }, "AES")
            keys[spec.alias] = key
            return key
        }
    }

    class Store : KeyStoreSpi() {
        override fun engineLoad(stream: InputStream?, password: CharArray?) = check(stream == null && password == null)
        override fun engineGetKey(alias: String, password: CharArray?): Key? {
            mayFail()
            if (falselyMissing > 0) {
                falselyMissing -= 1
                return null
            }
            return keys[alias].also { if (it in broken) throw UnrecoverableKeyException("the key is broken") }
        }

        /** Like Android, this hides that the key store fails. */
        override fun engineContainsAlias(alias: String) =
            try {
                mayFail()
                alias in keys
            } catch (e: ProviderException) {
                false
            }

        override fun engineIsKeyEntry(alias: String) = alias in keys
        override fun engineSize() = keys.size
        override fun engineAliases() = Collections.enumeration(keys.keys)
        override fun engineDeleteEntry(alias: String) {
            mayFail()
            keys.remove(alias)
        }

        override fun engineGetCertificateChain(alias: String): Array<Certificate>? = null
        override fun engineGetCertificate(alias: String): Certificate? = null
        override fun engineGetCertificateAlias(certificate: Certificate?): String? = null
        override fun engineIsCertificateEntry(alias: String) = false
        override fun engineGetCreationDate(alias: String): Date? = null
        override fun engineSetKeyEntry(alias: String, key: Key?, password: CharArray?, chain: Array<Certificate>?) = error("unused")
        override fun engineSetKeyEntry(alias: String, key: ByteArray?, chain: Array<Certificate>?) = error("unused")
        override fun engineSetCertificateEntry(alias: String, certificate: Certificate?) = error("unused")
        override fun engineStore(stream: OutputStream?, password: CharArray?) = error("unused")
    }
}
