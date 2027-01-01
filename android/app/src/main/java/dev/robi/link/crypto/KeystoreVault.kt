package dev.robi.link.crypto

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import dev.robi.link.net.PairingInfo
import dev.robi.link.net.PairingUri
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

object KeystoreVault {
    private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
    private const val KEY_ALIAS = "robi_link_master_v1"
    private const val CRED_FILE = "link_cred.bin"
    private const val META_FILE = "link_meta.json"
    private const val GCM_IV_LEN = 12
    private const val GCM_TAG_BITS = 128

    private fun getOrCreateMasterKey(): SecretKey {
        val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        (ks.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return it }

        fun generate(strongBox: Boolean): SecretKey {
            val spec = KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setIsStrongBoxBacked(strongBox)
                .build()
            return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER).run {
                init(spec)
                generateKey()
            }
        }

        return try {
            generate(strongBox = true)
        } catch (_: StrongBoxUnavailableException) {
            generate(strongBox = false)
        } catch (_: Exception) {
            generate(strongBox = false)
        }
    }

    private fun credFile(context: Context): File = File(context.noBackupFilesDir, CRED_FILE)
    private fun metaFile(context: Context): File = File(context.noBackupFilesDir, META_FILE)

    fun savePairing(context: Context, info: PairingInfo) {
        val key = getOrCreateMasterKey()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val iv = cipher.iv
        require(iv.size == GCM_IV_LEN) { "Unexpected GCM IV length" }
        val ctWithTag = cipher.doFinal(info.psk)
        val packed = ByteArray(iv.size + ctWithTag.size)
        System.arraycopy(iv, 0, packed, 0, iv.size)
        System.arraycopy(ctWithTag, 0, packed, iv.size, ctWithTag.size)
        credFile(context).writeBytes(packed)

        val meta = JSONObject()
            .put("ip", info.ip)
            .put("port", info.port)
            .put("fp", info.fingerprint)
            .put("pcName", info.pcName)
        metaFile(context).writeText(meta.toString(), Charsets.UTF_8)
    }

    fun loadPairing(context: Context): PairingInfo? {
        val cf = credFile(context)
        val mf = metaFile(context)
        if (!cf.exists() || !mf.exists()) return null
        return try {
            val packed = cf.readBytes()
            if (packed.size < GCM_IV_LEN + 32 + 16) return null
            val iv = packed.copyOfRange(0, GCM_IV_LEN)
            val ctWithTag = packed.copyOfRange(GCM_IV_LEN, packed.size)
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
            val key = (ks.getKey(KEY_ALIAS, null) as? SecretKey) ?: return null
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, iv))
            val psk = cipher.doFinal(ctWithTag)
            if (psk.size != 32) {
                psk.fill(0)
                return null
            }
            val meta = JSONObject(mf.readText(Charsets.UTF_8))
            val ip = meta.getString("ip")
            val port = meta.getInt("port")
            val fp = meta.getString("fp")
            val pcName = meta.optString("pcName", "Robi-PC")
            if (!PairingUri.isRfc1918Ipv4(ip) || port !in 1024..65535) {
                psk.fill(0)
                return null
            }
            PairingInfo(ip, port, psk, fp, pcName)
        } catch (_: Exception) {
            null
        }
    }

    fun updateIp(context: Context, newIp: String): Boolean {
        val trimmed = newIp.trim()
        if (!PairingUri.isRfc1918Ipv4(trimmed)) return false
        val mf = metaFile(context)
        if (!mf.exists()) return false
        val meta = JSONObject(mf.readText(Charsets.UTF_8))
        meta.put("ip", trimmed)
        mf.writeText(meta.toString(), Charsets.UTF_8)
        return true
    }

    fun clear(context: Context) {
        credFile(context).delete()
        metaFile(context).delete()
        try {
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
            if (ks.containsAlias(KEY_ALIAS)) {
                ks.deleteEntry(KEY_ALIAS)
            }
        } catch (_: Exception) {
            // Keystore cleanup best-effort.
        }
    }
}
