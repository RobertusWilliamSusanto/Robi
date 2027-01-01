package dev.robi.link.ui

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import dev.robi.link.crypto.KeystoreVault
import dev.robi.link.net.LinkClient
import dev.robi.link.net.PairingInfo
import dev.robi.link.net.PairingUri
import dev.robi.link.service.TransferForegroundService
import java.util.concurrent.Executors

class MainActivity : Activity() {
    private val executor = Executors.newSingleThreadExecutor()
    private lateinit var statusView: TextView
    private lateinit var detailView: TextView
    private lateinit var pairActionsBox: LinearLayout
    private lateinit var activeActionsBox: LinearLayout
    private lateinit var liveLinkBtn: Button
    private lateinit var hyperOsBanner: LinearLayout

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(buildUi())
        refreshStatus()
    }

    override fun onDestroy() {
        executor.shutdownNow()
        super.onDestroy()
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_SCAN_QR && resultCode == RESULT_OK) {
            val raw = data?.getStringExtra(QrScanActivity.EXTRA_URI) ?: return
            handlePairingUri(raw)
        }
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    private fun roundedBg(color: Int, radiusDp: Int): GradientDrawable = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(radiusDp).toFloat()
    }

    private fun makeButton(label: String, bgHex: String, onClick: () -> Unit): Button =
        Button(this).apply {
            text = label
            isAllCaps = false
            setTextColor(Color.parseColor("#F4F4F6"))
            textSize = 15f
            background = roundedBg(Color.parseColor(bgHex), 12)
            setPadding(dp(16), dp(14), dp(16), dp(14))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply {
                bottomMargin = dp(10)
            }
            setOnClickListener { onClick() }
        }

    private fun buildUi(): ScrollView {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.parseColor("#0F1115"))
            setPadding(dp(20), dp(28), dp(20), dp(28))
        }

        val title = TextView(this).apply {
            text = "Robi Link"
            textSize = 26f
            setTextColor(Color.parseColor("#F4F4F6"))
        }
        val subtitle = TextView(this).apply {
            text = "LAN-only encrypted companion (0% idle background)"
            textSize = 13f
            setTextColor(Color.parseColor("#A8A8B3"))
            setPadding(0, dp(4), 0, dp(18))
        }
        root.addView(title)
        root.addView(subtitle)

        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedBg(Color.parseColor("#181B22"), 16)
            setPadding(dp(18), dp(16), dp(18), dp(16))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply {
                bottomMargin = dp(18)
            }
        }
        statusView = TextView(this).apply {
            textSize = 16f
            setTextColor(Color.parseColor("#F4F4F6"))
        }
        detailView = TextView(this).apply {
            textSize = 13f
            setTextColor(Color.parseColor("#A8A8B3"))
            setPadding(0, dp(6), 0, 0)
        }
        card.addView(statusView)
        card.addView(detailView)
        root.addView(card)

        pairActionsBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        pairActionsBox.addView(makeButton("Scan QR from Robi", "#2563EB") {
            startActivityForResult(Intent(this, QrScanActivity::class.java), REQ_SCAN_QR)
        })
        pairActionsBox.addView(makeButton("Paste Pairing URI", "#232732") { showPasteUriDialog() })
        root.addView(pairActionsBox)

        activeActionsBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        activeActionsBox.addView(makeButton("Push Clipboard to PC", "#2563EB") {
            startActivity(Intent(this, ClipboardBridgeActivity::class.java))
        })
        activeActionsBox.addView(makeButton("Pull Clipboard from PC", "#232732") { pullClipboardFromPc() })
        liveLinkBtn = makeButton("Start Live Link (Receive PC Push & Files)", "#1E3A5F") {
            toggleLiveLink()
        }
        activeActionsBox.addView(liveLinkBtn)

        hyperOsBanner = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedBg(Color.parseColor("#3B2F1D"), 12)
            setPadding(dp(14), dp(12), dp(14), dp(12))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply {
                bottomMargin = dp(10)
            }
            visibility = LinearLayout.GONE
        }
        hyperOsBanner.addView(TextView(this).apply {
            text = "Xiaomi/HyperOS battery tip: allow No restrictions for uninterrupted Live Link."
            textSize = 12f
            setTextColor(Color.parseColor("#F5DFB0"))
        })
        hyperOsBanner.addView(makeButton("Open App Battery Settings", "#5B4523") {
            startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                    data = Uri.fromParts("package", packageName, null)
                },
            )
        })
        activeActionsBox.addView(hyperOsBanner)

        activeActionsBox.addView(makeButton("Update IP (DHCP)", "#232732") { showUpdateIpDialog() })
        activeActionsBox.addView(makeButton("Test Connection", "#232732") { testConnection() })
        activeActionsBox.addView(makeButton("Re-pair (Scan QR)", "#232732") {
            startActivityForResult(Intent(this, QrScanActivity::class.java), REQ_SCAN_QR)
        })
        activeActionsBox.addView(makeButton("Unpair & Clear Key", "#3B1D24") { unpair() })
        root.addView(activeActionsBox)

        val hint = TextView(this).apply {
            text = "Tip: Add the \"Push Clip to PC\" Quick Settings tile for one-tap clipboard sync."
            textSize = 12f
            gravity = Gravity.CENTER_HORIZONTAL
            setTextColor(Color.parseColor("#7D808C"))
            setPadding(0, dp(10), 0, 0)
        }
        root.addView(hint)

        return ScrollView(this).apply {
            setBackgroundColor(Color.parseColor("#0F1115"))
            addView(root)
        }
    }

    private fun refreshStatus() {
        val paired = KeystoreVault.loadPairing(this)
        if (paired == null) {
            statusView.text = "Not paired"
            detailView.text = "On Windows, open Robi tray -> Robi Link -> Pair Phone (QR)."
            activeActionsBox.visibility = LinearLayout.GONE
        } else {
            statusView.text = "Paired: ${paired.pcName}"
            detailView.text = "${paired.ip}:${paired.port}  |  FP: ${paired.fingerprint}"
            activeActionsBox.visibility = LinearLayout.VISIBLE
            updateLiveLinkUi()
            paired.wipePsk()
        }
    }

    private fun isXiaomiFamily(): Boolean {
        val m = Build.MANUFACTURER.lowercase()
        return m.contains("xiaomi") || m.contains("redmi") || m.contains("poco")
    }

    private fun updateLiveLinkUi() {
        val active = TransferForegroundService.isLiveLinkRunning
        liveLinkBtn.text = if (active) {
            "Disconnect Live Link"
        } else {
            "Start Live Link (Receive PC Push & Files)"
        }
        hyperOsBanner.visibility = if (active && isXiaomiFamily()) {
            LinearLayout.VISIBLE
        } else {
            LinearLayout.GONE
        }
    }

    private fun toggleLiveLink() {
        if (TransferForegroundService.isLiveLinkRunning) {
            startService(
                Intent(this, TransferForegroundService::class.java).apply {
                    action = TransferForegroundService.ACTION_CANCEL
                },
            )
            liveLinkBtn.postDelayed({ updateLiveLinkUi() }, 200)
            return
        }
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIF)
            return
        }
        startForegroundService(
            Intent(this, TransferForegroundService::class.java).apply {
                action = TransferForegroundService.ACTION_LIVE_LINK
            },
        )
        liveLinkBtn.postDelayed({ updateLiveLinkUi() }, 200)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQ_NOTIF) {
            if (grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED) {
                toggleLiveLink()
            } else {
                toast("Notification permission needed for Live Link status")
            }
        }
    }

    private fun showPasteUriDialog() {
        val input = EditText(this).apply {
            hint = "robilink://v1?..."
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
        }
        AlertDialog.Builder(this)
            .setTitle("Paste Pairing URI")
            .setView(input)
            .setPositiveButton("Pair") { _, _ -> handlePairingUri(input.text.toString()) }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun showUpdateIpDialog() {
        val current = KeystoreVault.loadPairing(this) ?: return
        val currentIp = current.ip
        current.wipePsk()

        val input = EditText(this).apply {
            setText(currentIp)
            hint = "192.168.1.x"
            inputType = InputType.TYPE_CLASS_TEXT
        }
        AlertDialog.Builder(this)
            .setTitle("Update PC LAN IP")
            .setMessage("Change only the IPv4 address without unpairing (RFC 1918).")
            .setView(input)
            .setPositiveButton("Save") { _, _ ->
                val newIp = input.text.toString().trim()
                if (KeystoreVault.updateIp(this, newIp)) {
                    toast("IP updated to $newIp")
                    refreshStatus()
                } else {
                    toast("Invalid private LAN IPv4 (RFC 1918)")
                }
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun handlePairingUri(raw: String) {
        val info: PairingInfo = try {
            PairingUri.parse(raw)
        } catch (e: Exception) {
            toast("Invalid QR/URI: ${e.message}")
            return
        }
        toast("Verifying pairing...")
        executor.execute {
            val res = LinkClient.verifyPairing(info)
            runOnUiThread {
                if (res.isSuccess) {
                    KeystoreVault.savePairing(this, info)
                    info.wipePsk()
                    toast("Paired successfully")
                    refreshStatus()
                } else {
                    info.wipePsk()
                    toast("Pairing failed: ${res.exceptionOrNull()?.message}")
                }
            }
        }
    }

    private fun pullClipboardFromPc() {
        val info = KeystoreVault.loadPairing(this) ?: run {
            toast("Not paired")
            return
        }
        executor.execute {
            val res = LinkClient.pullClipboard(info)
            info.wipePsk()
            runOnUiThread {
                res.onSuccess { text ->
                    if (text.isNullOrEmpty()) {
                        toast("PC staged clipboard is empty")
                    } else {
                        val cm = getSystemService(CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Robi Link", text))
                        toast("Pulled from PC")
                    }
                }.onFailure { err ->
                    toast("Pull failed: ${err.message}")
                }
            }
        }
    }

    private fun testConnection() {
        val info = KeystoreVault.loadPairing(this) ?: return
        executor.execute {
            val res = LinkClient.verifyPairing(info)
            info.wipePsk()
            runOnUiThread {
                if (res.isSuccess) {
                    toast("Connection OK")
                } else {
                    toast("Failed: ${res.exceptionOrNull()?.message}")
                }
            }
        }
    }

    private fun unpair() {
        KeystoreVault.clear(this)
        toast("Unpaired and key removed")
        refreshStatus()
    }

    private fun toast(msg: String) {
        Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
    }

    companion object {
        private const val REQ_SCAN_QR = 100
        private const val REQ_NOTIF = 101
    }
}
