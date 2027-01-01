package dev.robi.link.ui

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import dev.robi.link.crypto.KeystoreVault
import dev.robi.link.net.LinkClient
import dev.robi.link.service.TransferForegroundService
import java.util.concurrent.Executors

class ShareReceiveActivity : Activity() {
    private val executor = Executors.newSingleThreadExecutor()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val info = KeystoreVault.loadPairing(this)
        if (info == null) {
            toastAndFinish("Pair Robi Link first")
            return
        }
        info.wipePsk()

        when (intent?.action) {
            Intent.ACTION_SEND -> {
                if (intent.type == "text/plain") {
                    val text = intent.getStringExtra(Intent.EXTRA_TEXT).orEmpty()
                    if (text.isNotEmpty()) {
                        sendText(text)
                        return
                    }
                }
                val uri: Uri? = if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (uri != null) {
                    startFileTransfer(arrayListOf(uri))
                } else {
                    toastAndFinish("Nothing supported to send")
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val uris: ArrayList<Uri>? = if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
                if (!uris.isNullOrEmpty()) {
                    startFileTransfer(uris)
                } else {
                    toastAndFinish("No files selected")
                }
            }
            else -> toastAndFinish("Unsupported share action")
        }
    }

    private fun startFileTransfer(uris: ArrayList<Uri>) {
        val svc = Intent(this, TransferForegroundService::class.java).apply {
            action = TransferForegroundService.ACTION_SEND_FILES
            putParcelableArrayListExtra(TransferForegroundService.EXTRA_URIS, uris)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val clip = android.content.ClipData.newUri(contentResolver, "RobiLinkFiles", uris.first())
        for (i in 1 until uris.size) {
            clip.addItem(android.content.ClipData.Item(uris[i]))
        }
        svc.clipData = clip
        startForegroundService(svc)
        toastAndFinish("Sending ${uris.size} file(s)...")
    }

    private fun sendText(text: String) {
        val info = KeystoreVault.loadPairing(this) ?: run {
            toastAndFinish("Pair Robi Link first")
            return
        }
        executor.execute {
            val res = LinkClient.pushClipboard(info, text)
            info.wipePsk()
            runOnUiThread {
                if (res.isSuccess) {
                    toastAndFinish("Sent shared text to PC")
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
