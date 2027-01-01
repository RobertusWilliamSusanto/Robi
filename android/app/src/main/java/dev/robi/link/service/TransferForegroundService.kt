package dev.robi.link.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.widget.Toast
import dev.robi.link.crypto.KeystoreVault
import dev.robi.link.crypto.LinkCrypto
import dev.robi.link.net.AckPayload
import dev.robi.link.net.FileMetaPayload
import dev.robi.link.net.FileNameSanitizer
import dev.robi.link.net.LinkException
import dev.robi.link.net.LinkFrame
import dev.robi.link.net.LinkProtocol
import dev.robi.link.net.PairingUri
import dev.robi.link.net.RxChannel
import dev.robi.link.net.SessionKeys
import dev.robi.link.net.TxChannel
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

class TransferForegroundService : Service() {
    private val executor = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())
    private val cancelled = AtomicBoolean(false)
    @Volatile
    private var activeSocket: Socket? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        ensureChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_CANCEL -> {
                cancelled.set(true)
                closeActiveSocket()
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_SEND_FILES -> {
                @Suppress("DEPRECATION")
                val uris: ArrayList<Uri>? = if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableArrayListExtra(EXTRA_URIS, Uri::class.java)
                } else {
                    intent.getParcelableArrayListExtra(EXTRA_URIS)
                }
                if (uris.isNullOrEmpty()) {
                    stopSelf()
                    return START_NOT_STICKY
                }
                cancelled.set(false)
                promoteForeground("Sending ${uris.size} file(s)...")
                executor.execute { sendFilesTask(uris) }
            }
            ACTION_LIVE_LINK -> {
                cancelled.set(false)
                isLiveLinkRunning = true
                promoteForeground("Live Link active (waiting for PC push)")
                executor.execute { liveLinkTask() }
            }
            else -> stopSelf()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        isLiveLinkRunning = false
        cancelled.set(true)
        closeActiveSocket()
        executor.shutdownNow()
        super.onDestroy()
    }

    private fun closeActiveSocket() {
        try {
            activeSocket?.close()
        } catch (_: Exception) {
        }
        activeSocket = null
    }

    private fun ensureChannel() {
        val nm = getSystemService(NOTIFICATION_SERVICE) as NotificationManager
        val ch = NotificationChannel(
            CHANNEL_ID,
            "Robi Link Transfers",
            NotificationManager.IMPORTANCE_LOW,
        )
        nm.createNotificationChannel(ch)
    }

    private fun buildNotification(text: String): Notification {
        val cancelIntent = Intent(this, TransferForegroundService::class.java).apply {
            action = ACTION_CANCEL
        }
        val cancelPi = PendingIntent.getService(
            this,
            1,
            cancelIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val actionLabel = if (isLiveLinkRunning) "Disconnect" else "Cancel"
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_upload_done)
            .setContentTitle("Robi Link")
            .setContentText(text)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, actionLabel, cancelPi).build())
            .build()
    }

    private fun promoteForeground(text: String) {
        val notif = buildNotification(text)
        startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
    }

    private fun updateNotification(text: String) {
        val nm = getSystemService(NOTIFICATION_SERVICE) as NotificationManager
        nm.notify(NOTIF_ID, buildNotification(text))
    }

    private fun toast(msg: String) {
        mainHandler.post { Toast.makeText(applicationContext, msg, Toast.LENGTH_SHORT).show() }
    }

    private fun openSession(): Triple<Socket, SessionKeys, Pair<TxChannel, RxChannel>> {
        val cfg = KeystoreVault.loadPairing(this) ?: throw LinkException("Pair Robi Link first")
        try {
            if (!PairingUri.isRfc1918Ipv4(cfg.ip)) {
                throw LinkException("Rejected non-LAN IP")
            }
            val socket = Socket()
            activeSocket = socket
            socket.connect(InetSocketAddress(cfg.ip, cfg.port), 5_000)
            socket.tcpNoDelay = true
            socket.soTimeout = 10_000

            val cNonce = ByteArray(32)
            SecureRandom().nextBytes(cNonce)
            val out = socket.getOutputStream()
            out.write(LinkProtocol.buildClientHello(cfg.psk, cNonce))
            out.flush()

            val inp = socket.getInputStream()
            val resp = ByteArray(LinkProtocol.HANDSHAKE_LEN)
            LinkProtocol.readExact(inp, resp)
            val keys = LinkProtocol.verifyServerHello(cfg.psk, cNonce, resp)
            val tx = TxChannel(out, keys.keyC2s, LinkProtocol.DIR_C2S)
            val rx = RxChannel(inp, keys.keyS2c, LinkProtocol.DIR_S2C)
            return Triple(socket, keys, tx to rx)
        } finally {
            cfg.wipePsk()
        }
    }

    private fun resolveDisplayName(uri: Uri): String {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) {
                    val raw = c.getString(idx)
                    if (!raw.isNullOrBlank()) return raw
                }
            }
        }
        return "shared-${System.currentTimeMillis()}.bin"
    }

    private fun sendFilesTask(uris: List<Uri>) {
        var keys: SessionKeys? = null
        val chunkBuf = ByteArray(LinkProtocol.FILE_CHUNK_DATA_CAP)
        try {
            val (socket, sessionKeys, channels) = openSession()
            keys = sessionKeys
            val (tx, rx) = channels
            socket.soTimeout = 15_000

            for (uri in uris) {
                if (cancelled.get()) break
                val rawName = resolveDisplayName(uri)
                val safeName = try {
                    FileNameSanitizer.sanitize(rawName)
                } catch (_: Exception) {
                    "file-${System.currentTimeMillis()}.bin"
                }

                // Pass 1: SHA-256 + byte count using fixed 64 KB buffer (zero full-file RAM buffering).
                val md = MessageDigest.getInstance("SHA-256")
                var totalBytes = 0L
                contentResolver.openInputStream(uri)?.use { stream ->
                    while (!cancelled.get()) {
                        val n = stream.read(chunkBuf)
                        if (n <= 0) break
                        md.update(chunkBuf, 0, n)
                        totalBytes += n
                    }
                } ?: throw LinkException("Cannot read shared URI")

                if (cancelled.get() || totalBytes !in 1L..LinkProtocol.MAX_FILE_BYTES) {
                    throw LinkException("Invalid or cancelled file")
                }
                val shaHex = md.digest().joinToString("") { "%02x".format(it) }
                val transferId = SecureRandom().nextLong() and Long.MAX_VALUE

                val metaSeq = tx.writeFrame(
                    LinkFrame.FileMeta(
                        FileMetaPayload(
                            transferId = transferId,
                            filename = safeName,
                            sizeBytes = totalBytes,
                            sha256Hex = shaHex,
                        ),
                    ),
                )
                val ready = rx.readFrame().second
                if (ready !is LinkFrame.Ack || ready.payload.transferId != transferId || ready.payload.status != LinkProtocol.ACK_ACCEPTED_READY) {
                    throw LinkException("PC rejected $safeName")
                }

                // Pass 2: stream 64 KB chunks.
                var sent = 0L
                contentResolver.openInputStream(uri)?.use { stream ->
                    while (!cancelled.get()) {
                        val n = stream.read(chunkBuf)
                        if (n <= 0) break
                        val payload = if (n == chunkBuf.size) chunkBuf else chunkBuf.copyOf(n)
                        tx.writeFrame(LinkFrame.FileChunk(transferId, payload))
                        sent += n
                        if (sent % (512 * 1024) == 0L || sent == totalBytes) {
                            val pct = ((sent * 100) / totalBytes).toInt()
                            updateNotification("Sending $safeName ($pct%)")
                        }
                    }
                } ?: throw LinkException("Lost access to shared URI")

                val done = rx.readFrame().second
                if (done !is LinkFrame.Ack || done.payload.status != LinkProtocol.ACK_TRANSFER_COMPLETE) {
                    throw LinkException("Transfer verification failed for $safeName")
                }
                // Keep metaSeq referenced for traceability.
                if (metaSeq < 0L) break
            }
            if (!cancelled.get()) {
                toast("Sent ${uris.size} file(s) to PC")
            }
        } catch (e: Exception) {
            if (!cancelled.get()) toast("Transfer failed: ${e.message}")
        } finally {
            keys?.wipe()
            closeActiveSocket()
            stopSelf()
        }
    }

    private fun liveLinkTask() {
        var keys: SessionKeys? = null
        var pendingUri: Uri? = null
        var pendingOut: OutputStream? = null
        var pendingMeta: FileMetaPayload? = null
        var pendingHasher: MessageDigest? = null
        var pendingWritten = 0L

        fun cleanupPending() {
            try {
                pendingOut?.close()
            } catch (_: Exception) {
            }
            pendingOut = null
            pendingUri?.let {
                try {
                    contentResolver.delete(it, null, null)
                } catch (_: Exception) {
                }
            }
            pendingUri = null
            pendingMeta = null
            pendingHasher = null
            pendingWritten = 0L
        }

        try {
            val (socket, sessionKeys, channels) = openSession()
            keys = sessionKeys
            val (tx, rx) = channels
            socket.soTimeout = 0 // Block cleanly in read() with 0% idle CPU.
            socket.keepAlive = true

            while (!cancelled.get()) {
                val (seq, frame) = rx.readFrame()
                when (frame) {
                    is LinkFrame.ClipText -> {
                        mainHandler.post {
                            val cm = getSystemService(CLIPBOARD_SERVICE) as ClipboardManager
                            cm.setPrimaryClip(ClipData.newPlainText("Robi Link", frame.text))
                            toast("Clipboard updated from PC")
                        }
                        tx.writeFrame(LinkFrame.Ack(AckPayload(seq, 0L, LinkProtocol.ACK_OK)))
                    }
                    is LinkFrame.FileMeta -> {
                        if (pendingUri != null) {
                            tx.writeFrame(LinkFrame.Ack(AckPayload(seq, frame.meta.transferId, LinkProtocol.ACK_ERR_BUSY)))
                        } else {
                            val safeName = try {
                                FileNameSanitizer.sanitize(frame.meta.filename)
                            } catch (_: Exception) {
                                tx.writeFrame(LinkFrame.Ack(AckPayload(seq, frame.meta.transferId, LinkProtocol.ACK_ERR_REJECTED)))
                                continue
                            }
                            val values = ContentValues().apply {
                                put(MediaStore.Downloads.DISPLAY_NAME, safeName)
                                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/RobiLink")
                                put(MediaStore.Downloads.IS_PENDING, 1)
                            }
                            val inserted = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                            val outStream = inserted?.let { contentResolver.openOutputStream(it) }
                            if (inserted == null || outStream == null) {
                                inserted?.let { contentResolver.delete(it, null, null) }
                                tx.writeFrame(LinkFrame.Ack(AckPayload(seq, frame.meta.transferId, LinkProtocol.ACK_ERR_IO)))
                            } else {
                                pendingUri = inserted
                                pendingOut = outStream
                                pendingMeta = frame.meta
                                pendingHasher = MessageDigest.getInstance("SHA-256")
                                pendingWritten = 0L
                                updateNotification("Receiving $safeName...")
                                tx.writeFrame(LinkFrame.Ack(AckPayload(seq, frame.meta.transferId, LinkProtocol.ACK_ACCEPTED_READY)))
                            }
                        }
                    }
                    is LinkFrame.FileChunk -> {
                        val meta = pendingMeta
                        val outStream = pendingOut
                        val hasher = pendingHasher
                        if (meta == null || outStream == null || hasher == null || meta.transferId != frame.transferId) {
                            cleanupPending()
                            tx.writeFrame(LinkFrame.Ack(AckPayload(seq, frame.transferId, LinkProtocol.ACK_ERR_REJECTED)))
                        } else if (pendingWritten + frame.data.size > meta.sizeBytes) {
                            cleanupPending()
                            tx.writeFrame(LinkFrame.Ack(AckPayload(seq, frame.transferId, LinkProtocol.ACK_ERR_IO)))
                        } else {
                            outStream.write(frame.data)
                            hasher.update(frame.data)
                            pendingWritten += frame.data.size
                            if (pendingWritten == meta.sizeBytes) {
                                outStream.flush()
                                outStream.close()
                                pendingOut = null
                                val actualHex = hasher.digest().joinToString("") { "%02x".format(it) }
                                val match = LinkCrypto.ctEq(
                                    actualHex.toByteArray(Charsets.US_ASCII),
                                    meta.sha256Hex.lowercase().toByteArray(Charsets.US_ASCII),
                                )
                                val uri = pendingUri
                                if (match && uri != null) {
                                    val doneVals = ContentValues().apply {
                                        put(MediaStore.Downloads.IS_PENDING, 0)
                                    }
                                    contentResolver.update(uri, doneVals, null, null)
                                    pendingUri = null
                                    pendingMeta = null
                                    pendingHasher = null
                                    pendingWritten = 0L
                                    updateNotification("Live Link active")
                                    toast("Saved ${meta.filename} to Downloads/RobiLink")
                                    tx.writeFrame(LinkFrame.Ack(AckPayload(seq, meta.transferId, LinkProtocol.ACK_TRANSFER_COMPLETE)))
                                } else {
                                    cleanupPending()
                                    toast("Hash mismatch for ${meta.filename}")
                                    tx.writeFrame(LinkFrame.Ack(AckPayload(seq, meta.transferId, LinkProtocol.ACK_ERR_HASH_MISMATCH)))
                                }
                            }
                        }
                    }
                    LinkFrame.Ping -> tx.writeFrame(LinkFrame.Ack(AckPayload(seq, 0L, LinkProtocol.ACK_OK)))
                    else -> Unit
                }
            }
        } catch (e: Exception) {
            if (!cancelled.get()) toast("Live Link stopped: ${e.message}")
        } finally {
            cleanupPending()
            keys?.wipe()
            closeActiveSocket()
            isLiveLinkRunning = false
            stopSelf()
        }
    }

    companion object {
        const val ACTION_SEND_FILES = "dev.robi.link.ACTION_SEND_FILES"
        const val ACTION_LIVE_LINK = "dev.robi.link.ACTION_LIVE_LINK"
        const val ACTION_CANCEL = "dev.robi.link.ACTION_CANCEL"
        const val EXTRA_URIS = "extra_uris"
        private const val CHANNEL_ID = "robi_link_transfer"
        private const val NOTIF_ID = 4001

        @Volatile
        var isLiveLinkRunning: Boolean = false
            private set
    }
}
