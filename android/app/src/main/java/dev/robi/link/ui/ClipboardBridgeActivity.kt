package dev.robi.link.ui

import android.app.Activity
import android.content.ClipboardManager
import android.os.Bundle
import android.widget.Toast
import dev.robi.link.crypto.KeystoreVault
import dev.robi.link.net.LinkClient
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Transparent 1-frame activity so Android 10+ grants window focus to read primaryClip legally.
 */
class ClipboardBridgeActivity : Activity() {
    private val dispatched = AtomicBoolean(false)
    private val executor = Executors.newSingleThreadExecutor()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || !dispatched.compareAndSet(false, true)) return

        val cm = getSystemService(CLIPBOARD_SERVICE) as ClipboardManager
        val text = cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString().orEmpty()
        if (text.isEmpty()) {
            toastAndFinish("Clipboard has no text")
            return
        }
        val info = KeystoreVault.loadPairing(this)
        if (info == null) {
            toastAndFinish("Pair Robi Link first")
            return
        }
        executor.execute {
            val res = LinkClient.pushClipboard(info, text)
            info.wipePsk()
            runOnUiThread {
                if (res.isSuccess) {
                    toastAndFinish("Sent clipboard to PC")
                } else {
                    toastAndFinish("Send failed: ${res.exceptionOrNull()?.message}")
                }
            }
        }
    }

    override fun onDestroy() {
        executor.shutdownNow()
        super.onDestroy()
    }

    private fun toastAndFinish(msg: String) {
        Toast.makeText(applicationContext, msg, Toast.LENGTH_SHORT).show()
        finish()
    }
}
