package dev.robi.link.ui

import android.app.Activity
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import dev.robi.link.crypto.KeystoreVault
import dev.robi.link.service.TransferForegroundService

class FilePickBridgeActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val info = KeystoreVault.loadPairing(this)
        if (info == null) {
            toastAndFinish("Pair Robi Link first")
            return
        }
        info.wipePsk()

        val picker = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        @Suppress("DEPRECATION")
        startActivityForResult(picker, REQ_PICK_FILE)
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != REQ_PICK_FILE || resultCode != RESULT_OK || data == null) {
            finish()
            return
        }
        val uris = ArrayList<Uri>()
        data.clipData?.let { cd ->
            for (i in 0 until cd.itemCount) {
                cd.getItemAt(i).uri?.let { uris.add(it) }
            }
        } ?: data.data?.let { uris.add(it) }

        if (uris.isEmpty()) {
            toastAndFinish("No file selected")
            return
        }
        val svc = Intent(this, TransferForegroundService::class.java).apply {
            action = TransferForegroundService.ACTION_SEND_FILES
            putParcelableArrayListExtra(TransferForegroundService.EXTRA_URIS, uris)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val clip = ClipData.newUri(contentResolver, "RobiLinkFiles", uris.first())
        for (i in 1 until uris.size) {
            clip.addItem(ClipData.Item(uris[i]))
        }
        svc.clipData = clip
        startForegroundService(svc)
        toastAndFinish("Sending ${uris.size} file(s)...")
    }

    private fun toastAndFinish(msg: String) {
        Toast.makeText(applicationContext, msg, Toast.LENGTH_SHORT).show()
        finish()
    }

    companion object {
        private const val REQ_PICK_FILE = 301
    }
}
