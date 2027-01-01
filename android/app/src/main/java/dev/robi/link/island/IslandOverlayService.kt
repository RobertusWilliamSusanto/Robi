package dev.robi.link.island

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.Toast
import dev.robi.link.crypto.KeystoreVault
import dev.robi.link.net.LinkClient
import dev.robi.link.ui.ClipboardBridgeActivity
import dev.robi.link.ui.FilePickBridgeActivity
import dev.robi.link.ui.QuickNoteActivity
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

class IslandOverlayService : Service() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor()
    private lateinit var windowManager: WindowManager
    private lateinit var overlayView: IslandCanvasView
    private lateinit var layoutParams: WindowManager.LayoutParams
    private lateinit var mediaMonitor: MediaMonitor
    private lateinit var lyricsCache: LyricsCache

    private var config = IslandConfig(false, 0, 0, 100)
    private var mode = IslandMode.COLLAPSED
    private var screenOn = true
    private var isLandscape = false
    private var sleepy = false
    private var lastCutoutClearancePx = 0
    private var mediaInfo: MediaInfo? = null
    private var currentTrackKey = ""
    private var currentLyrics: CachedLyrics? = null
    private var activeLyricLine = ""
    private var chargingPeekText = ""
    private var fetchCancelled = AtomicBoolean(false)

    // Mini Pomodoro monotonic state.
    private var pomoRunning = false
    private var pomoDeadlineMs = 0L
    private var pomoRemainingMs = POMO_DURATION_MS
    private var pomoHappyUntilMs = 0L

    private val lyricTick = object : Runnable {
        override fun run() {
            if (!shouldRunLyricTick()) return
            updateLyricLineFromClock()
            mainHandler.postDelayed(this, LYRIC_TICK_MS)
        }
    }

    private val pomoUiTick = object : Runnable {
        override fun run() {
            if (!pomoRunning || !screenOn || mode != IslandMode.EXPANDED) return
            val left = (pomoDeadlineMs - SystemClock.elapsedRealtime()).coerceAtLeast(0L)
            if (left == 0L) {
                onPomodoroFinished()
                return
            }
            pomoRemainingMs = left
            pushRenderState(animateMorph = false)
            mainHandler.postDelayed(this, 1_000L)
        }
    }

    private val pomoCompleteWake = Runnable {
        if (pomoRunning) onPomodoroFinished()
    }

    private val sleepRunnable = Runnable {
        if (screenOn && mode == IslandMode.COLLAPSED && !pomoRunning && mediaInfo?.isPlaying != true) {
            sleepy = true
            pushRenderState(animateMorph = false)
        }
    }

    private val chargingRevertRunnable = Runnable {
        chargingPeekText = ""
        if (mode != IslandMode.EXPANDED) {
            mode = restMode()
            applyPositionAndSize(mode)
        }
        pushRenderState(animateMorph = true)
        syncTimers()
    }

    private val screenReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            when (intent?.action) {
                Intent.ACTION_SCREEN_OFF -> {
                    screenOn = false
                    mainHandler.removeCallbacks(chargingRevertRunnable)
                    chargingPeekText = ""
                    stopAllTicks()
                    overlayView.cancelAnimations()
                }
                Intent.ACTION_SCREEN_ON -> {
                    screenOn = true
                    syncTimers()
                }
                Intent.ACTION_POWER_CONNECTED -> {
                    onPowerConnected()
                }
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        config = IslandPrefs.load(this)
        if (!config.enabled || !Settings.canDrawOverlays(this)) {
            stopSelf()
            return
        }
        ensureChannel()
        promoteForeground()

        val pm = getSystemService(POWER_SERVICE) as PowerManager
        screenOn = pm.isInteractive
        isLandscape = resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
        lyricsCache = LyricsCache.load(File(filesDir, "lyrics_cache.json"))
        windowManager = getSystemService(WINDOW_SERVICE) as WindowManager
        overlayView = IslandCanvasView(this, ::handleIslandAction)

        val (screenW, _, cutoutClearance) = measureDisplayMetrics()
        lastCutoutClearancePx = cutoutClearance
        val (initW, initH) = overlayView.currentTargetSizePx(
            IslandMode.COLLAPSED,
            config.scalePct,
            screenW,
            cutoutClearance,
        )
        layoutParams = WindowManager.LayoutParams(
            initW,
            initH,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            BASE_WINDOW_FLAGS,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }

        if (isLandscape) {
            overlayView.visibility = View.GONE
        }
        windowManager.addView(overlayView, layoutParams)
        applyPositionAndSize(IslandMode.COLLAPSED)

        registerReceiver(
            screenReceiver,
            IntentFilter().apply {
                addAction(Intent.ACTION_SCREEN_OFF)
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_POWER_CONNECTED)
            },
        )

        mediaMonitor = MediaMonitor(this, ::onMediaChanged)
        mediaMonitor.start()
        isRunning = true
        pushRenderState(animateMorph = false)
        syncTimers()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_UPDATE_CONFIG -> {
                config = IslandPrefs.load(this)
                if (!config.enabled) {
                    stopSelf()
                    return START_NOT_STICKY
                }
                if (::overlayView.isInitialized) {
                    applyPositionAndSize(mode)
                    pushRenderState(animateMorph = false)
                }
            }
            ACTION_REFRESH_MEDIA -> {
                if (::mediaMonitor.isInitialized) {
                    mediaMonitor.stop()
                    mediaMonitor.start()
                }
            }
        }
        return START_NOT_STICKY
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (!::overlayView.isInitialized) return
        val nowLandscape = newConfig.orientation == Configuration.ORIENTATION_LANDSCAPE
        if (nowLandscape == isLandscape) return
        isLandscape = nowLandscape
        if (isLandscape) {
            if (mode == IslandMode.EXPANDED) {
                mode = restMode()
            }
            overlayView.visibility = View.GONE
            overlayView.cancelAnimations()
            stopAllTicks()
        } else {
            overlayView.visibility = View.VISIBLE
            applyPositionAndSize(mode)
            pushRenderState(animateMorph = false)
            syncTimers()
        }
    }

    override fun onDestroy() {
        isRunning = false
        fetchCancelled.set(true)
        stopAllTicks()
        try {
            unregisterReceiver(screenReceiver)
        } catch (_: Exception) {
        }
        if (::mediaMonitor.isInitialized) {
            mediaMonitor.stop()
        }
        if (::overlayView.isInitialized) {
            overlayView.cancelAnimations()
            try {
                windowManager.removeView(overlayView)
            } catch (_: Exception) {
            }
        }
        worker.shutdownNow()
        super.onDestroy()
    }

    private fun ensureChannel() {
        val nm = getSystemService(NOTIFICATION_SERVICE) as NotificationManager
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "Robi Dynamic Island", NotificationManager.IMPORTANCE_LOW),
        )
    }

    private fun promoteForeground() {
        val stopIntent = Intent(this, IslandOverlayService::class.java).apply { action = ACTION_STOP }
        val stopPi = PendingIntent.getService(
            this,
            2,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle("Robi Dynamic Island")
            .setContentText("Active around front camera")
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Turn off", stopPi).build())
            .build()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(NOTIF_ID, notif)
        }
    }

    private fun measureDisplayMetrics(): Triple<Int, Int, Int> {
        val density = resources.displayMetrics.density
        if (Build.VERSION.SDK_INT >= 30) {
            val metrics = windowManager.currentWindowMetrics
            val screenW = metrics.bounds.width()
            val cutout = metrics.windowInsets.displayCutout
            val rect = cutout?.boundingRects?.firstOrNull()
            val baseTop = rect?.top ?: (6f * density).toInt()
            val safeTop = cutout?.safeInsetTop ?: 0
            val rawClearance = maxOf(safeTop - baseTop, rect?.height() ?: 0)
            val clearance = if (rawClearance > 0) {
                rawClearance.coerceIn((26f * density).toInt(), (44f * density).toInt())
            } else {
                (28f * density).toInt()
            }
            return Triple(screenW, baseTop, clearance)
        }
        return Triple(resources.displayMetrics.widthPixels, (6f * density).toInt(), (28f * density).toInt())
    }

    private fun applyPositionAndSize(targetMode: IslandMode) {
        val density = resources.displayMetrics.density
        val (screenW, baseTop, cutoutClearance) = measureDisplayMetrics()
        lastCutoutClearancePx = cutoutClearance
        val (w, h) = overlayView.currentTargetSizePx(targetMode, config.scalePct, screenW, cutoutClearance)
        layoutParams.width = w
        layoutParams.height = h
        layoutParams.flags = if (targetMode == IslandMode.EXPANDED) {
            BASE_WINDOW_FLAGS or WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH
        } else {
            BASE_WINDOW_FLAGS
        }
        layoutParams.x = (config.offsetXdp * density).toInt()
        layoutParams.y = (baseTop + (config.offsetYdp * density).toInt()).coerceAtLeast(0)
        try {
            windowManager.updateViewLayout(overlayView, layoutParams)
        } catch (_: Exception) {
        }
    }

    private fun handleIslandAction(action: IslandAction) {
        sleepy = false
        when (action) {
            IslandAction.TOGGLE_EXPAND -> {
                mode = if (mode == IslandMode.EXPANDED) restMode() else IslandMode.EXPANDED
                applyPositionAndSize(mode)
                pushRenderState(animateMorph = true)
                syncTimers()
            }
            IslandAction.COLLAPSE -> {
                mode = restMode()
                applyPositionAndSize(mode)
                pushRenderState(animateMorph = true)
                syncTimers()
            }
            IslandAction.MEDIA_PREV -> mediaMonitor.skipPrev()
            IslandAction.MEDIA_PLAY_PAUSE -> mediaMonitor.playPause()
            IslandAction.MEDIA_NEXT -> mediaMonitor.skipNext()
            IslandAction.LINK_PUSH_CLIP -> {
                // Transparent 1-frame activity satisfies Android 10+ clipboard focus rule.
                startActivity(
                    Intent(this, ClipboardBridgeActivity::class.java).apply {
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
                    },
                )
            }
            IslandAction.LINK_PULL_CLIP -> pullClipboardViaLink()
            IslandAction.OPEN_NOTES -> {
                mode = restMode()
                applyPositionAndSize(mode)
                pushRenderState(animateMorph = true)
                syncTimers()
                startActivity(
                    Intent(this, QuickNoteActivity::class.java).apply {
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    },
                )
            }
            IslandAction.SEND_FILE -> {
                mode = restMode()
                applyPositionAndSize(mode)
                pushRenderState(animateMorph = true)
                syncTimers()
                startActivity(
                    Intent(this, FilePickBridgeActivity::class.java).apply {
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    },
                )
            }
            IslandAction.POMO_TOGGLE -> togglePomodoro()
            IslandAction.POMO_RESET -> resetPomodoro()
        }
    }

    private fun pullClipboardViaLink() {
        val info = KeystoreVault.loadPairing(this) ?: run {
            toast("Pair Robi Link first")
            return
        }
        worker.execute {
            val res = LinkClient.pullClipboard(info)
            info.wipePsk()
            mainHandler.post {
                res.onSuccess { text ->
                    if (text.isNullOrEmpty()) {
                        toast("PC clipboard empty")
                    } else {
                        val cm = getSystemService(CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Robi Link", text))
                        toast("Pulled clipboard from PC")
                    }
                }.onFailure { err ->
                    toast("Pull failed: ${err.message}")
                }
            }
        }
    }

    private fun togglePomodoro() {
        if (pomoRunning) {
            pomoRemainingMs = (pomoDeadlineMs - SystemClock.elapsedRealtime()).coerceAtLeast(0L)
            pomoRunning = false
            mainHandler.removeCallbacks(pomoCompleteWake)
        } else {
            if (pomoRemainingMs <= 0L) pomoRemainingMs = POMO_DURATION_MS
            pomoDeadlineMs = SystemClock.elapsedRealtime() + pomoRemainingMs
            pomoRunning = true
            mainHandler.removeCallbacks(pomoCompleteWake)
            mainHandler.postDelayed(pomoCompleteWake, pomoRemainingMs)
        }
        pushRenderState(animateMorph = false)
        syncTimers()
    }

    private fun resetPomodoro() {
        pomoRunning = false
        pomoRemainingMs = POMO_DURATION_MS
        pomoHappyUntilMs = 0L
        mainHandler.removeCallbacks(pomoCompleteWake)
        pushRenderState(animateMorph = false)
        syncTimers()
    }

    private fun onPomodoroFinished() {
        pomoRunning = false
        pomoRemainingMs = POMO_DURATION_MS
        pomoHappyUntilMs = SystemClock.elapsedRealtime() + 8_000L
        toast("Focus session complete!")
        pushRenderState(animateMorph = false)
        syncTimers()
    }

    private fun onMediaChanged(info: MediaInfo?) {
        mediaInfo = info
        if (info == null) {
            currentTrackKey = ""
            currentLyrics = null
            activeLyricLine = ""
            fetchCancelled.set(true)
            if (mode == IslandMode.LYRICS_PILL) {
                mode = IslandMode.COLLAPSED
                applyPositionAndSize(mode)
            }
            pushRenderState(animateMorph = true)
            syncTimers()
            return
        }

        sleepy = false
        val key = LrcParser.normalizedTrackKey(info.artist, info.title)
        if (key != currentTrackKey) {
            currentTrackKey = key
            activeLyricLine = ""
            fetchCancelled.set(true)
            currentLyrics = lyricsCache.get(key)
            if (currentLyrics == null && !lyricsCache.isSessionMiss(key)) {
                val token = AtomicBoolean(false)
                fetchCancelled = token
                worker.execute {
                    val fetched = LrclibClient.fetchLyrics(info.artist, info.title, info.durationMs, token)
                    if (token.get()) return@execute
                    if (fetched != null) {
                        lyricsCache.put(key, fetched)
                    } else {
                        lyricsCache.markSessionMiss(key)
                    }
                    mainHandler.post {
                        if (key == currentTrackKey) {
                            currentLyrics = fetched
                            updateLyricLineFromClock()
                            if (mode != IslandMode.EXPANDED) {
                                mode = restMode()
                                applyPositionAndSize(mode)
                            }
                            pushRenderState(animateMorph = true)
                            syncTimers()
                        }
                    }
                }
            }
        }
        updateLyricLineFromClock()
        if (mode != IslandMode.EXPANDED) {
            mode = restMode()
            applyPositionAndSize(mode)
        }
        pushRenderState(animateMorph = true)
        syncTimers()
    }

    private fun updateLyricLineFromClock() {
        val info = mediaInfo ?: return
        activeLyricLine = when (val lyr = currentLyrics) {
            is CachedLyrics.Synced -> LrcParser.activeLineAt(lyr.lines, info.currentPositionMs()).orEmpty()
            is CachedLyrics.Plain -> lyr.text.lineSequence().firstOrNull().orEmpty()
            null -> ""
        }
        pushRenderState(animateMorph = false)
    }

    private fun readBatteryPct(): Int {
        val bm = getSystemService(BATTERY_SERVICE) as BatteryManager
        val cap = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
        if (cap in 0..100) return cap
        val sticky = registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val level = sticky?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = sticky?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
        return if (level >= 0 && scale > 0) ((level * 100) / scale).coerceIn(0, 100) else 0
    }

    private fun onPowerConnected() {
        if (!screenOn || isLandscape) return
        sleepy = false
        val pct = readBatteryPct()
        chargingPeekText = "Charging • $pct%"
        mainHandler.removeCallbacks(chargingRevertRunnable)
        if (mode != IslandMode.EXPANDED) {
            mode = IslandMode.LYRICS_PILL
            applyPositionAndSize(mode)
        }
        pushRenderState(animateMorph = true)
        mainHandler.postDelayed(chargingRevertRunnable, CHARGING_PEEK_MS)
    }

    private fun restMode(): IslandMode =
        if (mediaInfo?.isPlaying == true || chargingPeekText.isNotEmpty()) {
            IslandMode.LYRICS_PILL
        } else {
            IslandMode.COLLAPSED
        }

    private fun shouldRunLyricTick(): Boolean =
        screenOn && !isLandscape && chargingPeekText.isEmpty() && mediaInfo?.isPlaying == true && currentLyrics is CachedLyrics.Synced && mode != IslandMode.EXPANDED

    private fun stopAllTicks() {
        mainHandler.removeCallbacks(lyricTick)
        mainHandler.removeCallbacks(pomoUiTick)
        mainHandler.removeCallbacks(sleepRunnable)
        mainHandler.removeCallbacks(chargingRevertRunnable)
    }

    private fun syncTimers() {
        stopAllTicks()
        if (!screenOn || isLandscape) return
        if (shouldRunLyricTick()) {
            mainHandler.postDelayed(lyricTick, LYRIC_TICK_MS)
        }
        if (pomoRunning && mode == IslandMode.EXPANDED) {
            mainHandler.postDelayed(pomoUiTick, 1_000L)
        }
        if (mode == IslandMode.COLLAPSED && !pomoRunning && mediaInfo?.isPlaying != true && !sleepy) {
            mainHandler.postDelayed(sleepRunnable, SLEEP_DELAY_MS)
        }
    }

    private fun formatPomo(ms: Long): String {
        val totalSecs = ((ms + 999L) / 1000L).coerceAtLeast(0L)
        val m = totalSecs / 60L
        val s = totalSecs % 60L
        return "%02d:%02d".format(m, s)
    }

    private fun pushRenderState(animateMorph: Boolean) {
        val now = SystemClock.elapsedRealtime()
        val mood = when {
            now < pomoHappyUntilMs -> EyeMood.HAPPY
            pomoRunning -> EyeMood.FOCUS
            sleepy -> EyeMood.SLEEPY
            else -> EyeMood.OPEN
        }
        overlayView.updateState(
            IslandRenderState(
                mode = mode,
                eyeMood = mood,
                trackTitle = mediaInfo?.title.orEmpty(),
                trackArtist = mediaInfo?.artist.orEmpty(),
                isPlaying = mediaInfo?.isPlaying == true,
                lyricLine = activeLyricLine,
                chargingPeekText = chargingPeekText,
                pomoText = formatPomo(
                    if (pomoRunning) (pomoDeadlineMs - now).coerceAtLeast(0L) else pomoRemainingMs,
                ),
                pomoRunning = pomoRunning,
                scalePct = config.scalePct,
                cutoutClearancePx = lastCutoutClearancePx,
            ),
            animateMorph = animateMorph,
        )
    }

    private fun toast(msg: String) {
        mainHandler.post { Toast.makeText(applicationContext, msg, Toast.LENGTH_SHORT).show() }
    }

    companion object {
        const val ACTION_STOP = "dev.robi.link.island.ACTION_STOP"
        const val ACTION_UPDATE_CONFIG = "dev.robi.link.island.ACTION_UPDATE_CONFIG"
        const val ACTION_REFRESH_MEDIA = "dev.robi.link.island.ACTION_REFRESH_MEDIA"
        private const val CHANNEL_ID = "robi_dynamic_island"
        private const val NOTIF_ID = 4002
        private const val LYRIC_TICK_MS = 250L
        private const val SLEEP_DELAY_MS = 10_000L
        private const val CHARGING_PEEK_MS = 3_000L
        private const val POMO_DURATION_MS = 25L * 60L * 1000L
        private const val BASE_WINDOW_FLAGS =
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN

        @Volatile
        var isRunning: Boolean = false
            private set
    }
}
